//! Tests of the Card store's rules, against a database in memory.

use super::*;
use serde_json::json;
use unimatrix_protocol::{generate_key, Access, Answers, AskedQuestion, AskOption, Harness, Instruction, Permit, QuestionAnswer, Target};

fn store_with_project() -> (CardStore, Uuid) {
    let store = CardStore::open(":memory:").unwrap();
    let project = Uuid::new_v4();
    let listed = [ProjectInfo { id: project, name: "Sample".to_string(), harness: Harness::Claude, access: Access::EditFolder, busy: false, director: false }];
    store.describe(Uuid::new_v4(), "DESK", &listed).unwrap();
    (store, project)
}

/// A conversation with Sample's agent, and a way to sign what the user does in it.
struct Talk {
    store: CardStore,
    project: Uuid,
    machine: Uuid,
    card: Uuid,
}

impl Talk {
    async fn new() -> Self {
        let (store, project) = store_with_project();
        let (status, card) = store.call("POST", "/v1/cards", Some(json!({ "project_id": project }))).await;
        assert_eq!(status, 200, "{card}");
        Self {
            machine: card["machine_id"].as_str().unwrap().parse().unwrap(),
            card: card["id"].as_str().unwrap().parse().unwrap(),
            store,
            project,
        }
    }

    fn signed(&self, kind: InstructionKind, text: &str) -> SignedInstruction {
        let target = Target {
            machine_id: self.machine,
            machine_name: "DESK".into(),
            project_id: self.project,
            project_name: "Sample".into(),
            card_id: self.card,
            session_id: None,
            model: None,
            effort: None,
            from: None,
        };
        SignedInstruction::sign(&generate_key(), kind, Uuid::new_v4(), target, None, None, text.to_string())
    }

    async fn press(&self, kind: InstructionKind, text: &str) -> (u16, serde_json::Value, SignedInstruction) {
        let signed = self.signed(kind, text);
        let path = format!("/v1/cards/{}/instructions", self.card);
        let (status, detail) = self.store.call("POST", &path, Some(serde_json::to_value(&signed).unwrap())).await;
        (status, detail, signed)
    }

    fn report(&self, kind: RunEventKind) {
        self.store.record(&RunEvent { event_id: Uuid::new_v4(), instruction_id: Uuid::new_v4(), card_id: self.card, kind }).unwrap();
    }

    async fn detail(&self) -> serde_json::Value {
        self.store.call("GET", &format!("/v1/cards/{}", self.card), None).await.1
    }

    async fn stage(&self) -> String {
        self.detail().await["card"]["stage"].as_str().unwrap().to_string()
    }
}

fn roles(detail: &serde_json::Value) -> Vec<&str> {
    detail["messages"].as_array().unwrap().iter().map(|message| message["role"].as_str().unwrap()).collect()
}

fn question_ask() -> Ask {
    Ask {
        id: "r1".into(),
        kind: AskKind::Question {
            questions: vec![AskedQuestion {
                id: "0".into(),
                header: "Punctuation".into(),
                question: "Which punctuation?".into(),
                options: vec![AskOption { label: "Full stop".into(), description: String::new() }],
                multiple: false,
            }],
        },
    }
}

#[tokio::test]
async fn an_app_creates_a_card_and_reads_it_back() {
    let (store, project) = store_with_project();
    let before = store.revision();
    let (_, card) = store.call("POST", "/v1/cards", Some(json!({ "project_id": project }))).await;
    assert!(store.revision() > before, "a change moves the revision on");
    assert_eq!((card["title"].as_str(), card["stage"].as_str(), card["harness"].as_str()), (Some(NEW_TITLE), Some("drafting"), Some("claude")));

    let unchanged = store.revision();
    let (status, cards) = store.call("GET", "/v1/cards", None).await;
    assert_eq!((status, cards.as_array().unwrap().len()), (200, 1));
    assert_eq!(cards[0]["machine_name"], "DESK");
    assert_eq!(store.revision(), unchanged, "reading changes nothing");

    let (status, projects) = store.call("GET", "/v1/projects", None).await;
    assert_eq!((status, projects[0]["name"].as_str()), (200, Some("Sample")));
    assert_eq!(store.call("GET", "/v1/cards/unknown", None).await.0, 404);
    assert_eq!(store.call("GET", "/v1/accounts", None).await.0, 404);
}

/// A conversation too long for one answer comes in parts, each within its limits, and together they are all of it. An App
/// from before, which asks for no part, gets the newest one behind a line that says so.
#[tokio::test]
async fn a_conversation_too_long_for_one_answer_comes_in_parts() {
    const LONG: usize = 700;
    let talk = Talk::new().await;
    let path = format!("/v1/cards/{}", talk.card);
    let said = |index: usize| match index {
        LONG => "long ".repeat(200 * 1024),
        _ => format!("Step {index}: {}", "the \"buffer\" grows.\n".repeat(210)),
    };
    {
        let mut db = talk.store.db.lock().unwrap();
        let tx = db.transaction().unwrap();
        for index in 0..2000 {
            add_message(&tx, &talk.card.to_string(), "project_agent", &said(index)).unwrap();
        }
        tx.commit().unwrap();
    }

    let (status, newest) = talk.store.call("GET", &path, Some(json!({ "last": 5000 }))).await;
    assert_eq!(status, 200, "{newest}");
    let (mut part, mut whole) = (newest.clone(), Vec::new());
    loop {
        let messages = part["messages"].as_array().unwrap().clone();
        let size: usize = messages.iter().map(|message| message.to_string().len()).sum();
        assert!((1..=1000).contains(&messages.len()) && size <= 512 * 1024, "{} messages of {size} bytes", messages.len());
        let before = messages[0]["id"].clone();
        whole.splice(0..0, messages);
        let earlier = part["earlier"].as_u64().unwrap() as usize;
        assert_eq!((earlier + whole.len(), part["count"].as_u64()), (2000, Some(2000)));
        if earlier == 0 {
            break;
        }
        let (status, found) = talk.store.call("GET", &path, Some(json!({ "last": 5000, "before": before }))).await;
        assert_eq!(status, 200, "{found}");
        part = found;
    }
    for (index, message) in whole.iter().enumerate() {
        let (text, all) = (message["text"].as_str().unwrap(), said(index));
        if index == LONG {
            assert!(message["cut"] == true && all.starts_with(text) && text.len() == 256 * 1024, "{} of {} bytes", text.len(), all.len());
        } else {
            assert!(message.get("cut").is_none() && text == all, "message {index}: {text}");
        }
    }

    let (status, shown) = talk.store.call("GET", &path, None).await;
    assert_eq!(status, 200, "{shown}");
    let (note, messages) = shown["messages"].as_array().unwrap().split_first().unwrap();
    assert_eq!((note["role"].as_str(), note["id"].as_i64()), (Some("note"), messages[0]["id"].as_i64().map(|id| id - 1)));
    assert!(note["text"].as_str().unwrap().starts_with("Earlier messages are left out here."), "{note}");
    assert_eq!((messages, &shown["earlier"], &shown["count"]), (newest["messages"].as_array().unwrap().as_slice(), &newest["earlier"], &newest["count"]));
}

#[tokio::test]
async fn the_first_message_names_the_conversation_and_waits_for_the_machine() {
    let talk = Talk::new().await;
    let spoken = format!("Make the coupon error say why\nit was refused.\n\n{}", unimatrix_protocol::TRANSCRIBED_NOTE);
    let (status, detail, sent) = talk.press(InstructionKind::Message, &spoken).await;
    assert_eq!(status, 200, "{detail}");
    assert_eq!((detail["card"]["stage"].as_str(), detail["card"]["title"].as_str()), (Some("queued"), Some("Make the coupon error say why")));
    assert_eq!(detail["messages"][0]["queued"], false, "a message waiting for the machine shows by the stage");

    assert_eq!(talk.store.waiting(&HashMap::new(), None).unwrap(), vec![sent.clone()]);
    talk.store.acknowledge(sent.instruction.id).unwrap();
    assert!(talk.store.waiting(&HashMap::new(), None).unwrap().is_empty(), "it is offered once");

    talk.report(RunEventKind::Started);
    talk.report(RunEventKind::Session { session_id: "s1".into() });
    talk.report(RunEventKind::Message { text: "Looking at the cart.".into() });
    talk.report(RunEventKind::TurnEnded { final_message: "It refuses expired coupons silently.".into() });
    let detail = talk.detail().await;
    assert_eq!((detail["card"]["stage"].as_str(), detail["card"]["session_id"].as_str()), (Some("your_turn"), Some("s1")));
    assert_eq!(roles(&detail), vec!["reply", "project_agent", "project_agent"]);

    let (_, detail, _) = talk.press(InstructionKind::Message, "And used ones?").await;
    assert_eq!(detail["card"]["title"], "Make the coupon error say why", "only the first message names it");
}

#[tokio::test]
async fn a_message_sent_while_the_agent_works_goes_into_its_turn() {
    let talk = Talk::new().await;
    let (_, _, first) = talk.press(InstructionKind::Message, "Look at the tests.").await;
    talk.store.acknowledge(first.instruction.id).unwrap();
    talk.report(RunEventKind::Started);

    let (status, detail, more) = talk.press(InstructionKind::Message, "Also the linter.").await;
    assert_eq!((status, detail["card"]["stage"].as_str()), (200, Some("running")));
    assert_eq!(detail["messages"][1]["queued"], true);
    // The folder is held by this conversation, so the message goes to it at once.
    let held = HashMap::from([(talk.project, vec![(talk.card, false)])]);
    assert_eq!(talk.store.waiting(&held, Some(1)).unwrap(), vec![more.clone()]);
    // Another conversation carrying out its plan doesn't hold up a message: before Proceed it only reads.
    assert_eq!(talk.store.waiting(&HashMap::from([(talk.project, vec![(Uuid::new_v4(), false)])]), Some(1)).unwrap(), vec![more.clone()]);
    // Its session open in a terminal does: two programs must not write to one session.
    assert!(talk.store.waiting(&HashMap::from([(talk.project, vec![(talk.card, true)])]), None).unwrap().is_empty());

    talk.report(RunEventKind::Delivered);
    assert_eq!(talk.detail().await["messages"][1]["queued"], false);
}

/// An App that holds a conversation asks for only the messages after the last it has, and gets those, with
/// how many there are in all. A message sent while the agent works comes again once it is taken in, when the
/// App asks from before it.
#[tokio::test]
async fn a_conversation_read_after_a_message_holds_only_the_later_ones_and_the_count() {
    let talk = Talk::new().await;
    let (_, _, first) = talk.press(InstructionKind::Message, "Look at the tests.").await;
    talk.store.acknowledge(first.instruction.id).unwrap();
    talk.report(RunEventKind::Started);
    talk.report(RunEventKind::Message { text: "Reading the tests.".into() });
    let (_, _, _) = talk.press(InstructionKind::Message, "Also the linter.").await;
    let read = |after: Option<i64>| {
        let (store, path) = (&talk.store, format!("/v1/cards/{}", talk.card));
        async move { store.call("GET", &path, after.map(|after| json!({ "after": after }))).await }
    };

    let (status, whole) = read(None).await;
    assert_eq!(status, 200, "{whole}");
    let ids: Vec<i64> = whole["messages"].as_array().unwrap().iter().map(|message| message["id"].as_i64().unwrap()).collect();
    assert_eq!(ids.len(), 3);
    assert!(ids.windows(2).all(|pair| pair[0] < pair[1]), "in the order said: {ids:?}");
    assert!(whole.get("after").is_none() && whole.get("count").is_none(), "a whole read says neither: {whole}");

    // After the last one: nothing new, and the card as it is.
    let (_, later) = read(Some(ids[2])).await;
    assert_eq!((later["messages"].as_array().unwrap().len(), later["after"].as_i64(), later["count"].as_u64()), (0, Some(ids[2]), Some(3)));
    assert_eq!((&later["card"]["id"], &later["card"]["stage"]), (&whole["card"]["id"], &whole["card"]["stage"]));
    // The queued message comes again, taken in, when asked from before it.
    assert_eq!(whole["messages"][2]["queued"], true);
    talk.report(RunEventKind::Delivered);
    talk.report(RunEventKind::Message { text: "Linting too.".into() });
    let (_, later) = read(Some(ids[1])).await;
    let roles: Vec<(&str, bool)> = later["messages"].as_array().unwrap().iter().map(|message| (message["role"].as_str().unwrap(), message["queued"].as_bool().unwrap())).collect();
    assert_eq!(roles, vec![("reply", false), ("project_agent", false)]);
    assert_eq!(later["count"].as_u64(), Some(4));
    // Reading changes nothing, and a body that asks for nothing reads it whole.
    let revision = talk.store.revision();
    let (_, plain) = talk.store.call("GET", &format!("/v1/cards/{}", talk.card), Some(json!({ "something": 1 }))).await;
    assert_eq!((plain["messages"].as_array().unwrap().len(), plain.get("count")), (4, None));
    assert_eq!(talk.store.revision(), revision);
}

#[tokio::test]
async fn a_projects_conversations_talk_at_once_and_proceed_in_turn() {
    let (store, project) = store_with_project();
    let mut sent = Vec::new();
    for kind in [InstructionKind::Message, InstructionKind::Message, InstructionKind::Proceed, InstructionKind::Proceed] {
        let (_, card) = store.call("POST", "/v1/cards", Some(json!({ "project_id": project }))).await;
        let target = Target {
            machine_id: card["machine_id"].as_str().unwrap().parse().unwrap(),
            machine_name: "DESK".into(),
            project_id: project,
            project_name: "Sample".into(),
            card_id: card["id"].as_str().unwrap().parse().unwrap(),
            session_id: None,
            model: None,
            effort: None,
            from: None,
        };
        let message = SignedInstruction::sign(&generate_key(), kind, Uuid::new_v4(), target, None, None, "Hi".into());
        let path = format!("/v1/cards/{}/instructions", card["id"].as_str().unwrap());
        let (status, answer) = store.call("POST", &path, Some(serde_json::to_value(&message).unwrap())).await;
        if status == 200 {
            sent.push(message);
        } else {
            // A Proceed with no plan waiting is turned down by the Card; this test needs only what was taken.
            assert_eq!(kind, InstructionKind::Proceed, "{answer}");
        }
    }
    let messages: Vec<_> = sent.iter().filter(|message| message.instruction.kind == InstructionKind::Message).cloned().collect();
    assert_eq!(messages.len(), 2);
    // Both conversations' messages go at once, whatever holds the folder for changes.
    assert_eq!(store.waiting(&HashMap::new(), None).unwrap()[..2], messages[..]);
    assert_eq!(store.waiting(&HashMap::from([(project, vec![(Uuid::new_v4(), false)])]), Some(1)).unwrap()[..2], messages[..]);
}

/// With one agent at a time allowed, a Proceed waits while another conversation or a terminal changes the folder.
#[test]
fn with_one_at_a_time_a_proceed_waits_while_another_conversation_changes_the_folder() {
    let rule = |kind: InstructionKind, card: Uuid, holder: Option<(Uuid, bool)>| {
        let (store, project) = store_with_project();
        let held: HashMap<Uuid, Vec<(Uuid, bool)>> = holder.map(|holder| HashMap::from([(project, vec![holder])])).unwrap_or_default();
        store.queue_for_test(project, card, kind);
        !store.waiting(&held, Some(1)).unwrap().is_empty()
    };
    let (mine, other) = (Uuid::new_v4(), Uuid::new_v4());
    assert!(rule(InstructionKind::Proceed, mine, None), "a free folder");
    assert!(rule(InstructionKind::Proceed, mine, Some((mine, false))), "it has the folder already");
    assert!(!rule(InstructionKind::Proceed, mine, Some((other, false))), "another conversation changes it");
    assert!(!rule(InstructionKind::Proceed, mine, Some((other, true))), "a session in a terminal");
    assert!(rule(InstructionKind::Message, mine, Some((other, false))), "talking goes on");
    assert!(rule(InstructionKind::Answer, mine, Some((other, true))), "answering too");
    assert!(!rule(InstructionKind::Message, mine, Some((mine, true))), "not while its own session is in a terminal");
    assert!(rule(InstructionKind::Cancel, mine, Some((mine, true))), "stopping always goes");
}

/// With no limit, every Proceed goes ahead whatever else changes the folder, as agents in terminals side by
/// side do; with a limit, as many as there are places free, in the order pressed.
#[test]
fn proceeds_go_ahead_while_the_project_has_room() {
    let (store, project) = store_with_project();
    let (others, presses) = ([Uuid::new_v4(), Uuid::new_v4()], [Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4()]);
    for card in presses {
        store.queue_for_test(project, card, InstructionKind::Proceed);
    }
    let held = HashMap::from([(project, vec![(others[0], false), (others[1], true)])]);
    let offered = |cap| store.waiting(&held, cap).unwrap().iter().map(|signed| signed.instruction.card_id).collect::<Vec<_>>();
    assert_eq!(offered(None), presses, "no limit: all three, beside the two at work");
    assert_eq!(offered(Some(4)), presses[..2], "four at once: two places are free");
    assert!(offered(Some(2)).is_empty(), "two at once: none is free");
    // A conversation open in a terminal still takes nothing, limit or not.
    let open = HashMap::from([(project, vec![(presses[0], true)])]);
    assert_eq!(store.waiting(&open, None).unwrap().iter().map(|signed| signed.instruction.card_id).collect::<Vec<_>>(), presses[1..]);
}

/// Each open conversation of a project is one agent with a number: the lowest free when it is made or comes
/// back from History, kept while it is open. A room's conversation has none. The user may name an agent, on
/// every App, and an empty name goes back to the number.
#[tokio::test]
async fn a_projects_agents_are_numbered_and_may_be_named() {
    let (store, project) = store_with_project();
    let mut cards = Vec::new();
    for _ in 0..3 {
        let (status, card) = store.call("POST", "/v1/cards", Some(json!({ "project_id": project }))).await;
        assert_eq!(status, 200, "{card}");
        cards.push(card["id"].as_str().unwrap().to_string());
    }
    let number = |card: &str| {
        let (store, path) = (&store, format!("/v1/cards/{card}"));
        async move { store.call("GET", &path, None).await.1["card"]["number"].as_i64() }
    };
    assert_eq!((number(&cards[0]).await, number(&cards[1]).await, number(&cards[2]).await), (Some(1), Some(2), Some(3)));

    // The second goes to History, and its number is free for the next agent, which takes it.
    assert_eq!(store.call("POST", &format!("/v1/cards/{}/close", cards[1]), None).await.0, 200);
    let (_, fourth) = store.call("POST", "/v1/cards", Some(json!({ "project_id": project }))).await;
    assert_eq!(fourth["number"].as_i64(), Some(2));
    // Open in a terminal again, the second is back from History with the lowest number free then.
    let second: Uuid = cards[1].parse().unwrap();
    assert!(store.in_history(second).unwrap());
    assert!(store.bring_back(second).unwrap());
    assert!(!store.in_history(second).unwrap() && !store.bring_back(second).unwrap(), "brought back once");
    assert_eq!(number(&cards[1]).await, Some(4));
    assert_eq!(number(&cards[2]).await, Some(3), "the others keep theirs");

    // A room's conversation is the room's, not one of the project's agents, and stays in History.
    let room = store.create_room_card(Uuid::new_v4(), project, "Release").unwrap();
    assert_eq!(number(&room.to_string()).await, None);
    store.db.lock().unwrap().execute("UPDATE cards SET stage = 'history' WHERE id = ?1", [room.to_string()]).unwrap();
    assert!(!store.bring_back(room).unwrap());

    let name = |card: &str, name: &str| {
        let (store, path, body) = (&store, format!("/v1/cards/{card}/name"), json!({ "name": name }));
        async move { store.call("POST", &path, Some(body)).await }
    };
    let (status, named) = name(&cards[0], "  Reviewer  ").await;
    assert_eq!((status, named["name"].as_str(), named["number"].as_i64()), (200, Some("Reviewer"), Some(1)), "{named}");
    let (_, listed) = store.call("GET", "/v1/cards", None).await;
    assert!(listed.as_array().unwrap().iter().any(|card| card["name"] == "Reviewer"), "every App reads it");
    assert_eq!(name(&cards[0], " ").await.1["name"], serde_json::Value::Null, "empty goes back to the number");
    assert_eq!(name(&Uuid::new_v4().to_string(), "Lost").await.0, 404);
}

#[tokio::test]
async fn a_question_takes_only_its_own_answer_and_says_what_was_chosen() {
    let talk = Talk::new().await;
    talk.press(InstructionKind::Message, "Greet Robin.").await;
    talk.report(RunEventKind::Started);
    talk.report(RunEventKind::Asked { ask: question_ask() });
    let detail = talk.detail().await;
    assert_eq!((detail["card"]["stage"].as_str(), detail["card"]["ask"]["kind"].as_str()), (Some("your_turn"), Some("question")));
    assert_eq!(talk.store.ask_of(talk.card).unwrap(), Some(question_ask()));

    let answer = |ask: &str, given: &str| {
        serde_json::to_string(&Answers { ask: ask.into(), answers: vec![QuestionAnswer { question: "0".into(), answer: given.into() }] }).unwrap()
    };
    assert_eq!(talk.press(InstructionKind::Answer, &answer("another", "Full stop")).await.0, 409);
    assert_eq!(talk.press(InstructionKind::Answer, "not json").await.0, 400);
    assert_eq!(talk.press(InstructionKind::Proceed, "a plan").await.0, 409, "a question is not a plan");

    let (status, detail, _) = talk.press(InstructionKind::Answer, &answer("r1", "Full stop")).await;
    assert_eq!((status, detail["card"]["stage"].as_str()), (200, Some("queued")));
    assert_eq!(detail["card"]["ask"], serde_json::Value::Null, "answered, it waits no more");
    assert_eq!(detail["messages"].as_array().unwrap().last().unwrap()["text"], "Full stop");
    assert_eq!(talk.press(InstructionKind::Answer, &answer("r1", "Full stop")).await.0, 409, "an answer counts once");
}

#[tokio::test]
async fn a_skipped_question_is_left_to_the_agent() {
    let talk = Talk::new().await;
    talk.report(RunEventKind::Asked { ask: question_ask() });
    let skipped = serde_json::to_string(&Answers { ask: "r1".into(), answers: vec![QuestionAnswer { question: "0".into(), answer: String::new() }] }).unwrap();
    let (_, detail, _) = talk.press(InstructionKind::Answer, &skipped).await;
    assert_eq!(detail["messages"].as_array().unwrap().last().unwrap()["text"], "Your call.");
}

#[tokio::test]
async fn proceed_signs_the_plan_on_screen_and_nothing_else() {
    let talk = Talk::new().await;
    talk.report(RunEventKind::Session { session_id: "s1".into() });
    let plan = "Change greeting.txt to say Hello, Robin.\n\n## Change\nOne line.";
    talk.report(RunEventKind::Asked { ask: Ask { id: "r2".into(), kind: AskKind::Plan { plan: plan.into() } } });
    let detail = talk.detail().await;
    assert_eq!(detail["messages"].as_array().unwrap().last().unwrap()["text"], plan, "the plan is in the conversation");

    assert_eq!(talk.press(InstructionKind::Proceed, "Change everything.").await.0, 409, "another plan than the one shown");
    assert!(talk.store.tasks_of_card(talk.card).unwrap().is_empty(), "a refused Proceed puts nothing on the board");
    let (status, detail, _) = talk.press(InstructionKind::Proceed, plan).await;
    assert_eq!((status, detail["card"]["stage"].as_str()), (200, Some("queued")));
    assert_eq!(detail["messages"].as_array().unwrap().last().unwrap()["text"], "Proceed");
    // The work is on the board, in In progress, named after the plan's first line, until it finishes with the work.
    let tasks = talk.store.tasks_of_card(talk.card).unwrap();
    let card = talk.card.to_string();
    let shown: Vec<_> = tasks.iter().map(|task| (task.lane.as_str(), task.title.as_str(), task.brief.as_str(), task.origin_card_id.as_deref())).collect();
    assert_eq!(shown, vec![("in_progress", "Change greeting.txt to say Hello, Robin.", plan, Some(card.as_str()))]);
    // Done when the work ends, even work that changed no file through an edit, such as a commit.
    assert!(talk.store.task_done(talk.card, false).unwrap());
    assert_eq!(talk.store.tasks_of_card(talk.card).unwrap()[0].lane, "done");
}

/// A plan a Director answers in the owner's place reads as with it only while that plan waits, and the owner's phone
/// hears of it once it is theirs. The Director's yes proceeds it as the owner's Proceed does, once.
#[tokio::test]
async fn a_plan_held_for_a_director_is_marked_and_proceeds_once() {
    let talk = Talk::new().await;
    talk.report(RunEventKind::Session { session_id: "s1".into() });
    let plan = "# Stream the export\n\nThe export streams the orders.";
    talk.report(RunEventKind::Asked { ask: Ask { id: "p1".into(), kind: AskKind::Plan { plan: plan.into() } } });
    assert!(!talk.store.hold_ask(talk.card, "p0", Some("Sample Director")).unwrap(), "not the plan it waits on");
    assert!(talk.store.hold_ask(talk.card, "p1", Some("Sample Director")).unwrap());
    assert_eq!(talk.detail().await["card"]["ask_with"], "Sample Director");
    assert_eq!(talk.store.ask_holder(talk.card).unwrap().as_deref(), Some("Sample Director"));
    assert!(talk.store.alert(talk.card).unwrap().is_none(), "the owner's phone hears nothing while it is with the Director");
    // Given back to the owner, it is theirs, and their phone hears of it.
    assert!(talk.store.hold_ask(talk.card, "p1", None).unwrap());
    assert!(talk.detail().await["card"].get("ask_with").is_none());
    assert!(talk.store.alert(talk.card).unwrap().is_some());

    // Held again, a newer plan is not the one held, and the Director's yes to the old one is refused.
    talk.store.hold_ask(talk.card, "p1", Some("Sample Director")).unwrap();
    talk.report(RunEventKind::Asked { ask: Ask { id: "p2".into(), kind: AskKind::Plan { plan: plan.into() } } });
    assert!(talk.detail().await["card"].get("ask_with").is_none(), "a newer plan is the owner's until it is held");
    assert_eq!(talk.store.proceed_held(talk.card, "p1"), Err("it waits on a newer plan now".to_string()));
    assert!(talk.store.tasks_of_card(talk.card).unwrap().is_empty(), "a refused yes puts nothing on the board");

    // The Director's yes: on the board in In progress, named after the plan, and queued until its work starts.
    talk.store.hold_ask(talk.card, "p2", Some("Sample Director")).unwrap();
    assert_eq!(talk.store.proceed_held(talk.card, "p2").as_deref(), Ok(plan));
    let detail = talk.detail().await;
    assert_eq!((detail["card"]["stage"].as_str(), detail["card"]["ask"].is_null()), (Some("queued"), true));
    assert!(detail["card"].get("ask_with").is_none());
    let tasks = talk.store.tasks_of_card(talk.card).unwrap();
    assert_eq!(tasks.iter().map(|task| (task.lane.as_str(), task.title.as_str())).collect::<Vec<_>>(), vec![("in_progress", "Stream the export")]);
    assert_eq!(talk.store.proceed_held(talk.card, "p2"), Err("it no longer waits on that plan".to_string()), "only once");
}

#[tokio::test]
async fn a_plan_or_question_answered_in_words_waits_no_more() {
    let talk = Talk::new().await;
    talk.report(RunEventKind::Session { session_id: "s1".into() });
    talk.report(RunEventKind::Asked { ask: Ask { id: "r2".into(), kind: AskKind::Plan { plan: "A plan.".into() } } });
    let (status, detail, _) = talk.press(InstructionKind::Message, "Not quite: use a full stop.").await;
    assert_eq!((status, detail["card"]["ask"].is_null()), (200, true));
    assert_eq!(talk.press(InstructionKind::Proceed, "A plan.").await.0, 409, "the plan was talked back to");
}

#[tokio::test]
async fn a_permission_is_allowed_or_denied() {
    let talk = Talk::new().await;
    talk.report(RunEventKind::Session { session_id: "s1".into() });
    talk.report(RunEventKind::Asked { ask: Ask { id: "r3".into(), kind: AskKind::Permission { action: "Run npm install".into(), secret: None } } });
    let permit = |ask: &str, allow: bool| serde_json::to_string(&Permit { ask: ask.into(), allow, always: false }).unwrap();
    assert_eq!(talk.press(InstructionKind::Permit, &permit("r9", true)).await.0, 409);
    let (status, detail, _) = talk.press(InstructionKind::Permit, &permit("r3", false)).await;
    assert_eq!((status, detail["messages"].as_array().unwrap().last().unwrap()["text"].as_str()), (200, Some("Deny")));
}

#[tokio::test]
async fn a_permission_allowed_always_says_so() {
    let talk = Talk::new().await;
    talk.report(RunEventKind::Session { session_id: "s1".into() });
    talk.report(RunEventKind::Asked { ask: Ask { id: "r3".into(), kind: AskKind::Permission { action: "Run cargo test".into(), secret: None } } });
    let always = serde_json::to_string(&Permit { ask: "r3".into(), allow: true, always: true }).unwrap();
    let (status, detail, _) = talk.press(InstructionKind::Permit, &always).await;
    assert_eq!((status, detail["messages"].as_array().unwrap().last().unwrap()["text"].as_str()), (200, Some("Always")));
}

#[tokio::test]
async fn stopping_withdraws_a_waiting_message_or_waits_for_the_machine() {
    let talk = Talk::new().await;
    assert_eq!(talk.press(InstructionKind::Cancel, "cancel").await.0, 409, "nothing to stop yet");

    let (_, _, waiting) = talk.press(InstructionKind::Message, "Hi").await;
    let (status, detail, cancel) = talk.press(InstructionKind::Cancel, "cancel").await;
    assert_eq!((status, detail["card"]["stage"].as_str()), (200, Some("drafting")), "withdrawn before it reached the agent");
    assert_eq!(talk.store.waiting(&HashMap::new(), None).unwrap(), vec![cancel], "the cancel still travels, and the message does not");
    assert!(!talk.store.waiting(&HashMap::new(), None).unwrap().contains(&waiting));

    talk.report(RunEventKind::Session { session_id: "s1".into() });
    let (_, _, sent) = talk.press(InstructionKind::Message, "Again").await;
    talk.store.acknowledge(sent.instruction.id).unwrap();
    talk.report(RunEventKind::Started);
    let (_, detail, _) = talk.press(InstructionKind::Cancel, "cancel").await;
    assert_eq!(detail["card"]["stage"], "running", "the machine has it, so its word ends it");
    talk.report(RunEventKind::Cancelled);
    assert_eq!(talk.stage().await, "your_turn", "a stopped turn leaves the conversation to the user");
}

#[tokio::test]
async fn what_the_agent_says_aloud_stays_in_the_conversation_and_moves_nothing() {
    let talk = Talk::new().await;
    talk.press(InstructionKind::Message, "Why is checkout slow?").await;
    talk.report(RunEventKind::Started);
    talk.report(RunEventKind::Said { text: "Checking the cart code.".into(), lang: Some("en".into()) });
    let detail = talk.detail().await;
    assert_eq!((detail["card"]["stage"].as_str(), roles(&detail)), (Some("running"), vec!["reply", "said"]));
    assert_eq!(detail["messages"][1]["lang"].as_str(), Some("en"));
    assert!(detail["messages"][0].get("lang").is_none(), "non-said messages carry no lang");
    talk.report(RunEventKind::TurnEnded { final_message: "The coupon lookup runs once per item.".into() });
    assert_eq!(roles(&talk.detail().await), vec!["reply", "said", "project_agent"], "a spoken line is not the written answer");
}

#[tokio::test]
async fn an_image_the_agent_showed_is_a_tag_in_the_conversation() {
    let talk = Talk::new().await;
    talk.press(InstructionKind::Message, "Show me the cart").await;
    talk.report(RunEventKind::Started);
    let id = uuid::Uuid::new_v4();
    talk.report(RunEventKind::Image { id, name: "cart.png".into(), caption: "The cart".into(), number: None, whiteboard: false, pasted: false, file: false });
    let detail = talk.detail().await;
    assert_eq!((detail["card"]["stage"].as_str(), roles(&detail)), (Some("running"), vec!["reply", "image"]));
    let tag: serde_json::Value = serde_json::from_str(detail["messages"][1]["text"].as_str().unwrap()).unwrap();
    assert_eq!(tag, serde_json::json!({ "id": id, "name": "cart.png", "caption": "The cart" }));
}

#[tokio::test]
async fn every_image_agents_showed_is_listed_newest_first_with_its_conversation() {
    let talk = Talk::new().await;
    talk.press(InstructionKind::Message, "Show me the cart").await;
    talk.report(RunEventKind::Started);
    let (first, second) = (uuid::Uuid::new_v4(), uuid::Uuid::new_v4());
    talk.report(RunEventKind::Image { id: first, name: "cart.png".into(), caption: "The cart".into(), number: None, whiteboard: false, pasted: false, file: false });
    talk.report(RunEventKind::Message { text: "There it is.".into() });
    talk.report(RunEventKind::Image { id: second, name: "checkout.png".into(), caption: String::new(), number: None, whiteboard: false, pasted: false, file: false });
    // Another conversation with none shows nothing.
    talk.store.call("POST", "/v1/cards", Some(json!({ "project_id": talk.project }))).await;

    let (status, images) = talk.store.call("GET", "/v1/images", None).await;
    assert_eq!(status, 200);
    let ids: Vec<&str> = images.as_array().unwrap().iter().map(|image| image["id"].as_str().unwrap()).collect();
    assert_eq!(ids, [second.to_string(), first.to_string()]);
    let newest = &images[0];
    assert_eq!(newest["card_id"], talk.card.to_string());
    assert_eq!((newest["name"].as_str(), newest["caption"].as_str()), (Some("checkout.png"), Some("")));
    assert_eq!((newest["project_name"].as_str(), newest["project_id"].as_str()), (Some("Sample"), Some(talk.project.to_string().as_str())));
    assert_eq!(newest["conversation"], talk.detail().await["card"]["title"]);
    assert!(newest["machine_name"].is_string() && newest["created_at"].as_i64().unwrap() > 0);
}

#[tokio::test]
async fn a_failure_is_said_and_the_conversation_carries_on() {
    let talk = Talk::new().await;
    talk.press(InstructionKind::Message, "Hi").await;
    talk.report(RunEventKind::Failed { reason: "claude was not found".into() });
    let detail = talk.detail().await;
    assert_eq!((detail["card"]["stage"].as_str(), roles(&detail)), (Some("drafting"), vec!["reply", "system"]));

    talk.report(RunEventKind::Session { session_id: "s1".into() });
    talk.press(InstructionKind::Message, "Again").await;
    talk.report(RunEventKind::Started);
    talk.report(RunEventKind::Rejected { reason: "Rejected by the Bridge Service".into() });
    assert_eq!(talk.stage().await, "running", "a refused message leaves the turn under way alone");
}

#[tokio::test]
async fn a_closed_conversation_carries_on_with_a_message() {
    let talk = Talk::new().await;
    talk.report(RunEventKind::Session { session_id: "s1".into() });
    talk.report(RunEventKind::TurnEnded { final_message: "Done.".into() });
    let (status, closed) = talk.store.call("POST", &format!("/v1/cards/{}/close", talk.card), None).await;
    assert_eq!((status, closed["card"]["stage"].as_str(), closed["card"]["outcome"].as_str()), (200, Some("history"), Some("done")));
    let (_, detail, _) = talk.press(InstructionKind::Message, "One more thing.").await;
    assert_eq!((detail["card"]["stage"].as_str(), detail["card"]["outcome"].as_str()), (Some("queued"), None));
}

/// Auto-approve switched in an App, for a project on the machine `GET /v1/projects` lists.
async fn switch(store: &CardStore, project: Uuid, kind: InstructionKind, text: &str) -> (u16, serde_json::Value, SignedInstruction) {
    switch_on(store, project, "access", kind, text).await
}

/// A switch made in an App for a project on the machine `GET /v1/projects` lists, sent to the project's `route` for it.
async fn switch_on(store: &CardStore, project: Uuid, route: &str, kind: InstructionKind, text: &str) -> (u16, serde_json::Value, SignedInstruction) {
    let (_, projects) = store.call("GET", "/v1/projects", None).await;
    let target = Target {
        machine_id: projects[0]["machine_id"].as_str().unwrap().parse().unwrap(),
        machine_name: "DESK".into(),
        project_id: project,
        project_name: "Sample".into(),
        card_id: Uuid::nil(),
        session_id: None,
        model: None,
        effort: None,
        from: None,
    };
    let signed = SignedInstruction::sign(&generate_key(), kind, Uuid::new_v4(), target, None, None, text.to_string());
    let path = format!("/v1/projects/{}/{route}", projects[0]["id"].as_str().unwrap());
    let (status, answer) = store.call("POST", &path, Some(serde_json::to_value(&signed).unwrap())).await;
    (status, answer, signed)
}

#[tokio::test]
async fn another_agent_is_queued_for_the_machine_on_the_projects_own_route() {
    let (store, project) = store_with_project();
    assert_eq!(switch_on(&store, project, "harness", InstructionKind::Access, "full_access").await.0, 400, "a change of access");
    assert_eq!(switch_on(&store, project, "access", InstructionKind::Harness, "codex").await.0, 400, "the agent has a route of its own");
    assert!(store.waiting(&HashMap::new(), None).unwrap().is_empty(), "nothing was queued");
    let (status, answer, sent) = switch_on(&store, project, "harness", InstructionKind::Harness, "codex").await;
    assert_eq!(status, 200, "{answer}");
    let busy = HashMap::from([(project, vec![(Uuid::new_v4(), false)])]);
    assert_eq!(store.waiting(&busy, Some(1)).unwrap(), vec![sent.clone()], "it does not wait for a conversation at work");

    let (_, card) = store.call("POST", "/v1/cards", Some(json!({ "project_id": project }))).await;
    let card_id = card["id"].as_str().unwrap();
    let on_a_card = SignedInstruction { instruction: Instruction { card_id: card_id.parse().unwrap(), ..sent.instruction }, ..sent };
    let path = format!("/v1/cards/{card_id}/instructions");
    assert_eq!(store.call("POST", &path, Some(serde_json::to_value(&on_a_card).unwrap())).await.0, 400, "the agent is not set on a Card");
}

#[tokio::test]
async fn a_conversation_keeps_the_agent_it_began_with() {
    let talk = Talk::new().await;
    let describe = |harness| {
        let listed = [ProjectInfo { id: talk.project, name: "Sample".to_string(), harness, access: Access::EditFolder, busy: false, director: false }];
        talk.store.describe(talk.machine, "DESK", &listed).unwrap();
    };
    // Nothing has reached an agent yet, so it takes the project's.
    describe(Harness::Codex);
    assert_eq!(talk.detail().await["card"]["harness"], "codex");
    assert!(talk.store.keeps_projects_agent(talk.card).unwrap());

    describe(Harness::Claude);
    talk.press(InstructionKind::Message, "Say why a coupon failed.").await;
    talk.store.set_harness(talk.card, Harness::Claude).unwrap();
    talk.report(RunEventKind::Session { session_id: "s1".into() });
    describe(Harness::Codex);
    let (_, projects) = talk.store.call("GET", "/v1/projects", None).await;
    assert_eq!(projects[0]["harness"], "codex");
    assert_eq!(talk.detail().await["card"]["harness"], "claude", "begun with Claude, it carries on with Claude");
    assert_eq!(talk.store.session_of(talk.card).unwrap().unwrap().harness, Some(Harness::Claude));
    assert!(!talk.store.keeps_projects_agent(talk.card).unwrap());
}

#[tokio::test]
async fn the_projects_say_which_agents_their_machine_offers() {
    let (store, _) = store_with_project();
    let (_, projects) = store.call("GET", "/v1/projects", None).await;
    assert!(projects[0].get("offered").is_none(), "a machine that has not said offers no switch");
    store.set_offered(&[Harness::Claude, Harness::Codex]).unwrap();
    let before = store.revision();
    store.set_offered(&[Harness::Claude, Harness::Codex]).unwrap();
    assert_eq!(store.revision(), before, "saying the same again changes nothing");
    let (_, projects) = store.call("GET", "/v1/projects", None).await;
    assert_eq!(projects[0]["offered"], json!(["claude", "codex"]));
}

#[tokio::test]
async fn auto_approve_is_queued_for_the_machine_even_while_the_folder_is_busy() {
    let (store, project) = store_with_project();
    let (status, answer, sent) = switch(&store, project, InstructionKind::Access, "full_access").await;
    assert_eq!(status, 200, "{answer}");
    // A conversation holds the folder. A change of access does not wait for it.
    let busy = HashMap::from([(project, vec![(Uuid::new_v4(), false)])]);
    assert_eq!(store.waiting(&busy, Some(1)).unwrap(), vec![sent.clone()]);
    store.acknowledge(sent.instruction.id).unwrap();
    assert!(store.waiting(&HashMap::new(), None).unwrap().is_empty(), "it is offered until the machine has dealt with it");
}

#[tokio::test]
async fn auto_approve_takes_only_a_change_of_access_for_this_project() {
    let (store, project) = store_with_project();
    assert_eq!(switch(&store, project, InstructionKind::Message, "full_access").await.0, 400, "another kind of instruction");
    assert_eq!(switch(&store, Uuid::new_v4(), InstructionKind::Access, "full_access").await.0, 400, "signed for another project");
    assert!(store.waiting(&HashMap::new(), None).unwrap().is_empty(), "nothing was queued");

    let (_, card) = store.call("POST", "/v1/cards", Some(json!({ "project_id": project }))).await;
    let card_id = card["id"].as_str().unwrap();
    let (_, _, access) = switch(&store, project, InstructionKind::Access, "full_access").await;
    let on_a_card = SignedInstruction { instruction: Instruction { card_id: card_id.parse().unwrap(), ..access.instruction }, ..access };
    let path = format!("/v1/cards/{card_id}/instructions");
    assert_eq!(store.call("POST", &path, Some(serde_json::to_value(&on_a_card).unwrap())).await.0, 400, "access is not set on a Card");
}

#[tokio::test]
async fn the_projects_say_what_their_agents_may_do() {
    let (store, project) = store_with_project();
    let (_, projects) = store.call("GET", "/v1/projects", None).await;
    assert_eq!(projects[0]["access"], "edit_folder");
    let machine = projects[0]["machine_id"].as_str().unwrap().parse().unwrap();
    let listed = [ProjectInfo { id: project, name: "Sample".to_string(), harness: Harness::Claude, access: Access::FullAccess, busy: false, director: false }];
    store.describe(machine, "DESK", &listed).unwrap();
    let (_, projects) = store.call("GET", "/v1/projects", None).await;
    assert_eq!(projects[0]["access"], "full_access");
}

#[test]
fn a_database_from_the_earlier_version_is_upgraded_in_place() {
    let path = std::env::temp_dir().join(format!("unimatrix-{}.db", Uuid::new_v4()));
    let path_text = path.to_str().unwrap().to_string();
    {
        let old = Connection::open(&path).unwrap();
        old.execute_batch(
            "CREATE TABLE cards (id TEXT PRIMARY KEY, account_id TEXT NOT NULL, project_id TEXT NOT NULL,
                 machine_id TEXT NOT NULL, project_name TEXT NOT NULL, title TEXT NOT NULL,
                 brief TEXT NOT NULL DEFAULT '', stage TEXT NOT NULL, outcome TEXT, session_id TEXT,
                 last_agent_message TEXT, reply_draft TEXT NOT NULL DEFAULT '',
                 current_instruction TEXT, created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL);
             INSERT INTO cards (id, account_id, project_id, machine_id, project_name, title, stage, session_id, created_at, updated_at)
                 VALUES ('kept', 'a', 'p', 'm', 'P', 'Kept', 'awaiting_approval', 's1', 0, 0),
                        ('draft', 'a', 'p', 'm', 'P', 'Draft', 'planning', NULL, 0, 0);
             CREATE TABLE projects (id TEXT PRIMARY KEY, machine_id TEXT NOT NULL, name TEXT NOT NULL, harness TEXT NOT NULL, busy INTEGER NOT NULL);
             INSERT INTO projects VALUES ('p', 'm', 'P', 'codex', 0);",
        )
        .unwrap();
    }
    for round in 0..2 {
        let db = open_database(&path_text).unwrap();
        let stage = |id: &str| -> (String, String, String) {
            db.query_row("SELECT title, stage, ask FROM cards WHERE id = ?1", [id], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?))).unwrap()
        };
        assert_eq!(stage("kept"), ("Kept".into(), "your_turn".into(), String::new()), "it had reached the agent");
        assert_eq!(stage("draft").1, "drafting", "nothing had reached the agent");
        let harness = |id: &str| -> Option<String> { db.query_row("SELECT harness FROM cards WHERE id = ?1", [id], |row| row.get(0)).unwrap() };
        assert_eq!((harness("kept").as_deref(), harness("draft")), (Some("codex"), None), "a session keeps the agent it is in, a draft takes the project's (round {round})");
        let number = |id: &str| -> Option<i64> { db.query_row("SELECT number FROM cards WHERE id = ?1", [id], |row| row.get(0)).unwrap() };
        assert_eq!((number("draft"), number("kept")), (Some(1), Some(2)), "the conversations open already are numbered, and keep it (round {round})");
        db.execute("UPDATE projects SET harness = 'claude'", []).unwrap();
    }
    let _ = std::fs::remove_file(&path);
}

#[tokio::test]
async fn cards_a_task_hub_used_to_hold_are_taken_in() {
    let (store, project) = store_with_project();
    let machine: String = store.db.lock().unwrap().query_row("SELECT id FROM machines", [], |row| row.get(0)).unwrap();
    let card = |id: &str, stage: &str| {
        json!({ "id": id, "account_id": "someone@the-hub", "project_id": project, "machine_id": machine, "project_name": "Sample",
            "title": id, "brief": "b", "stage": stage, "outcome": null, "created_at": 1, "updated_at": 2, "kind": "task",
            "a_column_this_version_does_not_have": 1 })
    };
    let tables = json!({
        "cards": [card("done", "your_turn"), card("checking", "check"), card("working", "running")],
        "messages": [{ "id": 7, "card_id": "done", "role": "project_agent", "text": "Finished.", "created_at": 3 }],
        "instructions": [{ "id": "i1", "card_id": "working", "machine_id": machine, "project_id": project, "kind": "execute", "body": "{}", "state": "pending" }],
    });
    assert_eq!(store.import(&tables).unwrap(), 3);
    assert_eq!(store.import(&tables).unwrap(), 0, "taking them in twice adds nothing");

    let (_, cards) = store.call("GET", "/v1/cards", None).await;
    let stage_of = |id: &str| cards.as_array().unwrap().iter().find(|card| card["id"] == id).unwrap()["stage"].clone();
    assert_eq!(stage_of("done"), "your_turn");
    assert_eq!(stage_of("checking"), "history");
    assert_eq!(stage_of("working"), "history");
    let (_, detail) = store.call("GET", "/v1/cards/done", None).await;
    assert_eq!(detail["messages"][0]["text"], "Finished.");
    assert!(store.waiting(&HashMap::new(), None).unwrap().is_empty(), "nothing from before is run again");
}

fn said(from_user: bool, text: &str) -> SessionMessage {
    SessionMessage { from_user, text: text.to_string() }
}

#[tokio::test]
async fn a_terminal_session_becomes_a_card_waiting_for_the_user() {
    let (store, project) = store_with_project();
    let messages = [said(true, "Fix the login bug"), said(false, "Looking."), said(false, "Fixed. Commit it?")];
    let id = store.adopt_session(project, "s-1", "Login bug", &messages).unwrap();
    let (_, detail) = store.call("GET", &format!("/v1/cards/{id}"), None).await;
    let card = &detail["card"];
    assert_eq!((card["stage"].as_str(), card["session_id"].as_str()), (Some("your_turn"), Some("s-1")));
    assert_eq!(card["title"], "Login bug");
    assert_eq!(card["last_agent_message"], "Fixed. Commit it?");
    assert_eq!(roles(&detail), vec!["reply", "project_agent", "project_agent"]);
    // It is a conversation like any other, so it is on Home.
    let (_, cards) = store.call("GET", "/v1/cards", None).await;
    assert_eq!(cards[0]["id"], id.to_string());

    let session = store.session_of(id).unwrap().unwrap();
    assert_eq!((session.project_id, session.session_id.as_str(), session.stage), (project, "s-1", Stage::YourTurn));
    assert!(store.adopt_session(Uuid::new_v4(), "s-2", "Elsewhere", &messages).is_err());
}

#[tokio::test]
async fn only_the_end_of_a_long_session_is_taken() {
    let (store, project) = store_with_project();
    let messages: Vec<SessionMessage> = (0..200).map(|n| said(n % 2 == 0, &format!("message {n}"))).collect();
    let id = store.adopt_session(project, "s-1", "", &messages).unwrap();
    let (_, detail) = store.call("GET", &format!("/v1/cards/{id}"), None).await;
    let texts: Vec<&str> = detail["messages"].as_array().unwrap().iter().map(|m| m["text"].as_str().unwrap()).collect();
    assert_eq!((texts.len(), texts[0], *texts.last().unwrap()), (80, "message 120", "message 199"));
    assert_eq!(detail["card"]["title"], "Terminal session", "an untitled session gets a name");
}

#[tokio::test]
async fn what_was_said_in_a_terminal_reaches_the_card_and_brings_it_back() {
    let (store, project) = store_with_project();
    let id = store.adopt_session(project, "s-1", "Bug", &[said(true, "Fix it"), said(false, "Done.")]).unwrap();
    store.call("POST", &format!("/v1/cards/{id}/close"), None).await;
    let before = store.revision();
    store.catch_up(id, &[said(true, "Also add a test"), said(false, "Added.")]).unwrap();
    assert!(store.revision() > before);
    let (_, detail) = store.call("GET", &format!("/v1/cards/{id}"), None).await;
    assert_eq!(roles(&detail), vec!["reply", "project_agent", "reply", "project_agent"]);
    assert_eq!((detail["card"]["stage"].as_str(), detail["card"]["outcome"].as_str()), (Some("your_turn"), None));
    assert_eq!(detail["card"]["last_agent_message"], "Added.");
}

#[tokio::test]
async fn a_message_waits_while_the_session_is_open_in_a_terminal() {
    let (store, project) = store_with_project();
    let id = store.adopt_session(project, "s-1", "Bug", &[said(true, "Fix it"), said(false, "Done.")]).unwrap();
    store.set_terminal(id, true).unwrap();
    let (_, card) = store.call("GET", &format!("/v1/cards/{id}"), None).await;
    assert_eq!(card["card"]["terminal"], true);
    let machine_id = card["card"]["machine_id"].as_str().unwrap().parse().unwrap();
    let target = Target {
        machine_id,
        machine_name: "DESK".into(),
        project_id: project,
        project_name: "Sample".into(),
        card_id: id,
        session_id: Some("s-1".into()),
        model: None,
        effort: None,
        from: None,
    };
    let message = SignedInstruction::sign(&generate_key(), InstructionKind::Message, Uuid::new_v4(), target, None, None, "Thanks".into());
    let path = format!("/v1/cards/{id}/instructions");
    let (status, answer) = store.call("POST", &path, Some(serde_json::to_value(&message).unwrap())).await;
    assert_eq!(status, 409, "{answer}");
    store.set_terminal(id, false).unwrap();
    let (status, _) = store.call("POST", &path, Some(serde_json::to_value(&message).unwrap())).await;
    assert_eq!(status, 200);
}

#[tokio::test]
async fn a_phone_is_told_only_when_a_card_needs_its_user_and_what_it_asks() {
    let talk = Talk::new().await;
    assert_eq!(talk.store.alert(talk.card).unwrap(), None, "a new conversation is not news");
    talk.report(RunEventKind::Session { session_id: "s1".into() });
    talk.report(RunEventKind::TurnEnded { final_message: "Fixed. Commit it?".into() });
    let alert = talk.store.alert(talk.card).unwrap().unwrap();
    assert_eq!((alert.project.as_str(), alert.stage.as_str(), alert.text.as_str(), alert.asking), ("Sample", "your_turn", "Fixed. Commit it?", None));

    talk.report(RunEventKind::Asked { ask: Ask { id: "r".into(), kind: AskKind::Plan { plan: "# Plan: Greet\n\nThe greeting names Robin.\n\n## Context\nOne file.".into() } } });
    let alert = talk.store.alert(talk.card).unwrap().unwrap();
    assert_eq!((alert.asking.as_deref(), alert.text.as_str()), (Some("plan"), "The greeting names Robin."), "up to the first heading");

    talk.report(RunEventKind::Failed { reason: "claude was not found".into() });
    assert_eq!(talk.store.alert(talk.card).unwrap().unwrap().text, "claude was not found");
    talk.store.call("POST", &format!("/v1/cards/{}/close", talk.card), None).await;
    assert_eq!(talk.store.alert(talk.card).unwrap(), None, "a Card the user closed is not news");
}

// ----- the board ---------------------------------------------------------------------------------

/// Puts briefed cards in To do, moves them to Next and readies the start, the way an App does
/// before signing Proceed. Answers the Talk for the conversation, the cards, and the text to sign.
async fn board_talk(briefs: &[(&str, &str)]) -> (Talk, Vec<Uuid>, String) {
    let (store, project) = store_with_project();
    let mut ids = Vec::new();
    for (title, brief) in briefs {
        let (status, task) = store.call("POST", &format!("/v1/projects/{project}/tasks"), Some(json!({ "title": title, "lane": "todo", "brief": brief }))).await;
        assert_eq!(status, 200, "{task}");
        let id: Uuid = task["id"].as_str().unwrap().parse().unwrap();
        let (status, moved) = store.call("POST", &format!("/v1/projects/{project}/tasks/{id}"), Some(json!({ "lane": "next" }))).await;
        assert_eq!(status, 200, "{moved}");
        ids.push(id);
    }
    let (status, ready) = store.call("POST", &format!("/v1/projects/{project}/tasks/start"), None).await;
    assert_eq!(status, 200, "{ready}");
    let card = &ready["card"];
    let talk = Talk { machine: card["machine_id"].as_str().unwrap().parse().unwrap(), card: card["id"].as_str().unwrap().parse().unwrap(), store, project };
    (talk, ids, ready["text"].as_str().unwrap().to_string())
}

#[tokio::test]
async fn ideas_keep_their_notes_until_briefed_and_only_briefed_cards_go_to_next() {
    let (store, project) = store_with_project();
    let tasks = format!("/v1/projects/{project}/tasks");
    let (status, idea) = store.call("POST", &tasks, Some(json!({ "note": "the cart could say why a coupon failed", "spoken": true }))).await;
    assert_eq!(status, 200, "{idea}");
    assert_eq!((idea["lane"].as_str(), idea["title"].as_str()), (Some("ideas"), Some("the cart could say why a coupon failed")), "a spoken note names it");
    assert_eq!(idea["notes"][0]["spoken"], true);
    let id: Uuid = idea["id"].as_str().unwrap().parse().unwrap();
    let card = format!("{tasks}/{id}");
    assert_eq!(store.call("POST", &card, Some(json!({ "lane": "in_progress" }))).await.0, 409, "only Start moves a card to In progress");
    let (status, refused) = store.call("POST", &card, Some(json!({ "lane": "next" }))).await;
    assert!(status == 409 && refused["error"].as_str().unwrap().contains("brief it first"), "{refused}");
    let noted = store.add_note(id, TaskNote { text: "keep the old message for unknown codes".into(), spoken: false, at: 0 }).unwrap();
    assert_eq!(noted.notes.len(), 2);
    store.set_briefing(id, true, None).unwrap();
    assert!(store.change_task(id, TaskChange { brief: Some("x".into()), ..Default::default() }).unwrap_err().contains("being written"));
    store.set_briefing(id, false, Some("Say why a coupon failed.")).unwrap();
    let briefed = store.task(id).unwrap().unwrap();
    assert_eq!((briefed.lane.as_str(), briefed.brief.as_str()), ("todo", "Say why a coupon failed."), "a briefed idea goes to To do");
    let (_, moved) = store.call("POST", &card, Some(json!({ "lane": "next" }))).await;
    assert_eq!(moved["lane"], "next");
    let (_, back) = store.call("POST", &card, Some(json!({ "lane": "todo", "title": "Say why a coupon failed" }))).await;
    assert_eq!((back["lane"].as_str(), back["title"].as_str()), (Some("todo"), Some("Say why a coupon failed")), "and comes back out");
    let (_, listed) = store.call("GET", &tasks, None).await;
    assert_eq!(listed.as_array().unwrap().len(), 1);
    assert_eq!(store.call("DELETE", &card, None).await.0, 200);
    assert!(store.tasks_of(project).unwrap().is_empty());
    assert_eq!(store.call("POST", &format!("/v1/projects/{}/tasks", Uuid::new_v4()), Some(json!({ "title": "x" }))).await.0, 404, "another machine's project");
    let (status, nothing) = store.call("POST", &format!("{tasks}/start"), None).await;
    assert!(status == 409 && nothing["error"].as_str().unwrap().contains("Next first"), "{nothing}");
}

#[tokio::test]
async fn a_brief_that_cannot_be_written_says_why_until_one_is() {
    let (store, project) = store_with_project();
    let task = store.add_task(project, "Coupons", "todo", None, None, None).unwrap();
    let id: Uuid = task.id.parse().unwrap();
    store.set_briefing(id, true, None).unwrap();
    store.brief_failed(id, "claude was not found").unwrap();
    let failed = store.task(id).unwrap().unwrap();
    assert!(!failed.briefing && failed.problem.as_deref() == Some("The brief could not be written: claude was not found"), "{failed:?}");
    store.set_briefing(id, false, Some("Say why a coupon failed.")).unwrap();
    assert_eq!(store.task(id).unwrap().unwrap().problem, None);
}

/// A long brief comes back whole. One over the limit is refused with both numbers, and nothing of that change is kept.
#[test]
fn a_long_brief_is_kept_whole_and_one_over_the_limit_is_refused() {
    let (store, project) = store_with_project();
    let id: Uuid = store.add_task(project, "Coupons", "todo", None, None, None).unwrap().id.parse().unwrap();
    let change = |title: &str, brief: String| store.change_task(id, TaskChange { title: Some(title.into()), brief: Some(brief), ..Default::default() });
    let long = format!("{} The end.", "x".repeat(59_991));
    assert_eq!(long.chars().count(), 60_000);
    assert_eq!(change("Coupons", long.clone()).unwrap().brief, long);
    let before = store.task(id).unwrap();
    let refused = change("Receipts", "x".repeat(100_001)).unwrap_err();
    assert!(refused.contains("100,001") && refused.contains("100,000"), "{refused}");
    assert_eq!(store.task(id).unwrap(), before);
}

#[tokio::test]
async fn a_card_in_next_starts_once_with_the_brief_the_user_read() {
    let (talk, ids, text) = board_talk(&[("Say why a coupon failed", "Say why a coupon failed.")]).await;
    assert_eq!(text, "Say why a coupon failed.", "one card's text is its brief");
    assert_eq!(talk.press(InstructionKind::Proceed, "Another brief.").await.0, 409, "the brief changed since it was read");
    let (status, detail, started) = talk.press(InstructionKind::Proceed, &text).await;
    assert_eq!((status, detail["card"]["stage"].as_str()), (200, Some("queued")), "{detail}");
    assert_eq!(roles(&detail), vec!["reply"], "the brief is the user's first message");
    assert_eq!(detail["tasks"][0]["lane"], "in_progress", "the conversation knows its card");
    assert_eq!(talk.store.waiting(&HashMap::new(), None).unwrap(), vec![started]);
    assert_eq!(talk.press(InstructionKind::Proceed, &text).await.0, 409, "a second start is refused");
    let id = ids[0];
    assert!(talk.store.change_task(id, TaskChange { brief: Some("Rewritten".into()), ..Default::default() }).is_err(), "a started card keeps its brief");
    talk.store.set_briefing(id, false, Some("A late rewrite")).unwrap();
    assert_eq!(talk.store.task(id).unwrap().unwrap().brief, "Say why a coupon failed.", "a late brief doesn't land on a started card");
    assert!(!talk.store.task_done(talk.card, false).unwrap(), "cards from Next wait for work that changed files");
    assert!(talk.store.task_done(talk.card, true).unwrap());
    let done = talk.store.task(id).unwrap().unwrap();
    assert_eq!(done.lane, "done");
    assert!(done.done_at.is_some());
}

#[tokio::test]
async fn the_cards_in_next_start_together_as_one_task_and_finish_together() {
    let (talk, ids, text) = board_talk(&[("Coupon reasons", "Say why a coupon failed."), ("Newest reviews", "Sort reviews newest first.")]).await;
    assert!(text.starts_with("Carry out these 2 cards together") && text.contains("## 1. Coupon reasons\n\nSay why a coupon failed.") && text.contains("## 2. Newest reviews"), "{text}");
    let (_, detail) = talk.store.call("GET", &format!("/v1/cards/{}", talk.card), None).await;
    assert_eq!(detail["card"]["title"], "Coupon reasons and 1 more");
    // A card put in Next after Start was pressed is not what the user signed.
    let late = talk.store.add_task(talk.project, "Late", "todo", None, Some("Late."), None).unwrap();
    talk.store.change_task(late.id.parse().unwrap(), TaskChange { lane: Some("next".into()), ..Default::default() }).unwrap();
    let (status, refused, _) = talk.press(InstructionKind::Proceed, &text).await;
    assert!(status == 409 && refused["error"].as_str().unwrap().contains("Press Start again"), "{refused}");
    talk.store.change_task(late.id.parse().unwrap(), TaskChange { lane: Some("todo".into()), ..Default::default() }).unwrap();
    let (status, detail, _) = talk.press(InstructionKind::Proceed, &text).await;
    assert_eq!(status, 200, "{detail}");
    assert_eq!(detail["tasks"].as_array().unwrap().len(), 2);
    for id in &ids {
        let task = talk.store.task(*id).unwrap().unwrap();
        assert_eq!((task.lane.as_str(), task.card_id.as_deref()), ("in_progress", Some(talk.card.to_string().as_str())), "one conversation for both");
    }
    assert_eq!(talk.store.task(late.id.parse().unwrap()).unwrap().unwrap().lane, "todo", "the late card waits");
    assert!(talk.store.task_done(talk.card, true).unwrap());
    assert!(ids.iter().all(|id| talk.store.task(*id).unwrap().unwrap().lane == "done"), "they finish together");
}

#[tokio::test]
async fn an_agents_start_runs_only_what_the_user_was_shown() {
    let (store, project) = store_with_project();
    let task = store.add_task(project, "Coupons", "todo", None, Some("Say why a coupon failed."), None).unwrap();
    let id: Uuid = task.id.parse().unwrap();
    store.change_task(id, TaskChange { lane: Some("next".into()), ..Default::default() }).unwrap();
    assert!(store.start_next(project, "Something else.").unwrap_err().contains("changed since"));
    let card = store.start_next(project, "Say why a coupon failed.").unwrap();
    let started = store.task(id).unwrap().unwrap();
    assert_eq!((started.lane.as_str(), started.card_id.as_deref()), ("in_progress", Some(card.to_string().as_str())));
    assert!(store.start_next(project, "Say why a coupon failed.").is_err(), "a second start is refused");
}

#[tokio::test]
async fn started_cards_that_do_not_get_their_work_done_go_back_to_to_do_saying_why() {
    for (event, says) in [
        (RunEventKind::Failed { reason: "claude was not found".into() }, "claude was not found"),
        (RunEventKind::Cancelled, "It was stopped before it finished."),
        (RunEventKind::Rejected { reason: "Rejected by the Bridge Service: it was approved more than 7 days ago.".into() }, "approved more than 7 days ago"),
    ] {
        let (talk, ids, text) = board_talk(&[("Coupon reasons", "Say why a coupon failed."), ("Newest reviews", "Sort reviews newest first.")]).await;
        talk.press(InstructionKind::Proceed, &text).await;
        talk.report(event);
        for id in &ids {
            let back = talk.store.task(*id).unwrap().unwrap();
            assert_eq!(back.lane, "todo");
            assert!(back.problem.as_deref().unwrap_or_default().contains(says), "{back:?}");
            assert_eq!(back.card_id.as_deref(), Some(talk.card.to_string().as_str()), "its conversation stays, to be carried on");
            talk.store.change_task(*id, TaskChange { lane: Some("next".into()), ..Default::default() }).unwrap();
        }
        let (status, again) = talk.store.call("POST", &format!("/v1/projects/{}/tasks/start", talk.project), None).await;
        assert_eq!((status, again["card"]["id"].as_str()), (200, Some(talk.card.to_string().as_str())), "a new start carries the same conversation on");
    }
}

#[tokio::test]
async fn a_new_start_carries_a_conversation_on_only_with_the_projects_agent() {
    let (talk, ids, text) = board_talk(&[("Coupon reasons", "Say why a coupon failed.")]).await;
    talk.press(InstructionKind::Proceed, &text).await;
    talk.store.set_harness(talk.card, Harness::Claude).unwrap();
    working(&talk);
    talk.report(RunEventKind::Failed { reason: "claude was not found".into() });
    talk.store.change_task(ids[0], TaskChange { lane: Some("next".into()), ..Default::default() }).unwrap();
    let listed = [ProjectInfo { id: talk.project, name: "Sample".to_string(), harness: Harness::Codex, access: Access::EditFolder, busy: false, director: false }];
    talk.store.describe(talk.machine, "DESK", &listed).unwrap();
    let (status, again) = talk.store.call("POST", &format!("/v1/projects/{}/tasks/start", talk.project), None).await;
    assert_eq!(status, 200, "{again}");
    assert_ne!(again["card"]["id"].as_str(), Some(talk.card.to_string().as_str()), "the project's new agent starts a conversation of its own");
    assert_eq!(again["card"]["harness"], "codex");
    assert_eq!(talk.detail().await["card"]["harness"], "claude", "the one before keeps its agent");
}

/// How a conversation's board work last ended, as the Apps read it, and the alert's `asking` for it.
async fn ending(talk: &Talk) -> (Option<String>, Option<String>) {
    let detail = talk.detail().await;
    let how = detail["card"]["task_end"]["how"].as_str().map(str::to_string);
    (how, talk.store.alert(talk.card).unwrap().and_then(|alert| alert.asking))
}

/// The agent took the work, in a session of its own.
fn working(talk: &Talk) {
    talk.report(RunEventKind::Session { session_id: format!("session-{}", talk.card) });
    talk.report(RunEventKind::Started);
}

/// What happened so far is moved back in time, so what follows is not in the same second.
fn earlier(talk: &Talk) {
    let db = talk.store.db.lock().unwrap();
    db.execute("UPDATE messages SET created_at = created_at - 10 WHERE card_id = ?1", [talk.card.to_string()]).unwrap();
    db.execute("UPDATE cards SET turn_at = turn_at - 10 WHERE id = ?1", [talk.card.to_string()]).unwrap();
    db.execute("UPDATE tasks SET ended_at = ended_at - 10 WHERE card_id = ?1 AND ended_at IS NOT NULL", [talk.card.to_string()]).unwrap();
}

#[tokio::test]
async fn how_board_work_ended_is_on_its_conversation_and_its_alert_for_that_turn_only() {
    // Done: the work changed files, so the cards moved to Done as the turn ended.
    let (talk, ids, text) = board_talk(&[("Coupon reasons", "Say why a coupon failed."), ("Newest reviews", "Sort reviews newest first.")]).await;
    talk.press(InstructionKind::Proceed, &text).await;
    earlier(&talk);
    working(&talk);
    assert_eq!(ending(&talk).await, (None, None), "nothing has ended while it works");
    assert!(talk.store.task_done(talk.card, true).unwrap());
    talk.report(RunEventKind::TurnEnded { final_message: "Both are in place.".into() });
    let end = talk.detail().await["card"]["task_end"].clone();
    assert_eq!((end["how"].as_str(), end["title"].as_str(), end["more"].as_i64(), end["problem"].as_str()), (Some("done"), Some("Coupon reasons"), Some(1), None), "{end}");
    let alert = talk.store.alert(talk.card).unwrap().unwrap();
    assert_eq!((alert.asking.as_deref(), alert.text.as_str(), alert.title.as_str()), (Some("done"), "Both are in place.", "Coupon reasons and 1 more"));
    // The next turn in the same conversation is the user's turn again, and the ending stays as it was.
    let (status, _, _) = talk.press(InstructionKind::Message, "Thanks").await;
    assert_eq!(status, 200);
    working(&talk);
    talk.report(RunEventKind::TurnEnded { final_message: "You're welcome.".into() });
    assert_eq!(ending(&talk).await, (Some("done".into()), None));
    assert_eq!(talk.detail().await["card"]["task_end"], end, "the same ending, so nothing is told twice");
    let _ = ids;

    // Done by its agent: it moved its card to Done itself, so the turn's end moves nothing and it is done all the same.
    let (talk, ids, text) = board_talk(&[("Coupon reasons", "Say why a coupon failed.")]).await;
    talk.press(InstructionKind::Proceed, &text).await;
    earlier(&talk);
    working(&talk);
    talk.store.change_task(ids[0], TaskChange { lane: Some("done".into()), ..Default::default() }).unwrap();
    assert_eq!(ending(&talk).await, (Some("done".into()), None), "told at once in the App, and on the phone when the turn ends");
    assert!(!talk.store.task_done(talk.card, false).unwrap());
    talk.report(RunEventKind::TurnEnded { final_message: "Done, and the card is in Done.".into() });
    assert_eq!(ending(&talk).await, (Some("done".into()), Some("done".into())));

    // Done by its agent, and then the user allows something and adds a word in the same turn: still this turn's.
    let (talk, ids, text) = board_talk(&[("Coupon reasons", "Say why a coupon failed.")]).await;
    talk.press(InstructionKind::Proceed, &text).await;
    earlier(&talk);
    working(&talk);
    talk.store.change_task(ids[0], TaskChange { lane: Some("done".into()), ..Default::default() }).unwrap();
    earlier(&talk);
    let ask = Ask { id: "permission-1".into(), kind: AskKind::Permission { action: "Run git commit".into(), secret: None } };
    talk.report(RunEventKind::Asked { ask });
    let allow = serde_json::to_string(&Permit { ask: "permission-1".into(), allow: true, always: false }).unwrap();
    assert_eq!(talk.press(InstructionKind::Permit, &allow).await.0, 200);
    talk.report(RunEventKind::Started);
    assert_eq!(talk.press(InstructionKind::Message, "And push it").await.0, 200);
    talk.report(RunEventKind::TurnEnded { final_message: "Committed and pushed.".into() });
    assert_eq!(ending(&talk).await, (Some("done".into()), Some("done".into())), "Allow and a word sent mid-run belong to the same turn");

    // Open: the run ended without changing a file, so the card is still In progress.
    let (talk, ids, text) = board_talk(&[("Coupon reasons", "Say why a coupon failed.")]).await;
    talk.press(InstructionKind::Proceed, &text).await;
    earlier(&talk);
    working(&talk);
    assert!(!talk.store.task_done(talk.card, false).unwrap());
    talk.report(RunEventKind::TurnEnded { final_message: "I need to know which coupons.".into() });
    assert_eq!(talk.store.task(ids[0]).unwrap().unwrap().lane, "in_progress");
    assert_eq!(ending(&talk).await, (Some("open".into()), None), "open work is the user's turn");

    // Unfinished: the work failed, so the card is back in To do with the problem.
    let (talk, _, text) = board_talk(&[("Coupon reasons", "Say why a coupon failed.")]).await;
    talk.press(InstructionKind::Proceed, &text).await;
    earlier(&talk);
    working(&talk);
    talk.report(RunEventKind::Failed { reason: "claude was not found".into() });
    let end = talk.detail().await["card"]["task_end"].clone();
    assert_eq!((end["how"].as_str(), end["problem"].as_str()), (Some("unfinished"), Some("claude was not found")), "{end}");
    let alert = talk.store.alert(talk.card).unwrap().unwrap();
    assert_eq!((alert.asking.as_deref(), alert.text.as_str()), (Some("unfinished"), "claude was not found"));

    // Stopped by the user: back in To do, and nothing to tell.
    let (talk, ids, text) = board_talk(&[("Coupon reasons", "Say why a coupon failed.")]).await;
    talk.press(InstructionKind::Proceed, &text).await;
    working(&talk);
    talk.report(RunEventKind::Cancelled);
    assert_eq!(talk.store.task(ids[0]).unwrap().unwrap().lane, "todo");
    assert_eq!(ending(&talk).await, (None, None));

    // A card the user moves to Done themselves, never started, has no ending either.
    let (store, project) = store_with_project();
    let task = store.add_task(project, "Tidy", "todo", None, None, None).unwrap();
    let moved = store.change_task(task.id.parse().unwrap(), TaskChange { lane: Some("done".into()), ..Default::default() }).unwrap();
    assert_eq!(moved.lane, "done");
    let ended: Option<String> = store.db.lock().unwrap().query_row("SELECT ended FROM tasks WHERE id = ?1", [&task.id], |row| row.get(0)).unwrap();
    assert_eq!(ended, None);
}

/// The board card a conversation says it works on, in the list and in the conversation alike.
async fn works_on(store: &CardStore, card: Uuid) -> Option<serde_json::Value> {
    let (_, listed) = store.call("GET", "/v1/cards", None).await;
    let (_, read) = store.call("GET", &format!("/v1/cards/{card}"), None).await;
    let shown = listed.as_array().unwrap().iter().find(|shown| shown["id"] == card.to_string()).unwrap();
    assert_eq!(shown.get("task"), read["card"].get("task"));
    shown.get("task").cloned()
}

/// The Apps' Home shows what an agent works on from the list alone: the first of its cards in In progress and how many
/// more there are, and nothing once they are done. An agent a Director started keeps its card's title.
#[tokio::test]
async fn the_list_names_the_board_card_an_agent_works_on() {
    let (talk, ids, text) = board_talk(&[("Coupon reasons", "Say why a coupon failed."), ("Newest reviews", "Sort reviews newest first.")]).await;
    let lanes = || ids.iter().map(|id| talk.store.task(*id).unwrap().unwrap().lane).collect::<Vec<_>>();
    talk.press(InstructionKind::Proceed, &text).await;
    working(&talk);
    assert_eq!(lanes(), ["in_progress", "in_progress"]);
    let first = json!({ "id": ids[0], "title": "Coupon reasons", "lane": "in_progress", "more": 1 });
    assert_eq!(works_on(&talk.store, talk.card).await, Some(first));
    assert!(talk.store.task_done(talk.card, true).unwrap());
    assert_eq!(lanes(), ["done", "done"]);
    assert_eq!(works_on(&talk.store, talk.card).await, None, "left out once they are done");

    let (store, project, director, cards) = directed_board();
    store.hand_out(project, director, &[hand(cards[0])], "press", i64::MAX).unwrap();
    let agent = store.create_agent_card(project, "Agent", None, Some(director)).unwrap();
    assert_eq!(works_on(&store, agent).await, None, "no card yet");
    store.dispatched(cards[0], agent, None, None).unwrap();
    let on = |lane: &str| Some(json!({ "id": cards[0], "title": "Coupons", "lane": lane, "more": 0 }));
    assert_eq!(works_on(&store, agent).await, on("in_progress"));
    assert!(store.finished(cards[0], None).unwrap());
    assert_eq!(works_on(&store, agent).await, on("done"), "it keeps its card's title");
    assert_eq!(works_on(&store, director).await, None, "a Director works on no card itself");
}

#[tokio::test]
async fn work_proceeded_from_a_plan_is_named_by_the_plans_first_line_not_the_greeting() {
    let talk = Talk::new().await;
    let (status, detail, _) = talk.press(InstructionKind::Message, "Hi there. I think there is an uh issue with the uh checkout").await;
    assert_eq!((status, detail["card"]["title"].as_str()), (200, Some("Hi there. I think there is an uh issue with the uh checkout")), "the first message names the conversation");
    working(&talk);
    let plan = "# Plan: Coupon errors say why\n\nThe cart says why a coupon was refused.\n\n## Change\nThe cart API returns the reason.";
    talk.report(RunEventKind::Asked { ask: Ask { id: "plan-1".into(), kind: AskKind::Plan { plan: plan.into() } } });
    assert_eq!(talk.press(InstructionKind::Proceed, plan).await.0, 200);
    earlier(&talk);
    working(&talk);
    assert!(talk.store.task_done(talk.card, true).unwrap());
    talk.report(RunEventKind::TurnEnded { final_message: "The cart says why now.".into() });
    let end = talk.detail().await["card"]["task_end"].clone();
    assert_eq!((end["how"].as_str(), end["title"].as_str()), (Some("done"), Some("Coupon errors say why")), "{end}");
    let alert = talk.store.alert(talk.card).unwrap().unwrap();
    assert_eq!((alert.title.as_str(), alert.asking.as_deref()), ("Coupon errors say why", Some("done")), "the phone names the work the same way");
    assert_eq!(talk.detail().await["card"]["title"], "Hi there. I think there is an uh issue with the uh checkout", "the conversation keeps its own title");

    // A plan without words before its details, or none at all, leaves the conversation's title.
    assert_eq!(sessions::plan_title("\n\n", "Coupon reasons"), "Coupon reasons");
    assert_eq!(sessions::plan_title("## plan – `Sort` **reviews**", "x"), "Sort reviews");
    assert_eq!(sessions::plan_title(&"Long ".repeat(30), "x").chars().count(), MAX_TITLE_CHARS);
}

// ----- rooms -----

mod rooms {
    use super::*;
    use unimatrix_protocol::rooms::{Ending, MemberId, Post, PostKind, PostSigner, Room, RoomApp, RoomMember, SignedPost, SignedRoom};
    use unimatrix_protocol::{public_key_hex, DeviceKeys, SealingKey};

    struct Place {
        store: CardStore,
        room: Room,
        machine: Uuid,
        storefront: MemberId,
        devops: MemberId,
        billing: MemberId,
    }

    fn place() -> Place {
        let (store, project) = store_with_project();
        let machine: Uuid = store.db.lock().unwrap().query_row("SELECT id FROM machines", [], |row| row.get::<_, String>(0)).unwrap().parse().unwrap();
        let (server, laptop) = (Uuid::new_v4(), Uuid::new_v4());
        let keys = || DeviceKeys { signing: public_key_hex(&generate_key()), sealing: SealingKey::generate().public_hex() };
        let member = |machine_id: Uuid, project_id: Uuid, name: &str| RoomMember {
            machine_id,
            project_id,
            machine_name: "M".into(),
            project_name: name.into(),
            handle: name.into(),
            keys: keys(),
        };
        let app = Uuid::new_v4();
        let room = Room {
            id: Uuid::new_v4(),
            version: 1,
            name: "Launch".into(),
            owner: "Robin".into(),
            signed_by: app,
            apps: vec![RoomApp { app_id: app, signing: public_key_hex(&generate_key()) }],
            members: vec![member(machine, project, "Storefront"), member(server, Uuid::new_v4(), "DevOps"), member(laptop, Uuid::new_v4(), "Billing")],
            closed: false,
        };
        let ids: Vec<MemberId> = room.members.iter().map(RoomMember::id).collect();
        Place { store, machine, storefront: ids[0], devops: ids[1], billing: ids[2], room }
    }

    impl Place {
        fn post(&self, kind: PostKind, author: MemberId, to: &[MemberId], chain: &[MemberId], answers: &[Uuid], text: &str) -> SignedPost {
            let signer = if author.is_user() { PostSigner::App(self.room.signed_by) } else { PostSigner::Machine(author.machine) };
            let mut post = Post::new(self.room.id, kind, author, signer, text);
            post.to = to.to_vec();
            post.chain = chain.to_vec();
            post.answers = answers.to_vec();
            if kind == PostKind::Ended {
                post.ending = Some(Ending::Refused);
            }
            SignedPost { post, signature: String::new() }
        }

        fn open_to(&self, member: MemberId) -> Vec<RoomAsk> {
            self.store.room_asks(self.room.id, true).unwrap().into_iter().filter(|ask| ask.asked == member).collect()
        }

        fn open_from(&self, member: MemberId) -> Vec<RoomAsk> {
            self.store.room_asks(self.room.id, true).unwrap().into_iter().filter(|ask| ask.asker == member).collect()
        }
    }

    /// The user's post to two agents asks each of them; each one's answer closes only its own ask,
    /// and a copy of a post arriving again changes nothing.
    #[test]
    fn a_post_asks_everyone_on_its_to_list_and_each_answer_closes_its_own() {
        let place = place();
        assert!(place.store.keep_room(&SignedRoom { room: place.room.clone(), signature: String::new() }, true).unwrap());
        let message = place.post(PostKind::Message, MemberId::USER, &[place.storefront, place.devops], &[MemberId::USER], &[], "Is it ready?");
        assert!(place.store.add_post(&message, None).unwrap());
        assert!(!place.store.add_post(&message, Some(Uuid::new_v4())).unwrap(), "a copy is dropped");
        assert_eq!(place.store.room_asks(place.room.id, true).unwrap().len(), 2);

        let answer = place.post(PostKind::Answer, place.devops, &[MemberId::USER], &[], &[message.post.id], "Yes.");
        place.store.add_post(&answer, Some(place.devops.machine)).unwrap();
        assert!(place.open_to(place.devops).is_empty());
        assert_eq!(place.open_to(place.storefront).len(), 1, "the other ask is still open");
        // An answer from someone who was not asked closes nothing.
        let stray = place.post(PostKind::Answer, place.billing, &[MemberId::USER], &[], &[message.post.id], "Me too.");
        place.store.add_post(&stray, None).unwrap();
        assert_eq!(place.open_to(place.storefront).len(), 1);
        let ended = place.post(PostKind::Ended, place.storefront, &[MemberId::USER], &[], &[message.post.id], "");
        place.store.add_post(&ended, None).unwrap();
        let all = place.store.room_asks(place.room.id, false).unwrap();
        let state = |member: MemberId| all.iter().find(|ask| ask.asked == member).unwrap().state;
        assert_eq!((state(place.devops), state(place.storefront)), (AskState::Answered, AskState::Refused));
        assert!(place.store.last_heard_from(place.devops.machine).unwrap().is_some());
        assert_eq!(place.store.room_posts(place.room.id, 0, 10).unwrap().len(), 4);
    }

    /// What a Director asked counts from the moment it asks until it is told how that ended, whether it started the agent
    /// or the agent was open already: an answer on its way to it still counts, also once its agent went to History. Only
    /// a question still open when its agent goes to History counts no more.
    #[test]
    fn a_directors_question_counts_until_it_is_told_how_it_ended() {
        let place = place();
        let (store, project, me) = (&place.store, place.storefront.project, place.storefront);
        assert!(store.keep_room(&SignedRoom { room: place.room.clone(), signature: String::new() }, true).unwrap());
        let director = store.open_director(project).unwrap();
        let asks = |asker: Uuid, spawned_by: Option<Uuid>, question: &str| {
            let agent = store.create_agent_card(project, question, None, spawned_by).unwrap();
            let ask = place.post(PostKind::Ask, me, &[me], &[MemberId::USER, me], &[], question);
            store.note_ask_card(ask.post.id, asker, Some(agent)).unwrap();
            assert!(store.add_post(&ask, None).unwrap());
            (agent, ask.post.id)
        };
        let pending = || store.director_asks_pending(director).unwrap();
        assert_eq!(pending(), 0);
        let (started, first) = asks(director, Some(director), "Which file?");
        let (_, second) = asks(director, None, "Which test?");
        asks(started, None, "Whose question is this?");
        assert_eq!(pending(), 2, "its own two, not the one its agent asked");

        // The answer is written, and the Director has not been told it.
        let answer = place.post(PostKind::Answer, me, &[me], &[], &[first], "cart.rs.");
        store.add_post(&answer, None).unwrap();
        assert_eq!((store.research_open(director).unwrap(), pending()), (0, 2), "no agent looks anything up, and the answer is on its way");
        assert!(store.put_away(started));
        assert_eq!(pending(), 2, "also once its agent is in History");
        store.asks_reported(&[(first, me)]).unwrap();
        assert_eq!(pending(), 1, "told");
        // One that ended without an answer is told to it the same way.
        store.end_ask(second, me, AskState::Failed).unwrap();
        assert_eq!(pending(), 1);
        store.asks_reported(&[(second, me)]).unwrap();
        assert_eq!(pending(), 0);

        // Nobody is left to answer one whose agent went to History with it open.
        let (gone, _) = asks(director, Some(director), "Which folder?");
        assert_eq!(pending(), 1);
        assert!(store.put_away(gone));
        assert_eq!(pending(), 0);
    }

    /// An ask given to a conversation that let it go unanswered, such as a Director whose session ended in the middle of
    /// its turn, is given again to whoever holds the seat; one that has ended stays as it is.
    #[test]
    fn an_open_ask_let_go_unanswered_is_given_again_and_an_ended_one_is_not() {
        let place = place();
        assert!(place.store.keep_room(&SignedRoom { room: place.room.clone(), signature: String::new() }, true).unwrap());
        let message = place.post(PostKind::Message, MemberId::USER, &[place.storefront, place.devops], &[MemberId::USER], &[], "Is it ready?");
        place.store.add_post(&message, None).unwrap();
        let both = [(message.post.id, place.storefront), (message.post.id, place.devops)];
        place.store.asks_delivered(&both).unwrap();
        let answer = place.post(PostKind::Answer, place.devops, &[MemberId::USER], &[], &[message.post.id], "Yes.");
        place.store.add_post(&answer, None).unwrap();
        place.store.asks_undelivered(&both).unwrap();
        let all = place.store.room_asks(place.room.id, false).unwrap();
        let ask = |member: MemberId| all.iter().find(|ask| ask.asked == member).unwrap().clone();
        assert_eq!((ask(place.storefront).state, ask(place.storefront).delivered), (AskState::Open, false), "the open one is new again");
        assert_eq!((ask(place.devops).state, ask(place.devops).delivered), (AskState::Answered, true), "the answered one stays as it was");
    }

    /// In a database from before `given_after`, a question outside rooms that was given and is still open has no answer
    /// coming: it is ended as the database is first opened, and nobody is told. One not given yet still waits, and one in a
    /// room stays open. So does one given from then on, however often the database is opened.
    #[test]
    fn a_database_from_before_lets_go_of_questions_whose_answers_were_dropped() {
        let path = std::env::temp_dir().join(format!("unimatrix-{}.db", Uuid::new_v4()));
        let path_text = path.to_str().unwrap().to_string();
        let open = || CardStore::open(&path_text).unwrap();
        let place = place();
        let (me, asker, asked) = (place.storefront, Uuid::new_v4(), Uuid::new_v4());
        let asks = |question: &str| place.post(PostKind::Ask, me, &[me], &[MemberId::USER, me], &[], question);
        let (dropped, waiting, seat) = (asks("When are refunds booked?"), asks("How many are left?"), asks("Is the cart ready?"));
        {
            let before = open();
            for ask in [&dropped, &waiting] {
                before.note_ask_card(ask.post.id, asker, Some(asked)).unwrap();
            }
            for ask in [&dropped, &waiting, &seat] {
                assert!(before.add_post(ask, None).unwrap());
            }
            before.asks_delivered(&[(dropped.post.id, me), (seat.post.id, me)]).unwrap();
            before.db.lock().unwrap().execute_batch("ALTER TABLE room_asks DROP COLUMN given_after").unwrap();
        }
        let stands = |store: &CardStore, post: &SignedPost| {
            let ask = store.room_asks(place.room.id, false).unwrap().into_iter().find(|ask| ask.post_id == post.post.id).unwrap();
            (ask.state, ask.delivered)
        };
        {
            let store = open();
            assert_eq!(stands(&store, &dropped), (AskState::Failed, true));
            assert_eq!(stands(&store, &seat), (AskState::Open, true), "a room's own is answered there");
            let posts = |asks: Vec<RoomAsk>| asks.iter().map(|ask| (ask.post_id, ask.delivered)).collect::<Vec<_>>();
            assert_eq!(posts(store.asks_of_card(asker).unwrap()), [(waiting.post.id, false)], "the asker is told of nothing that ended");
            assert_eq!(posts(store.asks_for_card(asked).unwrap()), [(waiting.post.id, false)], "the other still waits to be given");
            store.asks_delivered(&[(waiting.post.id, me)]).unwrap();
        }
        assert_eq!(stands(&open(), &waiting), (AskState::Open, true), "it is answered as any other");
        let _ = std::fs::remove_file(&path);
    }

    /// An agent may not ask anyone waiting on its answer, in any chain it answers, and may ask one
    /// colleague again while its first ask is open; the chain it carries runs from the user to it.
    #[test]
    fn an_ask_never_circles_back_and_one_pair_may_have_several_open() {
        let place = place();
        let (user, storefront, devops, billing) = (MemberId::USER, place.storefront, place.devops, place.billing);
        let message = place.post(PostKind::Message, user, &[storefront], &[user], &[], "Ship it.");
        place.store.add_post(&message, None).unwrap();
        let chain = may_ask(storefront, devops, &place.open_to(storefront)).unwrap();
        assert_eq!(chain, vec![user, storefront]);
        let ask = place.post(PostKind::Ask, storefront, &[devops], &chain, &[], "Is the server up?");
        place.store.add_post(&ask, None).unwrap();
        assert_eq!(may_ask(storefront, devops, &place.open_to(storefront)), Ok(chain), "a second ask goes through while the first is open");
        // DevOps answers Storefront's ask; it may not ask Storefront, or the user, back.
        assert_eq!(may_ask(devops, storefront, &place.open_to(devops)), Err(Refusal::Waiting(storefront)));
        assert_eq!(may_ask(devops, user, &place.open_to(devops)), Err(Refusal::User));
        assert_eq!(may_ask(devops, devops, &[]), Err(Refusal::Yourself));
        // It may ask Billing, whose chain then holds everyone waiting.
        let onward = may_ask(devops, billing, &place.open_to(devops)).unwrap();
        assert_eq!(onward, vec![user, storefront, devops]);
        let ask2 = place.post(PostKind::Ask, devops, &[billing], &onward, &[], "Are invoices on?");
        place.store.add_post(&ask2, None).unwrap();
        for back in [storefront, devops] {
            assert!(may_ask(billing, back, &place.open_to(billing)).is_err());
        }
        // On arrival, the asked member's machine refuses an ask whose chain holds it.
        let circling = place.post(PostKind::Ask, billing, &[storefront], &[user, storefront, devops, billing], &[], "Back to you.");
        assert!(refuses(&circling.post, storefront, &place.open_from(storefront)));
        assert!(!refuses(&ask2.post, billing, &place.open_from(billing)));
    }

    /// Two agents who ask each other in the same moment each pass their own check. Each machine
    /// refuses the other's ask only when its id is the higher, so exactly one of them is refused.
    #[test]
    fn two_agents_asking_each_other_at_once_lose_exactly_one_ask() {
        let place = place();
        let (user, storefront, devops) = (MemberId::USER, place.storefront, place.devops);
        let a = place.post(PostKind::Ask, storefront, &[devops], &[user, storefront], &[], "A?");
        let b = place.post(PostKind::Ask, devops, &[storefront], &[user, devops], &[], "B?");
        let mine = |post: &SignedPost, asked: MemberId| RoomAsk {
            rowid: 0,
            post_id: post.post.id,
            room_id: place.room.id,
            asker: post.post.author,
            asked,
            chain: post.post.chain.clone(),
            state: AskState::Open,
            delivered: false,
            reported: false,
            created_at: 0,
            given_after: None,
            ended_at: None,
            ended_by: None,
            asker_card: None,
            asked_card: None,
        };
        let refused_at_devops = refuses(&a.post, devops, &[mine(&b, storefront)]);
        let refused_at_storefront = refuses(&b.post, storefront, &[mine(&a, devops)]);
        assert!(refused_at_devops != refused_at_storefront, "exactly one is refused");
        assert_eq!(refused_at_devops, a.post.id > b.post.id);
    }

    #[test]
    fn a_final_text_is_a_note_while_ones_own_asks_are_open_and_else_the_answer_to_every_asker() {
        let place = place();
        let (user, storefront, devops) = (MemberId::USER, place.storefront, place.devops);
        let message = place.post(PostKind::Message, user, &[storefront], &[user], &[], "Ship it.");
        let from_devops = place.post(PostKind::Ask, devops, &[storefront], &[user, devops], &[], "Ready?");
        place.store.add_post(&message, None).unwrap();
        place.store.add_post(&from_devops, None).unwrap();
        assert_eq!(turn_end(&[], &[]), TurnEnd::Note, "nobody asked");
        let incoming = place.open_to(storefront);
        assert_eq!(turn_end(&[], &incoming), TurnEnd::Answer { to: vec![user, devops], answers: vec![message.post.id, from_devops.post.id] });
        let ask = place.post(PostKind::Ask, storefront, &[place.billing], &[user, devops, storefront], &[], "Invoices?");
        place.store.add_post(&ask, None).unwrap();
        assert_eq!(turn_end(&place.open_from(storefront), &incoming), TurnEnd::Note, "its own ask is still open");
    }

    /// A record is kept only when it is newer, the outbox keeps an item per machine until that one
    /// confirms, and a room's conversation is found again by its project.
    #[tokio::test]
    async fn records_go_forward_the_outbox_empties_on_confirmation_and_rooms_are_listed() {
        let place = place();
        let signed = SignedRoom { room: place.room.clone(), signature: String::new() };
        assert!(place.store.keep_room(&signed, true).unwrap());
        assert!(!place.store.keep_room(&signed, true).unwrap(), "the same version again");
        let mut older = signed.clone();
        older.room.version = 0;
        older.room.name = "Old".into();
        assert!(!place.store.keep_room(&older, true).unwrap());
        let mut newer = signed.clone();
        newer.room.version = 2;
        newer.room.name = "Release".into();
        assert!(place.store.keep_room(&newer, true).unwrap());
        assert_eq!(place.store.room(place.room.id).unwrap().unwrap().0.room.name, "Release");

        place.store.queue_outbox(place.room.id, "p1", &[place.devops.machine, place.billing.machine]).unwrap();
        place.store.queue_outbox(place.room.id, "p1", &[place.devops.machine]).unwrap();
        assert_eq!(place.store.outbox().unwrap().len(), 2);
        place.store.outbox_tried("p1", place.devops.machine, Some("hub"), true, None).unwrap();
        assert!(place.store.outbox().unwrap().iter().any(|item| item.hub_at.is_some()));
        assert!(place.store.outbox_done("p1", place.devops.machine).unwrap());
        assert!(!place.store.outbox_done("p1", place.devops.machine).unwrap());
        assert_eq!(place.store.outbox().unwrap().len(), 1);

        let card = place.store.create_room_card(place.room.id, place.storefront.project, "Release").unwrap();
        assert_eq!(place.store.room_card(place.room.id, place.storefront.project).unwrap(), Some(card));
        assert_eq!(place.store.room_of_card(card).unwrap(), Some(place.room.id));
        place.store.add_posts_to_card(card, &[("Robin".into(), "Ship it.".into())]).unwrap();
        let (_, detail) = place.store.call("GET", &format!("/v1/cards/{card}"), None).await;
        assert_eq!(detail["card"]["room_id"], json!(place.room.id));
        assert_eq!((detail["messages"][0]["role"].as_str(), detail["messages"][0]["author"].as_str()), (Some("post"), Some("Robin")));

        let message = place.post(PostKind::Message, MemberId::USER, &[place.storefront], &[MemberId::USER], &[], "Ship it.");
        place.store.add_post(&message, None).unwrap();
        place.store.set_reach(place.room.id, place.billing.machine, Some("Billing's machine is off")).unwrap();
        let (status, rooms) = place.store.call("GET", "/v1/rooms", None).await;
        assert_eq!((status, rooms[0]["name"].as_str()), (200, Some("Release")));
        let (status, room) = place.store.call("GET", &format!("/v1/rooms/{}", place.room.id), None).await;
        assert_eq!(status, 200, "{room}");
        assert_eq!(room["posts"][0]["to"][0], json!(place.storefront.key()));
        assert_eq!(room["asks"][0]["state"], "open");
        assert_eq!(room["members"][0]["card_id"], json!(card));
        assert_eq!(room["reach"][0]["problem"], "Billing's machine is off");
        assert_eq!(room["machine_id"], json!(place.machine));
        let (status, _) = place.store.call("GET", &format!("/v1/rooms/{}", Uuid::new_v4()), None).await;
        assert_eq!(status, 404);
    }

    /// A room is deleted by closing it. It stays listed as closed, for the Apps to weigh against an older copy another
    /// machine holds; its conversations here are found to go to History; and a day on, what it held is forgotten while its
    /// record stays, unless a conversation outside rooms has not heard yet how its ask there ended.
    #[tokio::test]
    async fn a_deleted_room_stays_listed_as_closed_and_what_it_held_is_forgotten_a_day_on() {
        let place = place();
        let mut signed = SignedRoom { room: place.room.clone(), signature: String::new() };
        place.store.keep_room(&signed, true).unwrap();
        let card = place.store.create_room_card(place.room.id, place.storefront.project, "Launch").unwrap();
        let message = place.post(PostKind::Message, MemberId::USER, &[place.storefront], &[MemberId::USER], &[], "Ship it.");
        place.store.add_post(&message, None).unwrap();
        let outside = place.post(PostKind::Ask, place.storefront, &[place.devops], &[MemberId::USER, place.storefront], &[], "Is the server up?");
        place.store.add_post(&outside, None).unwrap();
        place.store.note_ask_card(outside.post.id, Uuid::new_v4(), None).unwrap();
        place.store.set_seen(place.room.id, place.storefront, 1).unwrap();
        place.store.set_reach(place.room.id, place.billing.machine, Some("Billing's machine is off")).unwrap();
        place.store.queue_outbox(place.room.id, &message.post.id.to_string(), &[place.devops.machine]).unwrap();
        assert!(place.store.closed_room_cards().unwrap().is_empty(), "an open room's conversation stays where it is");

        signed.room.version = 2;
        signed.room.closed = true;
        assert!(place.store.keep_room(&signed, true).unwrap());
        place.store.queue_outbox(place.room.id, &record_item(place.room.id, 2), &[place.devops.machine]).unwrap();
        let (_, rooms) = place.store.call("GET", "/v1/rooms", None).await;
        assert_eq!((rooms[0]["closed"].as_bool(), rooms[0]["version"].as_i64()), (Some(true), Some(2)), "{rooms}");
        assert_eq!(place.store.closed_room_cards().unwrap(), vec![card]);
        place.store.retire_room_card(card).unwrap();
        assert!(place.store.closed_room_cards().unwrap().is_empty());
        let (_, detail) = place.store.call("GET", &format!("/v1/cards/{card}"), None).await;
        assert_eq!((detail["card"]["stage"].as_str(), detail["card"]["outcome"].as_str()), (Some("history"), Some("done")));

        assert!(place.store.forget_closed_rooms(24 * 60 * 60).unwrap().is_empty(), "not a day old yet");
        assert!(place.store.forget_closed_rooms(-1).unwrap().is_empty(), "the conversation outside rooms has not heard back");
        place.store.end_ask(outside.post.id, place.devops, AskState::Failed).unwrap();
        place.store.asks_reported(&[(outside.post.id, place.devops)]).unwrap();
        assert_eq!(place.store.forget_closed_rooms(-1).unwrap(), vec![place.room.id]);
        assert!(place.store.room_posts(place.room.id, 0, 10).unwrap().is_empty());
        assert!(place.store.room_asks(place.room.id, false).unwrap().is_empty());
        assert_eq!(place.store.seen(place.room.id, place.storefront).unwrap(), 0);
        let items: Vec<String> = place.store.outbox().unwrap().into_iter().map(|item| item.item).collect();
        assert_eq!(items, vec![record_item(place.room.id, 2)], "the record that deletes it is still handed on");
        assert!(place.store.outbox_holds(place.room.id).unwrap());
        let (held, _) = place.store.room(place.room.id).unwrap().unwrap();
        assert!(held.room.closed && held.room.version == 2, "its record stays");
        assert!(place.store.forget_closed_rooms(-1).unwrap().is_empty(), "nothing more to forget");
        let (_, room) = place.store.call("GET", &format!("/v1/rooms/{}", place.room.id), None).await;
        assert_eq!(room["reach"], json!([]));
    }
}

// ----- cards on a schedule -------------------------------------------------------------------------

/// What the user signs when they press Schedule on a card: its brief as they read it, and its times.
fn schedule_press(store: &CardStore, project: Uuid, task: Uuid, when: &str, run_now: bool) -> SignedInstruction {
    let brief = store.task(task).unwrap().unwrap().brief;
    let mut schedule = crate::schedule::parse(when).unwrap();
    schedule.zone = "Europe/Amsterdam".into();
    let approval = unimatrix_protocol::ScheduleApproval { task, schedule, brief_sha256: unimatrix_protocol::sha256_hex(brief.as_bytes()), run_now };
    let machine: String = store.db.lock().unwrap().query_row("SELECT machine_id FROM projects WHERE id = ?1", [project.to_string()], |row| row.get(0)).unwrap();
    let target = Target { machine_id: machine.parse().unwrap(), machine_name: "DESK".into(), project_id: project, project_name: "Sample".into(), card_id: Uuid::nil(), session_id: None, model: Some("opus".into()), effort: None, from: None };
    SignedInstruction::sign(&generate_key(), InstructionKind::Schedule, Uuid::new_v4(), target, None, None, serde_json::to_string(&approval).unwrap())
}

fn approval_of(signed: &SignedInstruction) -> unimatrix_protocol::ScheduleApproval {
    serde_json::from_str(&signed.text).unwrap()
}

#[tokio::test]
async fn a_schedule_runs_only_as_the_user_signed_it() {
    let (store, project) = store_with_project();
    let task = store.add_task(project, "Check the build", "todo", None, Some("Look at CI and say how it went."), None).unwrap();
    let id: Uuid = task.id.parse().unwrap();
    // Nothing runs that the user did not sign: an agent's proposal waits for the press.
    let proposed = store.change_task(id, TaskChange { schedule: Some(crate::schedule::parse("weekdays 07:30").unwrap()), lane: Some("scheduled".into()), ..Default::default() }).unwrap();
    assert_eq!((proposed.lane.as_str(), proposed.approved, proposed.next_at), ("scheduled", false, None));
    assert!(store.due(i64::MAX).unwrap().is_empty());
    // A press on a brief that changed since is refused, by the store and by the route.
    let press = schedule_press(&store, project, id, "weekdays 07:30", false);
    store.change_task(id, TaskChange { brief: Some("Look at CI.".into()), ..Default::default() }).unwrap();
    assert!(store.check_approval(project, &approval_of(&press)).unwrap_err().contains("changed since you read it"));
    let (status, refused) = store.call("POST", &format!("/v1/projects/{project}/schedule"), Some(serde_json::to_value(&press).unwrap())).await;
    assert!(status == 409 && refused["error"].as_str().unwrap().contains("changed since"), "{refused}");
    // Signed as it is, it is on its schedule, and the route queues it for the Bridge Service to check.
    let press = schedule_press(&store, project, id, "weekdays 07:30", false);
    let (status, _) = store.call("POST", &format!("/v1/projects/{project}/schedule"), Some(serde_json::to_value(&press).unwrap())).await;
    assert_eq!(status, 200);
    assert_eq!(store.waiting(&HashMap::new(), None).unwrap(), vec![press.clone()], "it waits for no folder");
    let approved = store.approve_schedule(&press, &approval_of(&press)).unwrap();
    assert!(approved.approved && approved.next_at.is_some() && approved.lane == "scheduled", "{approved:?}");
    assert_eq!(store.next_due().unwrap(), approved.next_at);
    assert_eq!(store.scheduled().unwrap().len(), 1);
    // The Apps' Scheduled page reads it in this shape.
    let (_, listed) = store.call("GET", "/v1/scheduled", None).await;
    let row = &listed[0];
    assert_eq!(row["schedule"], json!({ "repeat": "days", "days": ["mon", "tue", "wed", "thu", "fri"], "at": "07:30", "zone": "Europe/Amsterdam" }));
    assert_eq!((row["lane"].as_str(), row["approved"].as_bool(), row["paused"].as_bool()), (Some("scheduled"), Some(true), Some(false)), "{row}");
    assert!(row["next_at"].is_i64() && row["last_at"].is_null() && row["schedule_of"].is_null() && row.get("approved_instruction").is_none(), "{row}");
    // Any change to the brief or the times stops it until the user signs again.
    store.change_task(id, TaskChange { schedule: Some(crate::schedule::parse("weekdays 06:30").unwrap()), ..Default::default() }).unwrap();
    let changed = store.task(id).unwrap().unwrap();
    assert!(!changed.approved && changed.next_at.is_none(), "{changed:?}");
    let press = schedule_press(&store, project, id, "weekdays 06:30", false);
    store.approve_schedule(&press, &approval_of(&press)).unwrap();
    store.set_briefing(id, false, Some("A rewritten brief.")).unwrap();
    assert!(!store.task(id).unwrap().unwrap().approved, "a brief the writer changed waits for the press too");
    // Paused, it keeps its times; only the press starts it again.
    let press = schedule_press(&store, project, id, "weekdays 06:30", false);
    store.approve_schedule(&press, &approval_of(&press)).unwrap();
    let paused = store.change_task(id, TaskChange { paused: Some(true), ..Default::default() }).unwrap();
    assert!(paused.paused && !paused.approved && paused.schedule.is_some());
    assert!(store.change_task(id, TaskChange { paused: Some(false), ..Default::default() }).unwrap_err().contains("press Schedule"));
    let press = schedule_press(&store, project, id, "weekdays 06:30", false);
    assert!(!store.approve_schedule(&press, &approval_of(&press)).unwrap().paused);
    // Moved back to the board, it keeps its times as a proposal and no longer runs.
    let back = store.change_task(id, TaskChange { lane: Some("todo".into()), ..Default::default() }).unwrap();
    assert!(back.lane == "todo" && !back.approved && back.schedule.is_some());
    // A time that has passed cannot be signed.
    let press = schedule_press(&store, project, id, "2020-01-01 07:30", false);
    assert!(store.check_approval(project, &approval_of(&press)).unwrap_err().contains("passed"));
}

#[tokio::test]
async fn a_run_checks_again_what_the_user_signed() {
    let (store, project) = store_with_project();
    let task = store.add_task(project, "Check the build", "todo", None, Some("Look at CI."), None).unwrap();
    let id: Uuid = task.id.parse().unwrap();
    let press = schedule_press(&store, project, id, "every 2 hours", true);
    store.approve_schedule(&press, &approval_of(&press)).unwrap();
    // A press the machine could not take leaves the card as it was, saying why.
    store.refuse_press(id, "Schedule was not taken: that time has passed; pick another.").unwrap();
    let noted = store.task(id).unwrap().unwrap();
    assert!(noted.approved && noted.problem.as_deref().unwrap().contains("not taken"), "{noted:?}");
    // A brief that changed however it changed, here behind the store's back, does not run, and waits for the press.
    store.db.lock().unwrap().execute("UPDATE tasks SET brief = 'Delete the repository.' WHERE id = ?1", [id.to_string()]).unwrap();
    assert_eq!(store.due(now()).unwrap().len(), 1, "still listed as due");
    assert!(store.start_scheduled(id, Uuid::new_v4(), now(), &unimatrix_protocol::Who::named(Some("Robin"))).unwrap_err().contains("changed since"));
    let stopped = store.task(id).unwrap().unwrap();
    assert!(!stopped.approved && stopped.next_at.is_none() && stopped.problem.as_deref().unwrap().contains("Press Schedule again"), "{stopped:?}");
    assert!(store.due(i64::MAX).unwrap().is_empty());
    assert!(store.tasks_of_card(Uuid::new_v4()).unwrap().is_empty());
}

#[tokio::test]
async fn a_one_off_moves_to_its_run_and_finishes_in_done() {
    let (store, project) = store_with_project();
    let task = store.add_task(project, "Remind me", "todo", None, Some("Remind me to call the dentist."), None).unwrap();
    let id: Uuid = task.id.parse().unwrap();
    let press = schedule_press(&store, project, id, "2099-01-01 09:00", true);
    let approved = store.approve_schedule(&press, &approval_of(&press)).unwrap();
    let at = approved.next_at.unwrap();
    assert!(at <= now(), "Run now runs at once");
    assert_eq!(store.due(now()).unwrap().len(), 1);
    let card = Uuid::new_v4();
    let ScheduledStart::Run { text, model, note } = store.start_scheduled(id, card, now(), &unimatrix_protocol::Who::named(Some("Robin"))).unwrap() else { panic!("it runs") };
    assert_eq!((text.as_str(), model.as_deref()), ("Remind me to call the dentist.", Some("opus")));
    assert!(note.contains("2099-01-01 09:00 (Europe/Amsterdam)"), "{note}");
    assert!(note.starts_with("(Robin scheduled this card") && note.contains("the phone of Robin") && !note.to_lowercase().contains("the user"), "{note}");
    let run = store.task(id).unwrap().unwrap();
    assert_eq!((run.lane.as_str(), run.card_id.as_deref(), run.approved), ("in_progress", Some(card.to_string().as_str()), false));
    let (_, detail) = store.call("GET", &format!("/v1/cards/{card}"), None).await;
    assert_eq!((detail["card"]["stage"].as_str(), roles(&detail)), (Some("queued"), vec!["reply"]), "{detail}");
    assert!(store.start_scheduled(id, Uuid::new_v4(), now(), &unimatrix_protocol::Who::named(Some("Robin"))).is_err(), "it runs once");
    assert!(store.task_done(card, false).unwrap(), "a run that only reminds still finishes in Done");
    assert_eq!(store.task(id).unwrap().unwrap().lane, "done");
}

#[tokio::test]
async fn a_repeat_runs_as_a_copy_and_skips_while_its_last_run_is_open() {
    let (store, project) = store_with_project();
    let task = store.add_task(project, "Check the build", "todo", None, Some("Look at CI."), None).unwrap();
    let id: Uuid = task.id.parse().unwrap();
    let press = schedule_press(&store, project, id, "every 2 hours", true);
    store.approve_schedule(&press, &approval_of(&press)).unwrap();
    let first = Uuid::new_v4();
    assert!(matches!(store.start_scheduled(id, first, now(), &unimatrix_protocol::Who::named(Some("Robin"))).unwrap(), ScheduledStart::Run { .. }));
    let original = store.task(id).unwrap().unwrap();
    assert_eq!(original.lane, "scheduled", "the card stays on its schedule");
    assert!(original.approved && original.last_at.is_some());
    assert!(original.next_at.unwrap() >= now() + 2 * 3600 - 5, "missed runs are not caught up");
    let copy = store.tasks_of_card(first).unwrap().pop().unwrap();
    assert_eq!((copy.lane.as_str(), copy.schedule_of.as_deref(), copy.brief.as_str()), ("in_progress", Some(task.id.as_str()), "Look at CI."));
    // Due again while that run is open, it is skipped, and the card says so.
    let later = original.next_at.unwrap();
    assert_eq!(store.start_scheduled(id, Uuid::new_v4(), later, &unimatrix_protocol::Who::named(Some("Robin"))).unwrap(), ScheduledStart::Skipped);
    let skipped = store.task(id).unwrap().unwrap();
    assert!(skipped.problem.as_deref().unwrap_or_default().starts_with("Skipped the run due"), "{skipped:?}");
    assert!(skipped.next_at.unwrap() > later);
    assert!(store.task_done(first, false).unwrap());
    assert_eq!(store.task(copy.id.parse().unwrap()).unwrap().unwrap().lane, "done");
    // A brief changed behind the store's back does not run: what runs is what the user signed.
    store.db.lock().unwrap().execute("UPDATE tasks SET brief = 'Delete everything.', next_at = 0 WHERE id = ?1", [id.to_string()]).unwrap();
    assert!(store.start_scheduled(id, Uuid::new_v4(), now(), &unimatrix_protocol::Who::named(Some("Robin"))).unwrap_err().contains("changed since"));
    assert!(!store.task(id).unwrap().unwrap().approved);
}

#[tokio::test]
async fn a_plan_proposes_its_times_on_its_last_line() {
    let talk = Talk::new().await;
    let plan = "## Check the build\n\nLook at CI each morning.\n\nSchedule: weekdays 07:30";
    talk.report(RunEventKind::Asked { ask: Ask { id: "p1".into(), kind: AskKind::Plan { plan: plan.into() } } });
    let card = &talk.detail().await["card"];
    assert_eq!(card["plan_schedule"], json!({ "repeat": "days", "days": ["mon", "tue", "wed", "thu", "fri"], "at": "07:30", "zone": "" }), "{card}");
}

#[tokio::test]
async fn create_agent_card_numbers_pins_harness_and_tracks_asked_card() {
    let (store, project) = store_with_project();
    let first = store.create_agent_card(project, "Check the URL\nMore detail", None, None).unwrap();
    let second = store.create_agent_card(project, "Review with Codex", Some(Harness::Codex), Some(first)).unwrap();
    let agents = store.open_agents().unwrap();
    assert_eq!(agents.len(), 2);
    assert_eq!((agents[0].id, agents[0].number, agents[0].title.as_str(), agents[0].harness, agents[0].spawned_by), (first, Some(1), "Check the URL", Some(Harness::Claude), None));
    assert_eq!((agents[1].id, agents[1].number, agents[1].title.as_str(), agents[1].harness, agents[1].spawned_by), (second, Some(2), "Review with Codex", Some(Harness::Codex), Some(first)));
    assert_eq!(agents[0].label(2), "Sample #1");
    assert_eq!(agents[1].numbered_label(), "Sample #2");

    // CardView exposes spawned_by for clients (App and Playful) and omits it when absent.
    let (status, listed) = store.call("GET", "/v1/cards", None).await;
    assert_eq!(status, 200);
    let cards = listed.as_array().unwrap();
    let c1 = cards.iter().find(|c| c["id"] == first.to_string()).unwrap();
    let c2 = cards.iter().find(|c| c["id"] == second.to_string()).unwrap();
    assert!(c1.get("spawned_by").is_none(), "{c1}");
    assert_eq!(c2["spawned_by"], first.to_string());

    // Closing a spawned card moves it to History, and reopen_agent_card brings it back with a number.
    assert_eq!(store.call("POST", &format!("/v1/cards/{second}/close"), None).await.0, 200);
    assert_eq!(store.agent_of_card(second).unwrap().unwrap().stage, Stage::History);
    assert!(store.reopen_agent_card(second).unwrap());
    let revived = store.agent_of_card(second).unwrap().unwrap();
    assert_eq!((revived.stage, revived.spawned_by, revived.harness), (Stage::Drafting, Some(first), Some(Harness::Codex)));
    assert!(revived.number.is_some());

    // Room asks targeting an open agent card record both asker_card and asked_card.
    let key = unimatrix_protocol::generate_key();
    let machine = store.db.lock().unwrap().query_row("SELECT id FROM machines LIMIT 1", [], |r| r.get::<_, String>(0)).unwrap().parse::<Uuid>().unwrap();
    let member = unimatrix_protocol::rooms::MemberId::new(machine, project);
    let room_id = Uuid::new_v4();
    let mut post = unimatrix_protocol::rooms::Post::new(room_id, unimatrix_protocol::rooms::PostKind::Ask, member, unimatrix_protocol::rooms::PostSigner::Machine(machine), "What URL?");
    post.to = vec![member];
    let signed = unimatrix_protocol::rooms::SignedPost::sign(&key, post);
    store.note_ask_card(signed.post.id, second, Some(first)).unwrap();
    store.add_post(&signed, None).unwrap();
    let incoming = store.asks_for_card(first).unwrap();
    assert_eq!(incoming.len(), 1);
    assert_eq!((incoming[0].asker_card, incoming[0].asked_card, incoming[0].to_outside()), (Some(second), Some(first), true));
    assert_eq!(store.asked_card_of_post(signed.post.id).unwrap(), Some(first));
}

#[tokio::test]
async fn deleting_a_card_archives_it_into_history_with_sessions_restore_and_purge() {
    let (talk, ids, text) = board_talk(&[("Ship coupon reasons", "Say why a coupon failed.")]).await;
    let done_id = ids[0];
    assert_eq!(talk.press(InstructionKind::Proceed, &text).await.0, 200);
    talk.report(RunEventKind::Session { session_id: "sess-123".into() });
    talk.report(RunEventKind::TurnEnded { final_message: "Implemented coupon error messages and tests.".into() });
    assert!(talk.store.task_done(talk.card, true).unwrap());

    // Also add an uncompleted idea and delete it.
    let idea = talk.store.add_task(talk.project, "Abandoned wishlist", "ideas", None, None, None).unwrap();
    let idea_id: Uuid = idea.id.parse().unwrap();

    // Deleting both archives them (not hard-deleted).
    assert_eq!(talk.store.call("DELETE", &format!("/v1/projects/{}/tasks/{done_id}", talk.project), None).await.0, 200);
    assert_eq!(talk.store.call("DELETE", &format!("/v1/projects/{}/tasks/{idea_id}", talk.project), None).await.0, 200);
    assert!(talk.store.tasks_of(talk.project).unwrap().is_empty(), "active board is clear");
    assert_eq!(talk.store.archived_count(talk.project).unwrap(), 2);

    // History lists both via /v1/tasks/history and filters by status and query.
    let (status, all_history) = talk.store.call("GET", "/v1/tasks/history", None).await;
    assert_eq!(status, 200);
    assert_eq!(all_history.as_array().unwrap().len(), 2, "{all_history}");

    let completed = talk.store.task_history(Some(talk.project), "completed", None, 20).unwrap();
    assert_eq!(completed.len(), 1);
    assert_eq!(completed[0].id, done_id.to_string());
    assert!(completed[0].done_at.is_some() && completed[0].archived_at.is_some());
    assert_eq!(completed[0].session_id.as_deref(), Some("sess-123"));
    assert_eq!(completed[0].sessions.len(), 1);
    assert_eq!(completed[0].sessions[0].card_id.as_deref(), Some(talk.card.to_string().as_str()));
    assert_eq!(completed[0].sessions[0].session_id.as_deref(), Some("sess-123"));

    let deleted = talk.store.task_history(Some(talk.project), "deleted", None, 20).unwrap();
    assert_eq!(deleted.len(), 1);
    assert_eq!(deleted[0].id, idea_id.to_string());
    assert!(deleted[0].done_at.is_none() && deleted[0].archived_at.is_some());

    let filtered = talk.store.task_history(Some(talk.project), "all", Some("coupon"), 20).unwrap();
    assert_eq!(filtered.len(), 1);
    assert_eq!(filtered[0].id, done_id.to_string());

    // Conversation detail still links to its archived board card, and task_conversations reads summary + messages.
    let detail = talk.detail().await;
    assert_eq!(detail["tasks"].as_array().unwrap().len(), 1);
    assert_eq!(detail["tasks"][0]["id"], done_id.to_string());

    let summary_only = talk.store.task_conversations(done_id, talk.project, false).unwrap();
    assert_eq!(summary_only.len(), 1);
    assert_eq!(summary_only[0].last_agent_message.as_deref(), Some("Implemented coupon error messages and tests."));
    assert!(summary_only[0].messages.is_empty());

    let with_messages = talk.store.task_conversations(done_id, talk.project, true).unwrap();
    assert_eq!(with_messages.len(), 1);
    assert!(with_messages[0].messages.len() >= 2, "{with_messages:?}");

    // Archived cards refuse normal edits until restored.
    assert!(talk.store.change_task(idea_id, TaskChange { title: Some("Edited".into()), ..Default::default() }).is_err());

    // Restoring puts the card back on the active board.
    let (status, restored) = talk.store.call("POST", &format!("/v1/projects/{}/tasks/{idea_id}/restore", talk.project), None).await;
    assert_eq!(status, 200, "{restored}");
    assert!(restored["archived_at"].is_null());
    assert_eq!(restored["lane"], "ideas");
    assert_eq!(talk.store.tasks_of(talk.project).unwrap().len(), 1);

    // Purging permanently removes the card and its session links.
    let (status, purged) = talk.store.call("DELETE", &format!("/v1/projects/{}/tasks/{done_id}", talk.project), Some(json!({ "purge": true }))).await;
    assert_eq!((status, purged["purged"].as_bool()), (200, Some(true)));
    assert!(talk.store.task(done_id).unwrap().is_none());
    assert!(talk.store.task_history(Some(talk.project), "all", None, 20).unwrap().is_empty());
}

#[tokio::test]
async fn linking_multiple_sessions_preserves_every_executor_and_blocks_other_projects() {
    let (store, project) = store_with_project();
    let other_project = Uuid::new_v4();
    let machine = store.db.lock().unwrap().query_row("SELECT id FROM machines LIMIT 1", [], |r| r.get::<_, String>(0)).unwrap().parse::<Uuid>().unwrap();
    store
        .describe(
            machine,
            "DESK",
            &[
                ProjectInfo { id: project, name: "Sample".into(), harness: Harness::Claude, access: Access::EditFolder, busy: false, director: false },
                ProjectInfo { id: other_project, name: "Other".into(), harness: Harness::Codex, access: Access::EditFolder, busy: false, director: false },
            ],
        )
        .unwrap();
    let task = store.add_task(project, "Migrate auth", "todo", None, Some("Migrate auth tokens."), None).unwrap();
    let task_id: Uuid = task.id.parse().unwrap();

    let (_, c1) = store.call("POST", "/v1/cards", Some(json!({ "project_id": project, "title": "First try" }))).await;
    let (_, c2) = store.call("POST", "/v1/cards", Some(json!({ "project_id": project, "title": "Second try" }))).await;
    let (_, foreign) = store.call("POST", "/v1/cards", Some(json!({ "project_id": other_project, "title": "Foreign" }))).await;
    let c1_id: Uuid = c1["id"].as_str().unwrap().parse().unwrap();
    let c2_id: Uuid = c2["id"].as_str().unwrap().parse().unwrap();
    let foreign_id: Uuid = foreign["id"].as_str().unwrap().parse().unwrap();

    store.record(&RunEvent { event_id: Uuid::new_v4(), card_id: c1_id, instruction_id: Uuid::nil(), kind: RunEventKind::Session { session_id: "s-one".into() } }).unwrap();
    store.record(&RunEvent { event_id: Uuid::new_v4(), card_id: c2_id, instruction_id: Uuid::nil(), kind: RunEventKind::Session { session_id: "s-two".into() } }).unwrap();

    let linked1 = store.link_session(task_id, Some(c1_id), None, None).unwrap();
    assert_eq!(linked1.card_id.as_deref(), Some(c1_id.to_string().as_str()));
    assert_eq!(linked1.sessions.len(), 1);
    assert_eq!(linked1.sessions[0].session_id.as_deref(), Some("s-one"));

    let linked2 = store.link_session(task_id, Some(c2_id), None, None).unwrap();
    assert_eq!(linked2.sessions.len(), 2);
    assert_eq!(linked2.sessions[1].session_id.as_deref(), Some("s-two"));

    // Cross-project conversation linking is refused.
    assert!(store.link_session(task_id, Some(foreign_id), None, None).is_err());
}

#[tokio::test]
async fn board_card_execution_profile_pins_harness_model_and_effort_and_rejects_mismatched_next() {
    let (store, project) = store_with_project();
    let t1 = store.add_task(project, "Refactor engine", "todo", None, Some("Clean up engine"), None).unwrap();
    let t2 = store.add_task(project, "Review UI", "todo", None, Some("Check layout"), None).unwrap();
    let t1_id: Uuid = t1.id.parse().unwrap();
    let t2_id: Uuid = t2.id.parse().unwrap();

    // Pin t1 to Codex + gpt-5.4 + high reasoning, and move both into Next.
    let updated = store
        .change_task(
            t1_id,
            crate::tasks::TaskChange {
                lane: Some("next".into()),
                run_harness: Some("codex".into()),
                run_model: Some("gpt-5.4".into()),
                run_effort: Some("high".into()),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!((updated.run_harness.as_deref(), updated.run_model.as_deref(), updated.run_effort.as_deref()), (Some("codex"), Some("gpt-5.4"), Some("high")));
    store.change_task(t2_id, crate::tasks::TaskChange { lane: Some("next".into()), ..Default::default() }).unwrap();

    // Conflicting execution profiles in Next are refused cleanly.
    let conflict = store.prepare_start(project).unwrap_err();
    assert!(conflict.contains("different agents"), "{conflict}");

    // Matching t2 to the same profile (or moving it back to To do) lets Start succeed and pins the new card.
    store.change_task(t2_id, crate::tasks::TaskChange { lane: Some("todo".into()), ..Default::default() }).unwrap();
    let (card_id, _) = store.prepare_start(project).unwrap();
    let card_uuid: Uuid = card_id.parse().unwrap();
    assert_eq!(store.agent_harness(card_uuid).unwrap(), Some(Harness::Codex));
    assert_eq!(store.agent_model(card_uuid).unwrap().as_deref(), Some("gpt-5.4"));
    assert_eq!(store.agent_effort(card_uuid).unwrap().as_deref(), Some("high"));

    let (status, detail) = store.call("GET", &format!("/v1/cards/{card_id}"), None).await;
    assert_eq!(status, 200);
    assert_eq!(detail["card"]["harness"], "codex");
    assert_eq!(detail["card"]["agent_model"], "gpt-5.4");
    assert_eq!(detail["card"]["agent_effort"], "high");

    // Clearing run_harness with "" resets back to project default (None) and clears stale model/effort.
    let reset = store.change_task(t2_id, crate::tasks::TaskChange { run_harness: Some("codex".into()), run_effort: Some("low".into()), ..Default::default() }).unwrap();
    assert_eq!((reset.run_harness.as_deref(), reset.run_effort.as_deref()), (Some("codex"), Some("low")));
    let cleared = store.change_task(t2_id, crate::tasks::TaskChange { run_harness: Some("".into()), ..Default::default() }).unwrap();
    assert_eq!((cleared.run_harness, cleared.run_model, cleared.run_effort), (None, None, None));

    // Changing run_model without run_effort clears any previously pinned effort.
    let with_model = store
        .change_task(t2_id, crate::tasks::TaskChange { run_model: Some("opus".into()), run_effort: Some("xhigh".into()), ..Default::default() })
        .unwrap();
    assert_eq!((with_model.run_model.as_deref(), with_model.run_effort.as_deref()), (Some("opus"), Some("xhigh")));
    let changed_model = store.change_task(t2_id, crate::tasks::TaskChange { run_model: Some("sonnet".into()), ..Default::default() }).unwrap();
    assert_eq!((changed_model.run_model.as_deref(), changed_model.run_effort), (Some("sonnet"), None));

    // Resetting overrides back to default never reuses a conversation that was pinned to an earlier model/effort.
    store.change_task(t1_id, crate::tasks::TaskChange { lane: Some("todo".into()), ..Default::default() }).unwrap();
    store
        .change_task(
            t2_id,
            crate::tasks::TaskChange { lane: Some("next".into()), run_model: Some("sonnet".into()), run_effort: Some("high".into()), ..Default::default() },
        )
        .unwrap();
    let (pinned_card, _) = store.prepare_start(project).unwrap();
    let pinned_uuid: Uuid = pinned_card.parse().unwrap();
    assert_eq!(store.agent_model(pinned_uuid).unwrap().as_deref(), Some("sonnet"));
    assert_eq!(store.agent_effort(pinned_uuid).unwrap().as_deref(), Some("high"));

    // Clear t2's overrides back to default and start again: must create a fresh unpinned card, not reuse `pinned_card`.
    store
        .change_task(t2_id, crate::tasks::TaskChange { run_model: Some("".into()), run_effort: Some("".into()), ..Default::default() })
        .unwrap();
    let (fresh_card, _) = store.prepare_start(project).unwrap();
    assert_ne!(fresh_card, pinned_card, "clearing overrides must not reuse a stale pinned conversation");
    let fresh_uuid: Uuid = fresh_card.parse().unwrap();
    assert_eq!(store.agent_model(fresh_uuid).unwrap(), None);
    assert_eq!(store.agent_effort(fresh_uuid).unwrap(), None);
}

#[tokio::test]
async fn scheduled_card_copies_execution_profile_to_its_conversation_and_run_row() {
    let (store, project) = store_with_project();
    let task = store.add_task(project, "Nightly audit", "todo", None, Some("Audit dependencies."), None).unwrap();
    let task_id: Uuid = task.id.parse().unwrap();
    store
        .change_task(
            task_id,
            crate::tasks::TaskChange {
                run_harness: Some("codex".into()),
                run_model: Some("gpt-5.4".into()),
                run_effort: Some("xhigh".into()),
                schedule: Some(crate::schedule::parse("every 3 hours").unwrap()),
                lane: Some("scheduled".into()),
                ..Default::default()
            },
        )
        .unwrap();
    let press = schedule_press(&store, project, task_id, "every 3 hours", true);
    store.approve_schedule(&press, &approval_of(&press)).unwrap();

    let card_id = Uuid::new_v4();
    let started = store.start_scheduled(task_id, card_id, unimatrix_protocol::unix_now() + 5, &unimatrix_protocol::Who::named(Some("Robin"))).unwrap();
    assert!(matches!(started, ScheduledStart::Run { .. }));
    assert_eq!(store.agent_harness(card_id).unwrap(), Some(Harness::Codex));
    assert_eq!(store.agent_model(card_id).unwrap().as_deref(), Some("gpt-5.4"));
    assert_eq!(store.agent_effort(card_id).unwrap().as_deref(), Some("xhigh"));
    let (status, runs) = store.call("GET", &format!("/v1/projects/{project}/tasks"), None).await;
    assert_eq!(status, 200);
    let run_row = runs
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["card_id"].as_str() == Some(card_id.to_string().as_str()))
        .expect("repeating run row");
    assert_eq!(run_row["run_harness"], "codex");
    assert_eq!(run_row["run_model"], "gpt-5.4");
    assert_eq!(run_row["run_effort"], "xhigh");
}

#[tokio::test]
async fn a_director_is_one_per_project_never_numbered_and_stays() {
    let (store, project) = store_with_project();
    let first = store.create_agent_card(project, "Check the URL", None, None).unwrap();
    let director = store.open_director(project).unwrap();
    let second = store.create_agent_card(project, "Look at the cart", None, None).unwrap();
    // It is there once, however often it is switched on.
    assert_eq!(store.open_director(project).unwrap(), director);
    assert_eq!(store.director_of(project).unwrap(), Some(director));
    assert!(store.is_director(director) && !store.is_director(first) && !store.is_director(Uuid::new_v4()));
    let agents = store.open_agents().unwrap();
    let of = |id: Uuid| agents.iter().find(|agent| agent.id == id).unwrap();
    assert_eq!((of(first).number, of(second).number, of(director).number), (Some(1), Some(2), None));
    assert!(of(director).director && !of(first).director);
    assert_eq!((of(director).numbered_label().as_str(), of(director).label(3).as_str()), ("Sample Director", "Sample Director"));
    assert_eq!(of(director).harness, Some(Harness::Claude));

    // Clients find it by its role, which an agent's card leaves out. It has a whiteboard, as every conversation but a
    // room's has.
    let in_room = store.create_agent_card(project, "In a room", None, None).unwrap();
    store.db.lock().unwrap().execute("UPDATE cards SET room_id = ?1 WHERE id = ?2", params![Uuid::new_v4().to_string(), in_room.to_string()]).unwrap();
    let (_, listed) = store.call("GET", "/v1/cards", None).await;
    let card = |id: Uuid| listed.as_array().unwrap().iter().find(|card| card["id"] == id.to_string()).unwrap().clone();
    assert_eq!((card(director)["role"].as_str(), card(director)["whiteboard"].as_bool()), (Some("director"), Some(true)), "{}", card(director));
    assert!(card(first).get("role").is_none() && card(first)["whiteboard"] == true, "{}", card(first));
    let (_, room_card) = store.call("GET", &format!("/v1/cards/{in_room}"), None).await;
    assert_eq!(room_card["card"]["whiteboard"], false, "a room's has none: {room_card}");

    // It is not moved to History, named or given another agent program.
    let (status, why) = store.call("POST", &format!("/v1/cards/{director}/close"), None).await;
    assert_eq!((status, why["error"].as_str()), (409, Some(DIRECTOR_STAYS)));
    let (status, _) = store.call("POST", &format!("/v1/cards/{director}/name"), Some(json!({ "name": "Boss" }))).await;
    assert_eq!(status, 409);
    store.set_harness(director, Harness::Codex).unwrap();
    assert_eq!(store.agent_of_card(director).unwrap().unwrap().harness, Some(Harness::Claude));

    // Switched off, it goes to History with what was said in it, and nothing brings it back as an agent.
    assert_eq!(store.close_director(project).unwrap(), Some(director));
    assert_eq!((store.director_of(project).unwrap(), store.close_director(project).unwrap()), (None, None));
    assert!(store.is_director(director));
    assert!(!store.reopen_agent_card(director).unwrap());
    // Its old session carried on in a terminal brings it back no more, and nothing said there is added to it.
    assert!(!store.bring_back(director).unwrap());
    store.catch_up(director, &[said(true, "Carry on"), said(false, "Carrying on.")]).unwrap();
    assert_eq!(store.director_of(project).unwrap(), None);
    let (_, kept) = store.call("GET", &format!("/v1/cards/{director}"), None).await;
    assert_eq!(kept["card"]["stage"], "history", "{kept}");
    assert!(!kept.to_string().contains("Carrying on."), "{kept}");
    // An agent's conversation still comes back that way.
    store.call("POST", &format!("/v1/cards/{first}/close"), None).await;
    assert!(store.bring_back(first).unwrap());
    // Switched on again it is the same conversation, still without a number, and the agents keep theirs.
    assert_eq!(store.open_director(project).unwrap(), director);
    let agents = store.open_agents().unwrap();
    let of = |id: Uuid| agents.iter().find(|agent| agent.id == id).unwrap();
    assert_eq!((of(first).number, of(second).number, of(director).number), (Some(1), Some(2), None));
    // A third agent takes the next number, not one the Director might have held.
    let third = store.create_agent_card(project, "One more", None, None).unwrap();
    assert_eq!(store.agent_of_card(third).unwrap().unwrap().number, Some(3));
}

#[tokio::test]
async fn a_directors_agents_go_by_project_agent() {
    let (store, project) = store_with_project();
    let director = store.open_director(project).unwrap();
    let first = store.create_agent_card(project, "Coupons", None, Some(director)).unwrap();
    let of = |id: Uuid| store.agent_of_card(id).unwrap().unwrap();
    // Alone among its project's numbered agents it is `Sample Agent`, and its handle carries its number.
    assert!(of(first).director_agent && !of(director).director_agent);
    assert_eq!((of(first).label(1).as_str(), of(first).numbered_label().as_str()), ("Sample Agent", "Sample Agent #1"));
    // With a sibling, each has its number.
    let second = store.create_agent_card(project, "Receipts", None, Some(director)).unwrap();
    assert_eq!((of(first).label(2).as_str(), of(second).label(2).as_str(), of(second).numbered_label().as_str()), ("Sample Agent #1", "Sample Agent #2", "Sample Agent #2"));
    // An agent started by anyone else keeps its project's name: one of the Director's agents, or the owner.
    let helper = store.create_agent_card(project, "Look it up", None, Some(first)).unwrap();
    let own = store.create_agent_card(project, "Talk", None, None).unwrap();
    assert!(!of(helper).director_agent && !of(own).director_agent);
    assert_eq!((of(helper).label(4).as_str(), of(own).numbered_label().as_str(), of(own).label(1).as_str()), ("Sample #3", "Sample #4", "Sample"));
    // The Director stays `Sample Director`, and a name the owner gives one of its agents wins.
    assert_eq!(of(director).label(4), "Sample Director");
    assert_eq!(store.call("POST", &format!("/v1/cards/{second}/name"), Some(json!({ "name": "Receipt checker" }))).await.0, 200);
    assert_eq!((of(second).label(4).as_str(), of(second).numbered_label().as_str()), ("Receipt checker", "Receipt checker"));
    // The open agents say the same, and Apps are told which agents a Director started.
    let open = store.open_agents().unwrap();
    let listed: Vec<(String, bool)> = open.iter().map(|agent| (agent.numbered_label(), agent.director_agent)).collect();
    assert_eq!(listed, vec![("Sample Agent #1".into(), true), ("Receipt checker".into(), true), ("Sample #3".into(), false), ("Sample #4".into(), false), ("Sample Director".into(), false)]);
    let (_, cards) = store.call("GET", "/v1/cards", None).await;
    let card = |id: Uuid| cards.as_array().unwrap().iter().find(|card| card["id"] == id.to_string()).unwrap().clone();
    assert_eq!(card(first)["director_agent"], true, "{}", card(first));
    assert!([director, helper, own].iter().all(|id| card(*id).get("director_agent").is_none()), "{cards}");
    // Its Director switched off, it is still one of the Director's agents.
    store.close_director(project).unwrap();
    assert_eq!(of(first).numbered_label(), "Sample Agent #1");

    // A project whose name already ends in the word "Agent" has it once.
    let store = CardStore::open(":memory:").unwrap();
    let project = Uuid::new_v4();
    store.describe(Uuid::new_v4(), "DESK", &[ProjectInfo { id: project, name: "Support agent".to_string(), harness: Harness::Claude, access: Access::EditFolder, busy: false, director: false }]).unwrap();
    let director = store.open_director(project).unwrap();
    let agent = store.create_agent_card(project, "Tickets", None, Some(director)).unwrap();
    let agent = store.agent_of_card(agent).unwrap().unwrap();
    assert_eq!((agent.label(1).as_str(), agent.label(2).as_str(), agent.numbered_label().as_str()), ("Support agent", "Support agent #1", "Support agent #1"));
}

#[tokio::test]
async fn a_director_takes_messages_and_never_a_proceed() {
    let (store, project) = store_with_project();
    let director = store.open_director(project).unwrap();
    let (_, card) = store.call("GET", &format!("/v1/cards/{director}"), None).await;
    let talk = Talk { machine: card["card"]["machine_id"].as_str().unwrap().parse().unwrap(), card: director, store, project };
    // A message waits for the machine as any does.
    let (status, detail, _) = talk.press(InstructionKind::Message, "What did we decide about coupons?").await;
    assert_eq!(status, 200, "{detail}");
    // A plan it could never show cannot be approved, and neither can anything else be begun in it.
    talk.report(RunEventKind::Asked { ask: Ask { id: "p1".into(), kind: AskKind::Plan { plan: "Change the cart.".into() } } });
    let (status, why, _) = talk.press(InstructionKind::Proceed, "Change the cart.").await;
    assert_eq!((status, why["error"].as_str()), (409, Some(DIRECTOR_READS)));
    // Its switch is the project's, not a press on its conversation.
    let (status, _, _) = talk.press(InstructionKind::Director, "off").await;
    assert_eq!(status, 400);
    // Switched off, it takes nothing more.
    talk.store.close_director(project).unwrap();
    let (status, why, _) = talk.press(InstructionKind::Message, "Are you there?").await;
    assert_eq!((status, why["error"].as_str()), (409, Some(DIRECTOR_OFF)));
}

#[tokio::test]
async fn a_board_card_never_runs_in_a_directors_conversation() {
    let (store, project) = store_with_project();
    let director = store.open_director(project).unwrap();
    let tasks = format!("/v1/projects/{project}/tasks");
    let (status, task) = store.call("POST", &tasks, Some(json!({ "title": "Coupons", "note": "Check them on the server.", "lane": "todo" }))).await;
    assert_eq!(status, 200, "{task}");
    let id: Uuid = task["id"].as_str().unwrap().parse().unwrap();
    // It is not tied to the Director's conversation, by whoever asks.
    let refused = store.link_session(id, Some(director), None, None).unwrap_err();
    assert!(refused.contains("a Director carries out no cards"), "{refused}");
    // Tied to it behind the store's back and moved to Next, it still starts in a conversation of its own.
    store.db.lock().unwrap().execute("UPDATE tasks SET card_id = ?1, brief = 'Check the coupons.', lane = 'next' WHERE id = ?2", params![director.to_string(), id.to_string()]).unwrap();
    let (status, started) = store.call("POST", &format!("{tasks}/start"), None).await;
    assert_eq!(status, 200, "{started}");
    let conversation = started["card"]["id"].as_str().unwrap_or_default().to_string();
    assert!(!conversation.is_empty() && conversation != director.to_string(), "{started}");
}

#[tokio::test]
async fn a_directors_switch_is_signed_for_the_project_and_says_on_or_off() {
    let talk = Talk::new().await;
    // Signed for the project, with no conversation named, as a change of agent is.
    let sign = |kind: InstructionKind, text: &str| {
        let target = Target { machine_id: talk.machine, machine_name: "DESK".into(), project_id: talk.project, project_name: "Sample".into(), card_id: Uuid::nil(), session_id: None, model: None, effort: None, from: None };
        SignedInstruction::sign(&generate_key(), kind, Uuid::new_v4(), target, None, None, text.to_string())
    };
    let path = format!("/v1/projects/{}/director", talk.project);
    // Only on or off, and only a Director's switch, is taken here.
    for text in ["maybe", "", "on please"] {
        let (status, _) = talk.store.call("POST", &path, Some(serde_json::to_value(sign(InstructionKind::Director, text)).unwrap())).await;
        assert_eq!(status, 400, "{text}");
    }
    let (status, _) = talk.store.call("POST", &path, Some(serde_json::to_value(sign(InstructionKind::Harness, "on")).unwrap())).await;
    assert_eq!(status, 400);
    // It waits for the machine, which checks who signed it, and is handed over at once, whatever the project is doing.
    let sent = sign(InstructionKind::Director, "on");
    let (status, queued) = talk.store.call("POST", &path, Some(serde_json::to_value(&sent).unwrap())).await;
    assert_eq!(status, 200, "{queued}");
    let busy = HashMap::from([(talk.project, vec![(talk.card, false)])]);
    let waiting = talk.store.waiting(&busy, Some(1)).unwrap();
    assert!(waiting.iter().any(|one| one.instruction.id == sent.instruction.id && one.instruction.kind == InstructionKind::Director), "{waiting:?}");
    // The project says whether it has one, as its machine last described it.
    let (_, projects) = talk.store.call("GET", "/v1/projects", None).await;
    assert_eq!(projects[0]["director"], false, "{projects}");
    let listed = [ProjectInfo { id: talk.project, name: "Sample".to_string(), harness: Harness::Claude, access: Access::EditFolder, busy: false, director: true }];
    talk.store.describe(talk.machine, "DESK", &listed).unwrap();
    let (_, projects) = talk.store.call("GET", "/v1/projects", None).await;
    assert_eq!(projects[0]["director"], true, "{projects}");
}

#[test]
fn a_database_from_before_directors_is_brought_up_to_date() {
    let (store, project) = store_with_project();
    let first = store.create_agent_card(project, "Check the URL", None, None).unwrap();
    {
        let db = store.db.lock().unwrap();
        // As one from before had it: every new conversation was numbered, and nothing kept a project to one Director.
        db.execute_batch(
            "DROP INDEX one_director; ALTER TABLE cards DROP COLUMN replaced_by; DROP TRIGGER number_new_agent; DROP TRIGGER number_agent_back;
             CREATE TRIGGER number_new_agent AFTER INSERT ON cards WHEN NEW.room_id IS NULL AND NEW.kind = 'task' AND NEW.stage <> 'history'
             BEGIN UPDATE cards SET number = 7 WHERE id = NEW.id; END;",
        )
        .unwrap();
        crate::db::number_agents(&db).unwrap();
        // Brought up to date twice, as at every start, it is the same.
        crate::db::number_agents(&db).unwrap();
    }
    let director = store.open_director(project).unwrap();
    let second = store.create_agent_card(project, "Look at the cart", None, None).unwrap();
    let number = |id: Uuid| store.agent_of_card(id).unwrap().unwrap().number;
    assert_eq!((number(first), number(director), number(second)), (Some(1), None, Some(2)));
    // A project has one Director at most.
    let second_one = || store.db.lock().unwrap().execute("UPDATE cards SET role = 'director' WHERE id = ?1", [first.to_string()]);
    assert!(second_one().is_err());

    // An index from before a Director's conversation could be replaced counted every one there was. It makes way for
    // today's, however often the database is opened, and the project keeps the Director it had, as its current one.
    let before = "CREATE UNIQUE INDEX IF NOT EXISTS one_director ON cards (project_id) WHERE role = 'director'";
    {
        let db = store.db.lock().unwrap();
        db.execute_batch("DROP INDEX one_director").unwrap();
        db.execute_batch(before).unwrap();
        crate::db::number_agents(&db).unwrap();
        crate::db::number_agents(&db).unwrap();
    }
    assert_eq!(store.director_of(project).unwrap(), Some(director));
    assert!(!store.director_replaced(director));
    an_agent_ends(&store, director, RunEventKind::Message { text: "We decided on coupons.".into() });
    let fresh = store.renew_director(director).unwrap();
    // With two of them it still opens, here and on a build from before, which makes its index only where there is none.
    {
        let db = store.db.lock().unwrap();
        crate::db::number_agents(&db).unwrap();
        db.execute_batch(before).unwrap();
    }
    assert_eq!(store.director_of(project).unwrap(), Some(fresh));
    // One current Director is still all a project has.
    assert!(second_one().is_err());
}

// ----- a Director's conversation moved to History --------------------------------------------------------

/// Every row that moving a Director's conversation to History may touch, to tell that a refused one touched none.
fn every_row(store: &CardStore) -> Vec<String> {
    let db = store.db.lock().unwrap();
    let mut rows = Vec::new();
    for table in ["cards", "messages", "instructions", "directed", "tasks", "room_asks", "room_ask_cards"] {
        let mut statement = db.prepare(&format!("SELECT * FROM {table} ORDER BY rowid")).unwrap();
        let columns = statement.column_count();
        let mut found = statement.query([]).unwrap();
        while let Some(row) = found.next().unwrap() {
            let values: Vec<rusqlite::types::Value> = (0..columns).map(|column| row.get(column).unwrap()).collect();
            rows.push(format!("{table} {values:?}"));
        }
    }
    rows
}

/// A way to sign what the owner does in a project's Director, and to report what it did.
async fn director_talk(store: &CardStore, project: Uuid) -> Talk {
    let card = store.open_director(project).unwrap();
    let (_, shown) = store.call("GET", &format!("/v1/cards/{card}"), None).await;
    Talk { machine: shown["card"]["machine_id"].as_str().unwrap().parse().unwrap(), card, store: store.clone(), project }
}

#[tokio::test]
async fn a_directors_conversation_goes_to_history_and_a_fresh_one_takes_its_place() {
    let (store, project) = store_with_project();
    let agent = store.create_agent_card(project, "Coupons", None, None).unwrap();
    let talk = director_talk(&store, project).await;
    let old = talk.card;
    // On a program, a model and a reasoning of its own, with a session in which something was said.
    store.set_director_program(project, Harness::Codex).unwrap();
    store
        .db
        .lock()
        .unwrap()
        .execute("UPDATE cards SET harness = 'codex', agent_model = 'gpt-5.4', agent_effort = 'xhigh' WHERE id = ?1", [old.to_string()])
        .unwrap();
    talk.report(RunEventKind::Session { session_id: "thread-1".into() });
    talk.report(RunEventKind::TurnEnded { final_message: "Coupons are checked on the server.".into() });
    assert_eq!(talk.detail().await["card"]["replaced"], false);

    let fresh = store.renew_director(old).unwrap();
    assert_ne!(fresh, old);
    assert_eq!(store.director_of(project).unwrap(), Some(fresh));
    assert!(store.is_director(old) && store.is_director(fresh));
    assert!(store.director_replaced(old) && !store.director_replaced(fresh) && !store.director_replaced(agent) && !store.director_replaced(Uuid::new_v4()));

    // The old one is in History with what was said in it, and says that another took its place.
    let kept = talk.detail().await;
    let card = &kept["card"];
    assert_eq!((card["stage"].as_str(), card["outcome"].as_str(), card["replaced"].as_bool()), (Some("history"), Some("done"), Some(true)), "{card}");
    assert!(card["current_instruction"].is_null() && card["session_id"] == "thread-1", "{card}");
    assert!(kept["messages"].to_string().contains("Coupons are checked on the server."), "{kept}");

    // The new one is empty, on the same program, model and reasoning, with no number and no session.
    let (_, shown) = store.call("GET", &format!("/v1/cards/{fresh}"), None).await;
    let card = &shown["card"];
    assert_eq!((card["stage"].as_str(), card["title"].as_str(), card["role"].as_str(), card["replaced"].as_bool()), (Some("drafting"), Some("Director"), Some("director"), Some(false)), "{card}");
    assert_eq!((card["harness"].as_str(), card["agent_model"].as_str(), card["agent_effort"].as_str()), (Some("codex"), Some("gpt-5.4"), Some("xhigh")), "{card}");
    assert!(card["number"].is_null() && card["session_id"].is_null() && card["ask"].is_null() && card["whiteboard"] == true, "{card}");
    assert!(roles(&shown).is_empty(), "{shown}");

    // Only a Director says whether it was replaced, in the list too, and only the current one is open.
    let (_, listed) = store.call("GET", "/v1/cards", None).await;
    let replaced = |id: Uuid| listed.as_array().unwrap().iter().find(|card| card["id"] == id.to_string()).and_then(|card| card.get("replaced").cloned());
    assert_eq!((replaced(old), replaced(fresh), replaced(agent)), (Some(json!(true)), Some(json!(false)), None), "{listed}");
    let open: Vec<Uuid> = store.open_agents().unwrap().iter().map(|agent| agent.id).collect();
    assert!(open.contains(&fresh) && !open.contains(&old), "{open:?}");
    // It took no number from the project's agents.
    let next = store.create_agent_card(project, "Receipts", None, None).unwrap();
    assert_eq!(store.agent_of_card(next).unwrap().unwrap().number, Some(2));

    // Moved once more, the project has three of them and one that is current.
    an_agent_ends(&store, fresh, RunEventKind::TurnEnded { final_message: "Nothing is under way.".into() });
    let third = store.renew_director(fresh).unwrap();
    assert_eq!(store.director_of(project).unwrap(), Some(third));
    assert!(store.director_replaced(old) && store.director_replaced(fresh) && !store.director_replaced(third));
    let (_, shown) = store.call("GET", &format!("/v1/cards/{third}"), None).await;
    assert_eq!((shown["card"]["harness"].as_str(), shown["card"]["agent_model"].as_str()), (Some("codex"), Some("gpt-5.4")), "carried on though no session ran in the second: {shown}");
}

#[test]
fn what_a_director_had_under_way_moves_with_it() {
    use unimatrix_protocol::rooms::MemberId;
    let (store, project, old, mut cards) = directed_board();
    // The last two on the board are the Director's own, and one it wrote is in the board's archive.
    let wrote = |title: &str| -> Uuid { store.add_task(project, title, "todo", None, Some(&format!("Add {title} to the cart.")), Some(old)).unwrap().id.parse().unwrap() };
    cards.extend(["Gift cards", "Vouchers"].map(wrote));
    let archived = wrote("Stamps");
    store.delete_task(archived, false).unwrap();
    store.hand_out(project, old, &cards.iter().map(|card| hand(*card)).collect::<Vec<_>>(), "press", i64::MAX).unwrap();
    // An agent that looked something up for it, one that went to History, and another that has nothing to do with it.
    let open = store.create_agent_card(project, "Where are refunds booked?", None, Some(old)).unwrap();
    let gone = store.create_agent_card(project, "Which coupons are there?", None, Some(old)).unwrap();
    let other = store.create_agent_card(project, "Talk", None, None).unwrap();
    assert!(store.put_away(gone));
    // It asked one agent, which answered and whose answer it was not told; another asked it twice, once answered.
    let (asked, waiting, answered) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
    store.note_ask_card(asked, old, Some(open)).unwrap();
    store.note_ask_card(waiting, other, Some(old)).unwrap();
    store.note_ask_card(answered, other, Some(old)).unwrap();
    {
        let db = store.db.lock().unwrap();
        for (post, state) in [(asked, "answered"), (waiting, "open"), (answered, "answered")] {
            let seat = MemberId::new(Uuid::new_v4(), project).key();
            db.execute(
                "INSERT INTO room_asks (post_id, asked, room_id, asker, chain, state, delivered, created_at) VALUES (?1, ?2, ?3, ?2, '[]', ?4, 1, 1)",
                params![post.to_string(), seat, Uuid::new_v4().to_string(), state],
            )
            .unwrap();
        }
        // A card in every state a handed-out one has, each reported to it and reminded of, all from long ago.
        for (card, state) in cards.iter().zip(["waiting", "working", "review", "done", "owner"]) {
            db.execute("UPDATE directed SET state = ?1, reported = 1, reminded = 1 WHERE task_id = ?2", params![state, card.to_string()]).unwrap();
        }
        db.execute_batch("UPDATE directed SET updated_at = 7; UPDATE cards SET updated_at = 7; UPDATE tasks SET updated_at = 7;").unwrap();
    }
    an_agent_ends(&store, old, RunEventKind::TurnEnded { final_message: "Five cards are under way.".into() });

    let fresh = store.renew_director(old).unwrap();

    // Every card it handed out is the fresh one's, and one to review is reported to it again from the start.
    let held: Vec<(String, bool, bool)> = cards
        .iter()
        .map(|card| {
            let held = store.directed(*card).unwrap().unwrap();
            (held.state, held.reported, held.reminded)
        })
        .collect();
    let shown: Vec<(&str, bool, bool)> = held.iter().map(|(state, reported, reminded)| (state.as_str(), *reported, *reminded)).collect();
    assert_eq!(shown, [("waiting", true, true), ("working", true, true), ("review", false, false), ("done", true, true), ("owner", true, true)]);
    let count = |sql: &str, id: Uuid| -> i64 { store.db.lock().unwrap().query_row(sql, [id.to_string()], |row| row.get(0)).unwrap() };
    for (id, handed, agents) in [(old, 0, 0), (fresh, 5, 2)] {
        assert_eq!(count("SELECT COUNT(*) FROM directed WHERE director_card = ?1", id), handed);
        assert_eq!(count("SELECT COUNT(*) FROM cards WHERE spawned_by = ?1", id), agents, "in History too");
    }
    assert_eq!(store.agent_of_card(open).unwrap().unwrap().spawned_by, Some(fresh));
    assert!(store.agent_of_card(open).unwrap().unwrap().director_agent);
    assert_eq!(store.research_since(fresh, 0).unwrap(), 2, "its caps go on counting");

    // The answer it was not told yet is the fresh one's to hear, and the question put to it is given anew.
    assert_eq!(store.asks_of_card(fresh).unwrap().iter().map(|ask| ask.post_id).collect::<Vec<_>>(), [asked]);
    assert!(store.answered_research(fresh).unwrap().is_empty());
    let reply = store.asks_of_card(fresh).unwrap().remove(0);
    store.asks_reported(&[(asked, reply.asked)]).unwrap();
    assert_eq!(store.answered_research(fresh).unwrap(), [open]);
    let given = store.asks_for_card(fresh).unwrap();
    assert_eq!(given.iter().map(|ask| (ask.post_id, ask.delivered)).collect::<Vec<_>>(), [(waiting, false)]);
    assert_eq!(store.asked_card_of_post(answered).unwrap(), Some(fresh));
    assert_eq!(count("SELECT delivered FROM room_asks WHERE post_id = ?1", answered), 1, "one that ended is not given again");
    assert!(store.asks_of_card(old).unwrap().is_empty() && store.asks_for_card(old).unwrap().is_empty());

    // The cards it wrote are the fresh one's, but for those in the board's archive.
    let origin = |card: Uuid| store.task(card).unwrap().unwrap().origin_card_id;
    assert_eq!((origin(cards[3]), origin(cards[4])), (Some(fresh.to_string()), Some(fresh.to_string())));
    assert_eq!((origin(cards[0]), origin(archived)), (None, Some(old.to_string())));

    // None of it is news: only the two conversations themselves changed now.
    let touched = |table: &str| -> i64 { store.db.lock().unwrap().query_row(&format!("SELECT COUNT(*) FROM {table} WHERE updated_at <> 7"), [], |row| row.get(0)).unwrap() };
    assert_eq!((touched("cards"), touched("directed"), touched("tasks")), (2, 0, 0));
}

#[test]
fn a_conversation_names_the_director_before_it() {
    let (store, project) = store_with_project();
    let first = store.open_director(project).unwrap();
    let agent = store.create_agent_card(project, "Coupons", None, None).unwrap();
    assert_eq!((store.director_before(first).unwrap(), store.director_before(agent).unwrap()), (None, None));
    // The time is that of the last thing said, whatever happened to the conversation since.
    an_agent_ends(&store, first, RunEventKind::Message { text: "We decided on coupons.".into() });
    an_agent_ends(&store, first, RunEventKind::TurnEnded { final_message: "They are checked on the server.".into() });
    {
        let db = store.db.lock().unwrap();
        db.execute("UPDATE messages SET created_at = 100 + id WHERE card_id = ?1", [first.to_string()]).unwrap();
    }
    let last: i64 = store.db.lock().unwrap().query_row("SELECT MAX(created_at) FROM messages WHERE card_id = ?1", [first.to_string()], |row| row.get(0)).unwrap();
    let second = store.renew_director(first).unwrap();
    assert_eq!(store.director_before(second).unwrap(), Some((first, last)));
    assert_eq!(store.director_before(first).unwrap(), None);
    // Each names the one it took the place of, not the first there was.
    an_agent_ends(&store, second, RunEventKind::Message { text: "Nothing is under way.".into() });
    let third = store.renew_director(second).unwrap();
    assert_eq!(store.director_before(third).unwrap().map(|(card, _)| card), Some(second));
}

#[tokio::test]
async fn a_moved_director_is_told_again_what_the_old_program_had() {
    use unimatrix_protocol::rooms::MemberId;
    let (store, project, director, cards) = directed_board();
    store.hand_out(project, director, &cards.iter().map(|card| hand(*card)).collect::<Vec<_>>(), "press", i64::MAX).unwrap();
    let talk = director_talk(&store, project).await;
    assert_eq!(talk.card, director);
    talk.report(RunEventKind::Session { session_id: "session-1".into() });
    // One card waits, one is worked on and one is in its review, and it was told of all of them. Another agent asked it
    // twice, and it asked one something itself.
    let other = store.create_agent_card(project, "Talk", None, None).unwrap();
    let (waiting, answered, asked) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
    store.note_ask_card(waiting, other, Some(director)).unwrap();
    store.note_ask_card(answered, other, Some(director)).unwrap();
    store.note_ask_card(asked, director, Some(other)).unwrap();
    let told = || {
        let db = store.db.lock().unwrap();
        db.execute("DELETE FROM room_asks", []).unwrap();
        for (post, state) in [(waiting, "open"), (answered, "answered"), (asked, "open")] {
            let seat = MemberId::new(Uuid::new_v4(), project).key();
            db.execute(
                "INSERT INTO room_asks (post_id, asked, room_id, asker, chain, state, delivered, created_at) VALUES (?1, ?2, ?3, ?2, '[]', ?4, 1, 1)",
                params![post.to_string(), seat, Uuid::new_v4().to_string(), state],
            )
            .unwrap();
        }
        for (card, state) in cards.iter().zip(["waiting", "working", "review"]) {
            db.execute("UPDATE directed SET state = ?1, reported = 1, reminded = 1 WHERE task_id = ?2", params![state, card.to_string()]).unwrap();
        }
    };
    let held = || -> Vec<(bool, bool)> {
        cards
            .iter()
            .map(|card| {
                let held = store.directed(*card).unwrap().unwrap();
                (held.reported, held.reminded)
            })
            .collect()
    };
    let given = || -> Vec<i64> {
        let db = store.db.lock().unwrap();
        [waiting, answered, asked].iter().map(|post| db.query_row("SELECT delivered FROM room_asks WHERE post_id = ?1", [post.to_string()], |row| row.get(0)).unwrap()).collect()
    };
    let session = || store.session_of(director).unwrap().map(|session| session.session_id);
    told();

    // Put on the program it is on, nothing changes, also in the middle of a turn.
    talk.report(RunEventKind::Started);
    let before = every_row(&store);
    assert!(!store.set_director_program(project, Harness::Claude).unwrap());
    assert_eq!(every_row(&store), before);

    // Moved while it asks the owner something: the question is off, and the Card is a conversation at rest.
    talk.report(RunEventKind::Asked { ask: question_ask() });
    assert!(store.set_director_program(project, Harness::Codex).unwrap());
    let card = talk.detail().await["card"].clone();
    assert!(card["stage"] == "your_turn" && card["ask"].is_null() && card["harness"] == "codex", "{card}");
    assert_eq!(session(), None);
    // The card in review is reported again, and the open question put to it is given again. Nothing else is.
    assert_eq!(held(), [(true, true), (true, true), (false, false)]);
    assert_eq!(given(), [0, 1, 1]);

    // Moved in the middle of a turn, with a message that turn had not taken in.
    talk.report(RunEventKind::Session { session_id: "thread-1".into() });
    talk.report(RunEventKind::Started);
    assert_eq!(talk.press(InstructionKind::Message, "And what about receipts?").await.0, 200);
    assert!(store.set_director_program(project, Harness::Agy).unwrap());
    let shown = talk.detail().await;
    assert!(shown["card"]["stage"] == "your_turn" && shown.to_string().contains("And what about receipts?"), "{shown}");
    let waits: i64 = store.db.lock().unwrap().query_row("SELECT COUNT(*) FROM messages WHERE card_id = ?1 AND queued <> 0", [director.to_string()], |row| row.get(0)).unwrap();
    assert_eq!(waits, 0);

    // Moved before the machine picked a message up, it still waits for the machine.
    talk.report(RunEventKind::Session { session_id: "conversation-1".into() });
    talk.report(RunEventKind::TurnEnded { final_message: "Receipts are next.".into() });
    assert_eq!(talk.press(InstructionKind::Message, "Go ahead.").await.0, 200);
    assert!(store.set_director_program(project, Harness::Claude).unwrap());
    let card = talk.detail().await["card"].clone();
    assert!(card["stage"] == "queued" && !card["current_instruction"].is_null(), "{card}");
    assert_eq!(session(), None);

    // A question the Bridge Service put on its Card is none of its own, and stays.
    talk.report(RunEventKind::Session { session_id: "session-2".into() });
    talk.report(RunEventKind::TurnEnded { final_message: "Receipts are under way.".into() });
    let (request, _) = store.add_request(project, "Talk", "Fix the coupons", "They are counted twice.", "todo").unwrap();
    assert!(store.show_request(director, &Ask { id: request.id.clone(), ..question_ask() }).unwrap());
    assert!(store.set_director_program(project, Harness::Codex).unwrap());
    assert_eq!(store.ask_of(director).unwrap().map(|ask| ask.id), Some(request.id));
    assert_eq!(talk.stage().await, "your_turn");
}

#[tokio::test]
async fn a_replaced_director_never_comes_back() {
    let (store, project) = store_with_project();
    let agent = store.create_agent_card(project, "Coupons", None, None).unwrap();
    let talk = director_talk(&store, project).await;
    let old = talk.card;
    let refused = |card: Uuid, why: &str| {
        let before = every_row(&store);
        let said = store.renew_director(card).unwrap_err();
        assert!(said.contains(why), "{said}");
        assert_eq!(every_row(&store), before, "a refusal changes nothing: {why}");
    };
    refused(agent, "not a Director's");
    refused(Uuid::new_v4(), "not a Director's");
    refused(old, "new already");
    // At work, or waiting on the owner, it stays where it is.
    assert_eq!(talk.press(InstructionKind::Message, "What did we decide about coupons?").await.0, 200);
    refused(old, STOP_FIRST);
    talk.report(RunEventKind::Started);
    refused(old, STOP_FIRST);
    talk.report(RunEventKind::Asked { ask: question_ask() });
    refused(old, STOP_FIRST);
    talk.report(RunEventKind::TurnEnded { final_message: "They are checked on the server.".into() });
    // Nor does one switched off start over: it is switched on first.
    store.close_director(project).unwrap();
    refused(old, DIRECTOR_OFF);
    store.open_director(project).unwrap();
    let fresh = store.renew_director(old).unwrap();
    // Two presses make one fresh conversation.
    refused(old, DIRECTOR_REPLACED);

    for on in [true, false] {
        if !on {
            assert_eq!(store.close_director(project).unwrap(), Some(fresh));
        }
        // Whatever it is sent is refused, also what would write its stage by itself, and leaves no trace.
        let before = every_row(&store);
        for kind in [
            InstructionKind::Message,
            InstructionKind::Proceed,
            InstructionKind::Answer,
            InstructionKind::Permit,
            InstructionKind::Cancel,
            InstructionKind::Access,
            InstructionKind::Harness,
            InstructionKind::Schedule,
            InstructionKind::Director,
            InstructionKind::Approve,
        ] {
            let (status, why, _) = talk.press(kind, "Are you there?").await;
            assert_eq!((status, why["error"].as_str()), (409, Some(DIRECTOR_REPLACED)), "{kind:?}");
        }
        assert_eq!(every_row(&store), before);
        let (status, why) = store.call("POST", &format!("/v1/cards/{old}/close"), None).await;
        assert_eq!((status, why["error"].as_str()), (409, Some(DIRECTOR_STAYS)));
        // What its old process still reports leaves it in History, waiting on nobody.
        for late in [
            RunEventKind::Started,
            RunEventKind::Asked { ask: question_ask() },
            RunEventKind::Asked { ask: Ask { id: "p1".into(), kind: AskKind::Plan { plan: "Change the cart.".into() } } },
            RunEventKind::TurnEnded { final_message: "Done after all.".into() },
            RunEventKind::Failed { reason: "It crashed.".into() },
            RunEventKind::Cancelled,
        ] {
            let what = format!("{late:?}");
            talk.report(late);
            let card = talk.detail().await["card"].clone();
            assert!(card["stage"] == "history" && card["ask"].is_null() && card["replaced"] == true, "{what}: {card}");
        }
        assert_eq!(store.director_of(project).unwrap(), on.then_some(fresh));
    }

    // Switched off and on again, the current one is back, and the other still in History.
    assert_eq!(store.open_director(project).unwrap(), fresh);
    assert_eq!((store.director_of(project).unwrap(), talk.stage().await.as_str()), (Some(fresh), "history"));
    assert!(!store.reopen_agent_card(old).unwrap() && !store.bring_back(old).unwrap());
    // Another program is the current one's alone.
    let program = |card: Uuid| store.agent_of_card(card).unwrap().unwrap().harness;
    assert!(store.set_director_program(project, Harness::Codex).unwrap());
    assert_eq!((program(old), program(fresh)), (Some(Harness::Claude), Some(Harness::Codex)));
}

// ----- a Director's work ---------------------------------------------------------------------------------

/// A project with its Director, and two cards in To do with briefs.
fn directed_board() -> (CardStore, Uuid, Uuid, Vec<Uuid>) {
    let (store, project) = store_with_project();
    let director = store.open_director(project).unwrap();
    let cards = ["Coupons", "Receipts", "Refunds"]
        .iter()
        .map(|title| store.add_task(project, title, "todo", None, Some(&format!("Add {title} to the cart.")), None).unwrap().id.parse().unwrap())
        .collect();
    (store, project, director, cards)
}

#[test]
fn a_quota_hold_keeps_batch_and_approval_boundaries() {
    let (store, project, director, ids) = directed_board();
    let mut batch = ids.iter().map(|id| directing::HandOut { batch: Some(1), ..hand(*id) }).collect::<Vec<_>>();
    batch[0].quota_hold = Some("Low".into());
    batch[0].allow_fallback = true;
    batch[2].batch = Some(2);
    store.hand_out(project, director, &batch, "press", 100).unwrap();
    let (ready, expired) = store.next_directed(project, 99).unwrap();
    assert!(expired.is_empty());
    assert_eq!(ready.iter().map(|c| c.task).collect::<Vec<_>>(), [ids[1]]);
    assert!(store.directed(ids[0]).unwrap().unwrap().allow_fallback);
    assert!(!ready[0].allow_fallback);
    let (_, expired) = store.next_directed(project, 101).unwrap();
    assert!(!expired.iter().any(|c| c.task == ids[0]));
    store.quota_wait(ids[0], None).unwrap();
    let (ready, expired) = store.next_directed(project, 102).unwrap();
    assert!(ready.is_empty());
    assert_eq!(expired[0].task, ids[0]);
}

#[test]
fn quota_decisions_cannot_be_claimed_twice_or_moved_to_an_edit() {
    let (store, project) = store_with_project();
    let labels = ["Hold".into(), "Spend once".into()];
    let (id, ..) = store.quota_request("run", "original", project, &labels).unwrap();
    assert!(store.quota_request("run", "edited", project, &labels).is_err());
    assert!(!store.claim_quota(&id, "Spend once").unwrap());
    let (id, ..) = store.quota_request("run", "edited", project, &labels).unwrap();
    store.db.lock().unwrap().execute("UPDATE quota_requests SET decision = 'Spend once' WHERE id = ?1", [&id]).unwrap();
    let claims = (0..2).map(|_| {
        let (store, id) = (store.clone(), id.clone());
        std::thread::spawn(move || store.claim_quota(&id, "Spend once").unwrap())
    }).collect::<Vec<_>>();
    assert_eq!(claims.into_iter().map(|c| c.join().unwrap()).filter(|ok| *ok).count(), 1);
}

fn hand(task: Uuid) -> directing::HandOut {
    directing::HandOut { task, ..Default::default() }
}

fn an_agent_ends(store: &CardStore, agent: Uuid, kind: RunEventKind) {
    store.record(&RunEvent { event_id: Uuid::new_v4(), instruction_id: Uuid::new_v4(), card_id: agent, kind }).unwrap();
}

#[test]
fn a_directors_cards_start_one_at_a_time_and_a_failed_one_waits_for_its_verdict() {
    let (store, project, director, cards) = directed_board();
    // Only cards with a brief are handed out, an idea too, each once.
    let idea: Uuid = store.add_task(project, "Someday", "ideas", None, None, None).unwrap().id.parse().unwrap();
    assert!(store.hand_out(project, director, &[hand(idea)], "press", i64::MAX).unwrap_err().contains("no brief"));
    let bare: Uuid = store.add_task(project, "Bare", "todo", None, None, None).unwrap().id.parse().unwrap();
    assert!(store.hand_out(project, director, &[hand(bare)], "press", i64::MAX).unwrap_err().contains("no brief"));
    assert!(store.hand_out(project, director, &[hand(cards[0]), hand(cards[0])], "press", i64::MAX).unwrap_err().contains("twice"));
    let handed = store.hand_out(project, director, &[hand(cards[0]), hand(cards[1])], "press", i64::MAX).unwrap();
    assert!(handed.iter().all(|task| task.lane == "next" && task.directed.as_deref() == Some("waiting")), "{handed:?}");
    assert!(store.hand_out(project, director, &[hand(cards[1])], "press", i64::MAX).unwrap_err().contains("already"));
    // The board's own start leaves them alone.
    assert!(store.next_tasks(project).unwrap().is_empty());
    assert!(store.prepare_start(project).is_err());

    // The first starts with an agent of the Director's; the second waits until it is through.
    let (next, expired) = store.next_directed(project, now()).unwrap();
    assert_eq!((next.iter().map(|next| next.task).collect::<Vec<_>>(), expired.len()), (vec![cards[0]], 0));
    let agent = store.create_agent_card(project, "Coupons", None, Some(director)).unwrap();
    assert_eq!(store.dispatched(cards[0], agent, Some("aaaaaaa"), Some("bbbbbbb")).unwrap(), "Add Coupons to the cart.");
    let task = store.task(cards[0]).unwrap().unwrap();
    assert_eq!((task.lane.as_str(), task.card_id, task.directed.as_deref()), ("in_progress", Some(agent.to_string()), Some("working")));
    assert!(store.next_directed(project, now()).unwrap().0.is_empty(), "one at a time");

    // Its agent's turn failed, so the card waits for the Director's verdict.
    assert!(!store.task_done(agent, true).unwrap());
    an_agent_ends(&store, agent, RunEventKind::Failed { reason: "It crashed.".into() });
    assert_eq!(store.task(cards[0]).unwrap().unwrap().lane, "in_progress", "a failure goes to the Director's review too");
    assert!(store.to_review(cards[0], Some("ccccccc")).unwrap());
    assert_eq!(store.task(cards[0]).unwrap().unwrap().directed.as_deref(), Some("review"));
    assert!(store.next_directed(project, now()).unwrap().0.is_empty(), "the Director reviews it first");

    // Two fix rounds, and no third.
    assert_eq!(store.fix_round(cards[0]).unwrap(), Some(2));
    assert!(store.to_review(cards[0], Some("ddddddd")).unwrap());
    assert_eq!(store.fix_round(cards[0]).unwrap(), Some(3));
    assert!(store.to_review(cards[0], Some("eeeeeee")).unwrap());
    assert_eq!(store.fix_round(cards[0]).unwrap(), None);
    assert!(store.review_done(cards[0]).unwrap());
    let task = store.task(cards[0]).unwrap().unwrap();
    assert_eq!((task.lane.as_str(), task.directed.as_deref()), ("done", Some("done")));
    // Then the next starts.
    assert_eq!(store.next_directed(project, now()).unwrap().0.first().map(|next| next.task), Some(cards[1]));
}

/// A card whose agent ended its turn well is through: the next batch starts before the Director had a look. Sent back
/// after that, it runs beside the batches, and neither waits for the other.
#[test]
fn the_next_batch_starts_while_a_finished_card_has_not_been_looked_at() {
    let (store, project, director, cards) = directed_board();
    store.hand_out(project, director, &[hand(cards[0]), hand(cards[1])], "press", i64::MAX).unwrap();
    let agents: Vec<Uuid> = cards[..2].iter().map(|_| store.create_agent_card(project, "Agent", None, Some(director)).unwrap()).collect();
    store.dispatched(cards[0], agents[0], None, None).unwrap();
    assert!(store.finished(cards[0], Some("ccccccc")).unwrap());
    let held = store.directed(cards[0]).unwrap().unwrap();
    assert!(held.state == directing::DONE && !held.reported && !held.looked, "{held:?}");
    assert_eq!(store.task(cards[0]).unwrap().unwrap().lane, "done");
    assert_eq!(store.unreported(project).unwrap().iter().map(|held| held.task).collect::<Vec<_>>(), [cards[0]], "the Director still hears of it");
    assert_eq!(starting(&store, project), [cards[1]]);

    store.dispatched(cards[1], agents[1], None, None).unwrap();
    assert_eq!(store.review_fix(cards[0], "Refuse a negative coupon.", i64::MAX).unwrap(), Some(2));
    assert!(store.directed(cards[0]).unwrap().unwrap().looked);
    assert_eq!(starting(&store, project), [cards[0]], "beside the batch at work");
    assert_eq!(store.batch_place(cards[0]).unwrap(), None);
    store.finished(cards[1], None).unwrap();
    store.hand_out(project, director, &[hand(cards[2])], "press", i64::MAX).unwrap();
    assert_eq!(starting(&store, project), [cards[0], cards[2]], "the next batch waits for no fix");
}

#[test]
fn a_card_starts_only_as_it_was_handed_out_and_the_owner_may_take_it_over() {
    let (store, project, director, cards) = directed_board();
    store.hand_out(project, director, &[hand(cards[0]), hand(cards[1])], "press", i64::MAX).unwrap();
    // A brief changed after it was handed out does not start: the card is back in To do, and the Director's no more.
    store.change_task(cards[0], TaskChange { brief: Some("Something else.".into()), ..Default::default() }).unwrap();
    assert!(store.ready_directed(cards[0]).unwrap_err().contains("brief changed"));
    let task = store.task(cards[0]).unwrap().unwrap();
    assert_eq!((task.lane.as_str(), task.directed), ("todo", None));

    // Its agent moving the card is held off elsewhere; the owner moving it takes it over.
    let agent = store.create_agent_card(project, "Receipts", None, Some(director)).unwrap();
    store.dispatched(cards[1], agent, None, None).unwrap();
    assert!(store.directed_by_agent(agent).unwrap().is_some());
    store.change_task(cards[1], TaskChange { lane: Some("done".into()), ..Default::default() }).unwrap();
    assert_eq!(store.task(cards[1]).unwrap().unwrap().directed.as_deref(), Some("done"));
    assert!(store.directed_by_agent(agent).unwrap().is_none());
    assert_eq!(store.directed_agent(agent).unwrap().unwrap().state, "done");

    // A card that waits too long goes back to To do.
    store.hand_out(project, director, &[hand(cards[0])], "press", 0).unwrap();
    let (next, expired) = store.next_directed(project, now()).unwrap();
    assert_eq!((next.len(), expired.len()), (0, 1));
    assert_eq!(store.task(cards[0]).unwrap().unwrap().lane, "todo");

    // The owner writing to an agent at work takes its card over.
    store.hand_out(project, director, &[hand(cards[2]), hand(cards[0])], "press", i64::MAX).unwrap();
    let third = store.create_agent_card(project, "Refunds", None, Some(director)).unwrap();
    store.dispatched(cards[2], third, None, None).unwrap();
    assert_eq!(store.step_in(third).unwrap().map(|held| held.task), Some(cards[2]));
    assert_eq!(store.step_in(third).unwrap(), None, "once");
    // Agents started to look things up count; those handed a card do not.
    let research = store.create_agent_card(project, "Where are refunds booked?", None, Some(director)).unwrap();
    assert_eq!(store.research_since(director, 0).unwrap(), 1, "{research}");

    // Switched off, its waiting cards go back to To do and those at work are the owner's.
    let fourth = store.create_agent_card(project, "Coupons", None, Some(director)).unwrap();
    store.dispatched(cards[0], fourth, None, None).unwrap();
    let held = store.stop_directing(project).unwrap();
    assert_eq!(held.iter().map(|held| held.task).collect::<Vec<_>>(), [cards[0]]);
    assert_eq!(store.task(cards[0]).unwrap().unwrap().directed.as_deref(), Some("owner"));
    // The completed handoff keeps the project listed only until its agent goes to History.
    assert_eq!(store.directing_projects().unwrap(), [project]);
    assert_eq!(store.through_agents(project, false).unwrap(), [(cards[1], agent)]);
    assert!(store.put_away_if(agent, Some(directing::Retirement::Board { project, led: false, task: cards[1] })));
    assert!(store.directing_projects().unwrap().is_empty());
}

/// A Card store kept in a file of its own, which is gone again when the test ends.
struct StoreFile(std::path::PathBuf);

impl StoreFile {
    fn new() -> Self {
        Self(std::env::temp_dir().join(format!("unimatrix-cards-{}.db", Uuid::new_v4())))
    }

    fn open(&self) -> CardStore {
        CardStore::open(&self.0.to_string_lossy()).unwrap()
    }
}

impl Drop for StoreFile {
    fn drop(&mut self) {
        for ending in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{}{ending}", self.0.to_string_lossy()));
        }
    }
}

#[test]
fn next_stays_locked_only_on_its_project_across_restarts_and_new_project_lists() {
    let file = StoreFile::new();
    let machine = Uuid::new_v4();
    let [project, other] = [Uuid::new_v4(), Uuid::new_v4()];
    let listed = [(project, "Storefront"), (other, "Billing")].map(|(id, name)| ProjectInfo {
        id, name: name.into(), harness: Harness::Claude, access: Access::EditFolder, busy: false, director: false,
    });
    {
        let store = file.open();
        store.describe(machine, "DESK", &listed).unwrap();
        assert!(!store.next_locked(project).unwrap());
        store.set_next_locked(project, true).unwrap();
    }
    {
        let store = file.open();
        store.describe(machine, "DESK", &listed).unwrap();
        assert!(store.next_locked(project).unwrap());
        assert!(!store.next_locked(other).unwrap());
        store.set_next_locked(project, false).unwrap();
    }
    let store = file.open();
    store.describe(machine, "DESK", &listed).unwrap();
    assert!(!store.next_locked(project).unwrap());
    assert!(!store.next_locked(other).unwrap());
}

/// A check card is kept with its grant: a Card store opened again, as after a restart, still knows which card checks
/// the others, and the card starts as one.
#[test]
fn a_check_card_stays_one_across_a_restart() {
    let file = StoreFile::new();
    let (project, cards) = {
        let store = file.open();
        let project = Uuid::new_v4();
        let listed = [ProjectInfo { id: project, name: "Sample".to_string(), harness: Harness::Claude, access: Access::EditFolder, busy: false, director: true }];
        store.describe(Uuid::new_v4(), "DESK", &listed).unwrap();
        let director = store.open_director(project).unwrap();
        let cards: Vec<Uuid> = ["Coupons", "Check the coupons"]
            .iter()
            .map(|title| store.add_task(project, title, "todo", None, Some(&format!("{title}.")), None).unwrap().id.parse().unwrap())
            .collect();
        let check = directing::HandOut { check: true, quota_hold: Some("Low".into()), ..hand(cards[1]) };
        store.hand_out(project, director, &[hand(cards[0]), check], "press", i64::MAX).unwrap();
        assert!(!store.directed(cards[0]).unwrap().unwrap().check && store.directed(cards[1]).unwrap().unwrap().check);
        (project, cards)
    };
    let store = file.open();
    assert!(!store.directed(cards[0]).unwrap().unwrap().check, "an implementation card");
    assert!(store.directed(cards[1]).unwrap().unwrap().check, "still a check card");
    assert_eq!(store.directed(cards[1]).unwrap().unwrap().quota_hold.as_deref(), Some("Low"));
    store.quota_wait(cards[1], None).unwrap();
    // Each starts as what it was handed out as.
    let first = store.next_directed(project, now()).unwrap().0.remove(0);
    assert_eq!((first.task, first.check), (cards[0], false));
    let director = store.director_of(project).unwrap().unwrap();
    let agent = store.create_agent_card(project, "Coupons", None, Some(director)).unwrap();
    store.dispatched(cards[0], agent, None, None).unwrap();
    store.to_review(cards[0], None).unwrap();
    store.review_done(cards[0]).unwrap();
    let second = store.next_directed(project, now()).unwrap().0.remove(0);
    assert_eq!((second.task, second.check), (cards[1], true));
}

/// A database from before check cards gains the column, once however often it is brought up to date, and every card
/// it handed out before is an implementation card.
#[test]
fn a_database_from_before_check_cards_is_brought_up_to_date() {
    let (store, project, director, cards) = directed_board();
    store.hand_out(project, director, &[hand(cards[0])], "press", i64::MAX).unwrap();
    {
        let db = store.db.lock().unwrap();
        db.execute_batch("ALTER TABLE directed DROP COLUMN is_check").unwrap();
        crate::directing::create_table(&db).unwrap();
        crate::directing::create_table(&db).unwrap();
    }
    assert!(!store.directed(cards[0]).unwrap().unwrap().check);
    store.hand_out(project, director, &[directing::HandOut { check: true, ..hand(cards[1]) }], "press", i64::MAX).unwrap();
    assert!(store.directed(cards[1]).unwrap().unwrap().check);
}

/// What the owner signs to check a card for the Director, or to take the check back: its title and brief as they read them.
fn check_press(store: &CardStore, project: Uuid, task: Uuid, checked: bool) -> SignedInstruction {
    let found = store.task(task).unwrap().unwrap();
    let check = unimatrix_protocol::CardCheck {
        task,
        title_sha256: unimatrix_protocol::sha256_hex(found.title.as_bytes()),
        brief_sha256: unimatrix_protocol::sha256_hex(found.brief.as_bytes()),
        checked,
    };
    let machine: String = store.db.lock().unwrap().query_row("SELECT machine_id FROM projects WHERE id = ?1", [project.to_string()], |row| row.get(0)).unwrap();
    let target = Target { machine_id: machine.parse().unwrap(), machine_name: "DESK".into(), project_id: project, project_name: "Sample".into(), card_id: Uuid::nil(), session_id: None, model: None, effort: None, from: None };
    SignedInstruction::sign(&generate_key(), InstructionKind::Approve, Uuid::new_v4(), target, None, None, serde_json::to_string(&check).unwrap())
}

fn check_of(signed: &SignedInstruction) -> unimatrix_protocol::CardCheck {
    serde_json::from_str(&signed.text).unwrap()
}

#[tokio::test]
async fn a_check_holds_while_the_card_reads_as_the_owner_checked_it() {
    let (store, project) = store_with_project();
    let id: Uuid = store.add_task(project, "Coupons", "todo", None, Some("Refuse big coupons."), None).unwrap().id.parse().unwrap();
    assert!(!store.task(id).unwrap().unwrap().checked, "nothing is checked until the owner checks it");
    // A press on a card that changed since it was read is refused, by the store and by the route.
    let press = check_press(&store, project, id, true);
    store.change_task(id, TaskChange { brief: Some("Refuse coupons.".into()), ..Default::default() }).unwrap();
    assert!(store.checkable(project, &check_of(&press)).unwrap_err().contains("changed since you read it"));
    let (status, refused) = store.call("POST", &format!("/v1/projects/{project}/approve"), Some(serde_json::to_value(&press).unwrap())).await;
    assert!(status == 409 && refused["error"].as_str().unwrap().contains("changed since"), "{refused}");
    // Signed as it reads, the route queues it at once for the Bridge Service, which checks the card.
    let press = check_press(&store, project, id, true);
    let (status, _) = store.call("POST", &format!("/v1/projects/{project}/approve"), Some(serde_json::to_value(&press).unwrap())).await;
    assert_eq!(status, 200);
    assert_eq!(store.waiting(&HashMap::new(), None).unwrap(), vec![press.clone()], "it waits for no folder");
    assert!(store.set_check(project, &check_of(&press)).unwrap().checked);
    let (_, listed) = store.call("GET", &format!("/v1/projects/{project}/tasks"), None).await;
    assert_eq!(listed[0]["checked"], true, "{listed}");
    // A new title or a rewritten brief loses it; the check is taken back too.
    store.change_task(id, TaskChange { brief: Some("Refuse every coupon.".into()), ..Default::default() }).unwrap();
    assert!(!store.task(id).unwrap().unwrap().checked, "a rewritten brief loses the check");
    store.set_check(project, &check_of(&check_press(&store, project, id, true))).unwrap();
    store.change_task(id, TaskChange { title: Some("Coupons, all of them".into()), ..Default::default() }).unwrap();
    assert!(!store.task(id).unwrap().unwrap().checked, "a new title loses the check");
    store.set_check(project, &check_of(&check_press(&store, project, id, true))).unwrap();
    assert!(!store.set_check(project, &check_of(&check_press(&store, project, id, false))).unwrap().checked, "taken back");
    // An idea checked before it had a brief keeps the check when its first brief is written, and not after.
    let idea: Uuid = store.add_task(project, "Gift cards", "ideas", None, None, None).unwrap().id.parse().unwrap();
    store.set_check(project, &check_of(&check_press(&store, project, idea, true))).unwrap();
    store.change_task(idea, TaskChange { brief: Some("Sell gift cards.".into()), ..Default::default() }).unwrap();
    assert!(store.task(idea).unwrap().unwrap().checked, "its first brief keeps the check");
    // Only a card on this project's board is checked.
    assert!(store.checkable(Uuid::new_v4(), &check_of(&check_press(&store, project, idea, true))).unwrap_err().contains("another project"));
}

/// A Director's agents whose cards are done and that it has not looked at are through once the check card that covers them
/// is done: a check card's own agent once it is done, and one the owner wrote to or whose card waits for the owner never.
/// While the Director is off, a card no check covers is through once done.
#[test]
fn a_directors_agents_are_through_once_their_check_passes() {
    let (store, project, director, cards) = directed_board();
    let check = directing::HandOut { check: true, ..hand(cards[2]) };
    store.hand_out(project, director, &[hand(cards[0]), hand(cards[1]), check], "press", i64::MAX).unwrap();
    assert_eq!(store.covered_by(cards[2]).unwrap().iter().map(|held| held.task).collect::<Vec<_>>(), cards[..2], "the check covers the cards before it");
    let agents: Vec<Uuid> = cards.iter().map(|_| store.create_agent_card(project, "Agent", None, Some(director)).unwrap()).collect();
    let through = || store.through_agents(project, true).unwrap().into_iter().map(|(_, agent)| agent).collect::<Vec<_>>();
    for (number, task) in cards[..2].iter().enumerate() {
        store.dispatched(*task, agents[number], None, None).unwrap();
        store.finished(*task, None).unwrap();
    }
    assert!(through().is_empty(), "the check card is still to come");
    assert!(store.directing_projects().unwrap().contains(&project));
    store.stepped_in(agents[0]).unwrap();
    store.dispatched(cards[2], agents[2], None, None).unwrap();
    store.to_review(cards[2], None).unwrap();
    store.to_owner(cards[2]).unwrap();
    assert!(through().is_empty(), "a check that waits for the owner did not pass");
    // A verdict on its own cannot resolve a check parked in In progress.
    store.db.lock().unwrap().execute("UPDATE directed SET state = 'done' WHERE task_id = ?1", [cards[2].to_string()]).unwrap();
    assert!(through().is_empty());
    store.change_task(cards[2], TaskChange { lane: Some("done".into()), ..Default::default() }).unwrap();
    assert_eq!(through(), [agents[1], agents[2]], "the check passed; the owner wrote to the first agent");
    // In History they are through no more.
    for agent in &agents[1..] {
        assert!(store.put_away(*agent));
    }
    assert!(through().is_empty());
    assert!(!store.put_away(director), "a Director never goes");
    // A card no check covers is through only while the Director is off, when no check comes for it.
    let later: Uuid = store.add_task(project, "Gift cards", "todo", None, Some("Sell gift cards."), None).unwrap().id.parse().unwrap();
    store.hand_out(project, director, &[hand(later)], "press", i64::MAX).unwrap();
    let agent = store.create_agent_card(project, "Agent", None, Some(director)).unwrap();
    store.dispatched(later, agent, None, None).unwrap();
    store.finished(later, None).unwrap();
    assert!(through().is_empty(), "the Director's look and its round's check are still to come");
    assert_eq!(store.through_agents(project, false).unwrap().into_iter().map(|(_, agent)| agent).collect::<Vec<_>>(), [agent]);
    store.delete_task(later, false).unwrap();
    assert_eq!(through(), [agent]);
    store.delete_task(later, true).unwrap();
    assert!(through().is_empty());
}

/// Runs a card of the Director's through to Done with `agent`, as its agent and the Director's verdict would.
fn run_through(store: &CardStore, task: Uuid, agent: Uuid) {
    store.dispatched(task, agent, None, None).unwrap();
    store.to_review(task, None).unwrap();
    store.review_done(task).unwrap();
}

/// What an agent of the Director's says on its Card that it waits for, in the list and in its conversation alike. One that
/// may go to History waits for nothing.
async fn waits_for(store: &CardStore, project: Uuid, agent: Uuid) -> Option<String> {
    let (_, listed) = store.call("GET", "/v1/cards", None).await;
    let (_, read) = store.call("GET", &format!("/v1/cards/{agent}"), None).await;
    let card = listed.as_array().unwrap().iter().find(|card| card["id"] == agent.to_string()).unwrap();
    assert_eq!(card.get("waits_for"), read["card"].get("waits_for"));
    let waits = card.get("waits_for").map(|waits| waits.as_str().unwrap().to_string());
    assert!(waits.is_none() || !store.through_agents(project, true).unwrap().iter().any(|(_, through)| *through == agent), "{waits:?}, and it may go");
    waits
}

/// A Director's agent whose card is done says on its Card what keeps it from History: its merge, then the Director's look,
/// and nothing from then on, whatever its check does. One at work and one the owner wrote to say nothing.
#[tokio::test]
async fn a_directors_agent_says_what_it_waits_for_until_it_may_go() {
    let (store, project, director, cards) = directed_board();
    let batch = |task: Uuid| directing::HandOut { batch: Some(1), ..hand(task) };
    store.hand_out(project, director, &[batch(cards[0]), batch(cards[1])], "press", i64::MAX).unwrap();
    let [agent, theirs, checker] = [0, 1, 2].map(|_| store.create_agent_card(project, "Agent", None, Some(director)).unwrap());
    store.dispatched(cards[0], agent, None, None).unwrap();
    store.set_worktree(cards[0], "/data/worktrees/coupons", "director/coupons").unwrap();
    assert_eq!(waits_for(&store, project, agent).await, None, "at work");
    run_through(&store, cards[1], theirs);
    store.stepped_in(theirs).unwrap();

    store.finished(cards[0], None).unwrap();
    assert_eq!(waits_for(&store, project, agent).await.as_deref(), Some("merge"));
    store.merged(cards[0]).unwrap();
    assert_eq!(waits_for(&store, project, agent).await.as_deref(), Some("director"));
    let before = store.revision();
    store.looked(cards[0]).unwrap();
    assert!(store.revision() > before, "the Apps hear of it");
    assert_eq!(waits_for(&store, project, agent).await, None, "its round's check is still to come, and it may go");
    assert_eq!(store.through_agents(project, true).unwrap(), [(cards[0], agent)]);
    let check: Uuid = store.add_task(project, "Check", "todo", None, Some("# Check"), Some(director)).unwrap().id.parse().unwrap();
    store.hand_out_check(project, director, check, false, false, "press", i64::MAX).unwrap();
    store.dispatched(check, checker, None, None).unwrap();
    store.to_review(check, None).unwrap();
    assert_eq!(waits_for(&store, project, agent).await, None, "nor does the check hold it as it runs");
    assert_eq!(waits_for(&store, project, theirs).await, None, "the owner wrote to it, so it stays");
    store.review_done(check).unwrap();
    assert_eq!((waits_for(&store, project, agent).await, waits_for(&store, project, checker).await), (None, None));
    assert_eq!(store.through_agents(project, true).unwrap().len(), 2, "both may go");
}

/// A Director's agent whose card is done, merged and looked at may go, with no check yet and with a question of its own
/// still open. Before the look its Card says that it waits for the Director. A question put to it that is open holds it,
/// and so does an answer to its own until it was told.
#[tokio::test]
async fn an_agent_whose_card_was_looked_at_may_go_with_a_question_of_its_own_open() {
    use unimatrix_protocol::rooms::MemberId;
    let (store, project, director, cards) = directed_board();
    store.hand_out(project, director, &[hand(cards[0])], "press", i64::MAX).unwrap();
    let agent = store.create_agent_card(project, "Agent", None, Some(director)).unwrap();
    store.dispatched(cards[0], agent, None, None).unwrap();
    store.set_worktree(cards[0], "/data/worktrees/coupons", "director/coupons").unwrap();
    let asks = |from: Uuid, to: Uuid| {
        let post = Uuid::new_v4();
        store.note_ask_card(post, from, Some(to)).unwrap();
        let seat = MemberId::new(Uuid::new_v4(), project).key();
        let db = store.db.lock().unwrap();
        db.execute(
            "INSERT INTO room_asks (post_id, asked, room_id, asker, chain, state, delivered, created_at) VALUES (?1, ?2, ?3, ?2, '[]', 'open', 1, 1)",
            params![post.to_string(), seat, Uuid::new_v4().to_string()],
        )
        .unwrap();
        post
    };
    let set = |post: Uuid, what: &str| {
        store.db.lock().unwrap().execute(&format!("UPDATE room_asks SET {what} WHERE post_id = ?1"), [post.to_string()]).unwrap();
    };
    let through = || store.through_agents(project, true).unwrap();
    let own = asks(agent, director);
    store.finished(cards[0], None).unwrap();
    store.merged(cards[0]).unwrap();
    assert_eq!(waits_for(&store, project, agent).await.as_deref(), Some("director"));
    assert!(through().is_empty(), "the Director has not looked yet");

    store.looked(cards[0]).unwrap();
    assert!(store.directed(cards[0]).unwrap().unwrap().covered_by.is_none(), "no check covers it yet");
    assert_eq!(through(), [(cards[0], agent)]);
    assert_eq!(waits_for(&store, project, agent).await, None);

    set(own, "state = 'answered'");
    assert!(through().is_empty(), "it was not told the answer yet");
    set(own, "reported = 1");
    assert_eq!(through(), [(cards[0], agent)]);
    let put = asks(director, agent);
    assert!(through().is_empty(), "the Director waits for its answer");
    set(put, "state = 'answered'");
    assert_eq!(through(), [(cards[0], agent)]);
}

/// The round's check: once the Director's cards are done and merged and nothing else of it waits, they are the round
/// to check, and a check card the Bridge Service hands out covers them, runs after everything and on the project's
/// program. One check at a time; a check card of the Director's alone covers nothing a check covers already; and a
/// check that never ran leaves its cards to the next.
#[test]
fn a_round_is_checked_once_its_cards_are_through() {
    let (store, project, director, cards) = directed_board();
    let batch = |task: Uuid| directing::HandOut { batch: Some(1), ..hand(task) };
    store.hand_out(project, director, &[batch(cards[0]), batch(cards[1])], "press", i64::MAX).unwrap();
    assert!(store.round_to_check(project, director).unwrap().is_empty(), "nothing is done yet");
    let agents: Vec<Uuid> = cards[..2].iter().map(|_| store.create_agent_card(project, "Agent", None, Some(director)).unwrap()).collect();
    for (number, task) in cards[..2].iter().enumerate() {
        store.dispatched(*task, agents[number], None, None).unwrap();
        store.set_worktree(*task, &format!("/data/worktrees/{task}"), &format!("director/{number}")).unwrap();
        store.to_review(*task, None).unwrap();
        store.review_done(*task).unwrap();
    }
    assert!(store.round_to_check(project, director).unwrap().is_empty(), "their branches wait to be merged");
    store.merged(cards[0]).unwrap();
    store.merged(cards[1]).unwrap();
    assert_eq!(store.round_to_check(project, director).unwrap().iter().map(|held| held.task).collect::<Vec<_>>(), cards[..2]);
    // The Bridge Service's check covers them and waits its turn after everything.
    let check: Uuid = store.add_task(project, "Check", "todo", None, Some("# Check"), Some(director)).unwrap().id.parse().unwrap();
    let held = store.hand_out_check(project, director, check, false, false, "press", i64::MAX).unwrap();
    assert!(held.check && held.bridge_brief && held.harness.is_none() && held.state == directing::WAITING && held.batch > 1, "{held:?}");
    assert_eq!(store.covered_by(check).unwrap().iter().map(|held| held.task).collect::<Vec<_>>(), cards[..2]);
    assert!(store.round_to_check(project, director).unwrap().is_empty(), "covered, and its check waits");
    assert_eq!(store.next_directed(project, now()).unwrap().0.iter().map(|held| held.task).collect::<Vec<_>>(), [check]);
    // One check at a time, and one of the Director's alone covers nothing a check covers already.
    let second: Uuid = store.add_task(project, "Check again", "todo", None, Some("# Check again"), Some(director)).unwrap().id.parse().unwrap();
    assert!(store.hand_out_check(project, director, second, false, false, "press", i64::MAX).unwrap_err().contains("one check at a time"));
    let own = directing::HandOut { check: true, ..hand(second) };
    assert!(store.hand_out(project, director, &[own], "press", i64::MAX).unwrap_err().contains("checks your cards already"));
    // Its brief, the Bridge Service's, is written again as it starts, and held to.
    store.rewrite_check(check, "Check: Coupons, Receipts", "# Check: Coupons, Receipts\n\n- Run the tests.").unwrap();
    assert_eq!(store.ready_directed(check).unwrap(), "# Check: Coupons, Receipts\n\n- Run the tests.");
    assert_eq!(store.task(check).unwrap().unwrap().title, "Check: Coupons, Receipts");
    // A check that never ran leaves its cards to the next.
    store.not_started(check, "It waited too long.").unwrap();
    assert!(store.directed(cards[0]).unwrap().unwrap().covered_by.is_none());
    assert_eq!(store.round_to_check(project, director).unwrap().len(), 2);
    // With nothing to cover, there is no check to add.
    let third: Uuid = store.add_task(project, "Check three", "todo", None, Some("# Check"), Some(director)).unwrap().id.parse().unwrap();
    store.hand_out_check(project, director, third, false, false, "press", i64::MAX).unwrap();
    let fourth: Uuid = store.add_task(project, "Check four", "todo", None, Some("# Check"), Some(director)).unwrap().id.parse().unwrap();
    store.db.lock().unwrap().execute("UPDATE directed SET state = 'done' WHERE task_id = ?1", [third.to_string()]).unwrap();
    assert!(store.hand_out_check(project, director, fourth, true, false, "press", i64::MAX).unwrap_err().contains("nothing to check"));
}

/// The check that starts by itself looks once more, as it takes its place, whether the round is through: a card handed out
/// since the round was read joins it, so the check is refused and nothing has changed, until that card is merged too.
#[test]
fn a_check_that_starts_by_itself_is_refused_once_more_was_handed_out() {
    let (store, project, director, cards) = directed_board();
    let agent = || store.create_agent_card(project, "Agent", None, Some(director)).unwrap();
    store.hand_out(project, director, &[hand(cards[0])], "press", i64::MAX).unwrap();
    run_through(&store, cards[0], agent());
    assert_eq!(store.round_to_check(project, director).unwrap().len(), 1, "the round is through");
    let check: Uuid = store.add_task(project, "Check", "todo", None, Some("# Check"), Some(director)).unwrap().id.parse().unwrap();
    let refused = |when: &str| {
        let why = store.hand_out_check(project, director, check, false, false, "press", i64::MAX).unwrap_err();
        assert!(why.contains("the round is not through"), "{when}: {why}");
        assert!(store.directed(check).unwrap().is_none() && store.task(check).unwrap().unwrap().lane == "todo", "{when}: the check took no place");
        assert!(store.directed(cards[0]).unwrap().unwrap().covered_by.is_none(), "{when}: the round still waits for its check");
    };
    // Before the check takes its place, the Director hands another card out.
    store.hand_out(project, director, &[hand(cards[1])], "press", i64::MAX).unwrap();
    refused("waiting");
    store.dispatched(cards[1], agent(), None, None).unwrap();
    store.set_worktree(cards[1], "/data/worktrees/receipts", "director/receipts").unwrap();
    refused("at work");
    store.to_review(cards[1], None).unwrap();
    refused("in review");
    store.review_done(cards[1]).unwrap();
    refused("not merged yet");
    store.merged(cards[1]).unwrap();
    store.hand_out_check(project, director, check, false, false, "press", i64::MAX).unwrap();
    assert_eq!(store.covered_by(check).unwrap().iter().map(|held| held.task).collect::<Vec<_>>(), cards[..2], "one check for both");
}

/// The check tool's card goes before the first batch none of whose cards has started, which moves back with those
/// after it; it covers the cards before it, also those still at work. It holds no batch back, neither while it waits or
/// runs nor with the owner, and has the next one work in a worktree. Only with wait does the next batch wait until it is
/// through.
#[test]
fn an_early_check_holds_a_batch_back_only_with_wait() {
    for wait in [false, true] {
        let (store, project, director, cards) = directed_board();
        let batch = |task: Uuid, batch: i64| directing::HandOut { batch: Some(batch), ..hand(task) };
        store.hand_out(project, director, &[batch(cards[0], 1), batch(cards[1], 2), batch(cards[2], 3)], "press", i64::MAX).unwrap();
        let agent = || store.create_agent_card(project, "Agent", None, Some(director)).unwrap();
        store.dispatched(cards[0], agent(), None, None).unwrap();
        let check: Uuid = store.add_task(project, "Check", "todo", None, Some("# Check"), Some(director)).unwrap().id.parse().unwrap();
        let held = store.hand_out_check(project, director, check, true, wait, "press", i64::MAX).unwrap();
        let place = |task: Uuid| store.directed(task).unwrap().unwrap().batch;
        assert_eq!((place(cards[0]), held.batch, place(cards[1]), place(cards[2])), (1, 2, 3, 4));
        assert_eq!(store.covered_by(check).unwrap().iter().map(|held| held.task).collect::<Vec<_>>(), [cards[0]], "the card at work, not those after it");
        assert!(starting(&store, project).is_empty(), "each waits for the card at work");
        store.finished(cards[0], None).unwrap();
        if wait {
            assert_eq!(starting(&store, project), [check], "the check before the next batch");
            store.dispatched(check, agent(), None, None).unwrap();
            assert!(starting(&store, project).is_empty(), "the next batch waits for the check");
            store.to_review(check, None).unwrap();
            store.review_done(check).unwrap();
            assert_eq!(starting(&store, project), [cards[1]]);
            continue;
        }
        assert_eq!(starting(&store, project), [cards[1], check], "both at once");
        store.dispatched(check, agent(), None, None).unwrap();
        assert_eq!(starting(&store, project), [cards[1]]);
        assert!(store.directed(cards[1]).unwrap().unwrap().side_by_side(), "the check has the folder");
        store.to_owner(check).unwrap();
        assert_eq!(starting(&store, project), [cards[1]]);
        assert!(!store.directed(cards[1]).unwrap().unwrap().side_by_side());
    }
}

/// A batch has started once one of its cards has, also when that one is merged already and the other still waits for a
/// place: the check tool's card goes after it and covers both.
#[test]
fn an_early_check_goes_after_a_batch_whose_started_card_is_merged() {
    let (store, project, director, cards) = directed_board();
    let batch = |task: Uuid, batch: i64| directing::HandOut { batch: Some(batch), ..hand(task) };
    store.hand_out(project, director, &[batch(cards[0], 1), batch(cards[1], 1), batch(cards[2], 2)], "press", i64::MAX).unwrap();
    starts_beside(&store, project, director, cards[0]);
    store.to_review(cards[0], None).unwrap();
    store.review_done(cards[0]).unwrap();
    store.merged(cards[0]).unwrap();
    assert_eq!(starting(&store, project), [cards[1]], "the other one still waits for its place");
    let check: Uuid = store.add_task(project, "Check", "todo", None, Some("# Check"), Some(director)).unwrap().id.parse().unwrap();
    let held = store.hand_out_check(project, director, check, true, false, "press", i64::MAX).unwrap();
    let place = |task: Uuid| store.directed(task).unwrap().unwrap().batch;
    assert_eq!((place(cards[0]), place(cards[1]), held.batch, place(cards[2])), (1, 1, 2, 3));
    assert_eq!(store.covered_by(check).unwrap().iter().map(|held| held.task).collect::<Vec<_>>(), cards[..2]);
}

/// A check card's verdict sends the cards behind its failures back to their own agents: each waits in Next to start
/// again with its agent, out of its worktree, on its next fix round, one batch at a time, and the check runs again
/// once they are done, told which were fixed. A card with no fix round left is the owner's. A card waiting to start
/// again is never given back to To do: moved by hand, out of Next or with the Director off, it is the owner's.
#[test]
fn a_check_sends_cards_back_to_their_agents_and_runs_again() {
    let (store, project, director, cards) = directed_board();
    store.hand_out(project, director, &[hand(cards[0]), hand(cards[1])], "press", i64::MAX).unwrap();
    let agents: Vec<Uuid> = cards.iter().map(|_| store.create_agent_card(project, "Agent", None, Some(director)).unwrap()).collect();
    run_through(&store, cards[0], agents[0]);
    store.set_worktree(cards[0], "/data/worktrees/a", "director/a").unwrap();
    store.merged(cards[0]).unwrap();
    run_through(&store, cards[1], agents[1]);
    store.record_work(cards[0], &["abc123 Add coupons".to_string()], &["cart.py".to_string()]).unwrap();
    store.record_work(cards[0], &["abc123 Add coupons".to_string(), "def456 Test coupons".to_string()], &["cart.py".to_string(), "test_cart.py".to_string()]).unwrap();
    let first = store.directed(cards[0]).unwrap().unwrap();
    assert_eq!((first.commit_lines(), first.file_list()), (vec!["abc123 Add coupons", "def456 Test coupons"], vec!["cart.py", "test_cart.py"]));
    let check = cards[2];
    store.hand_out(project, director, &[directing::HandOut { check: true, after: Some(cards[..2].to_vec()), ..hand(check) }], "press", i64::MAX).unwrap();
    run_through(&store, check, agents[2]);
    store.db.lock().unwrap().execute("UPDATE directed SET state = 'review' WHERE task_id = ?1", [check.to_string()]).unwrap();
    store.delete_task(cards[0], false).unwrap();
    let archived = store.task(cards[0]).unwrap().unwrap();
    assert!(store.send_back(cards[0], check, "Try again.", i64::MAX).is_err());
    let before = every_row(&store);
    assert!(store.send_back_all(check, &[(cards[1], "Fix totals."), (cards[0], "Try again.")], i64::MAX).is_err());
    assert_eq!(every_row(&store), before);
    let unchanged = store.directed(cards[0]).unwrap().unwrap();
    assert_eq!(unchanged.state, "done");
    assert_eq!(unchanged.covered_by, Some(check.to_string()));
    assert_eq!(unchanged.check_fixes_left, 3);
    assert_eq!((unchanged.fixes_left, unchanged.worktree, unchanged.branch), (first.fixes_left, first.worktree, first.branch));
    assert_eq!(store.task(cards[0]).unwrap().unwrap(), archived);
    store.restore_task(cards[0]).unwrap();
    // The first goes back: out of its worktree, in Next, on fix round 1.
    assert_eq!(store.send_back(cards[0], check, "Refuse a negative coupon.", i64::MAX).unwrap(), Some(2));
    let back = store.directed(cards[0]).unwrap().unwrap();
    assert!(back.rerun() && back.worktree.is_none() && back.fix_text.as_deref() == Some("Refuse a negative coupon.") && back.check_fix == Some(check), "{back:?}");
    assert_eq!(store.task(cards[0]).unwrap().unwrap().lane, "next");
    assert!(store.run_again(check, i64::MAX).unwrap());
    assert_eq!(store.through_agents(project, false).unwrap(), [(cards[1], agents[1])], "the other was looked at");
    assert!(store.directed(check).unwrap().unwrap().rerun());
    assert!(store.move_to_batch(cards[0], 9).unwrap_err().contains("beside the batches"));
    // It starts again first, with its agent; the check waits for it.
    assert_eq!(store.next_directed(project, now()).unwrap().0.iter().map(|held| held.task).collect::<Vec<_>>(), [cards[0]]);
    store.dispatched(cards[0], agents[0], None, None).unwrap();
    assert!(store.directed(cards[0]).unwrap().unwrap().fix_text.is_none(), "its agent has it");
    store.to_review(cards[0], None).unwrap();
    assert_eq!(store.fix_round(cards[0]).unwrap(), Some(2));
    let reviewed = store.directed(cards[0]).unwrap().unwrap();
    assert_eq!(reviewed.check_fix, Some(check));
    assert_eq!(reviewed.fix_label(), "fix round 1 of 2");
    assert_eq!((reviewed.round(), reviewed.check_fixes_left), (3, 2));
    assert!(store.next_directed(project, now()).unwrap().0.is_empty());
    store.to_review(cards[0], None).unwrap();
    store.review_done(cards[0]).unwrap();
    assert_eq!(store.next_directed(project, now()).unwrap().0.iter().map(|held| held.task).collect::<Vec<_>>(), [check]);
    assert_eq!(store.take_check_fixes(check).unwrap().iter().map(|held| held.task).collect::<Vec<_>>(), [cards[0]]);
    assert!(store.take_check_fixes(check).unwrap().is_empty(), "told once");
    assert!(store.send_back(cards[0], check, "Stale.", i64::MAX).is_err());
    store.dispatched(check, agents[2], None, None).unwrap();
    store.to_review(check, None).unwrap();
    // Out of check fix rounds, a card is the owner's.
    store.db.lock().unwrap().execute("UPDATE directed SET check_fixes_left = 0 WHERE task_id = ?1", [cards[1].to_string()]).unwrap();
    assert_eq!(store.send_back(cards[1], check, "Again.", i64::MAX).unwrap(), None);
    assert_eq!(store.directed(cards[1]).unwrap().unwrap().state, directing::OWNERS);
    assert!(store.task(cards[1]).unwrap().unwrap().problem.unwrap_or_default().contains("fix rounds"));
    // A card waiting to start again, moved by hand, is the owner's, as it is with the Director off.
    store.db.lock().unwrap().execute("UPDATE directed SET state = 'done' WHERE task_id = ?1", [cards[0].to_string()]).unwrap();
    assert_eq!(store.send_back(cards[0], check, "Once more.", i64::MAX).unwrap(), Some(3));
    store.run_again(check, i64::MAX).unwrap();
    store.change_task(cards[0], TaskChange { lane: Some("todo".into()), ..Default::default() }).unwrap();
    assert_eq!(store.directed(cards[0]).unwrap().unwrap().state, directing::OWNERS, "never forgotten");
    store.stop_directing(project).unwrap();
    assert_eq!(store.directed(check).unwrap().unwrap().state, directing::OWNERS, "a check waiting to run again is the owner's");
}

/// A merged card its check sends back keeps the note that it ran in a worktree. Given a worktree anew, nothing takes it
/// for merged any more: neither worktree nor branch is to be removed while its agent works there, its branch is to be
/// merged once its fix is done, and the check runs again only after that.
#[test]
fn a_card_sent_back_into_a_worktree_is_merged_again_and_not_removed_before() {
    let (store, project, director, cards) = directed_board();
    let batch = |task: Uuid| directing::HandOut { batch: Some(1), ..hand(task) };
    store.hand_out(project, director, &[batch(cards[0]), batch(cards[1])], "press", i64::MAX).unwrap();
    let agents: Vec<Uuid> = cards[..2].iter().map(|task| starts_beside(&store, project, director, *task)).collect();
    for task in &cards[..2] {
        store.to_review(*task, None).unwrap();
        store.review_done(*task).unwrap();
    }
    for task in &cards[..2] {
        store.merged(*task).unwrap();
        store.cleaned(*task).unwrap();
    }
    let check = cards[2];
    store.hand_out(project, director, &[directing::HandOut { check: true, ..hand(check) }], "press", i64::MAX).unwrap();
    let checker = store.create_agent_card(project, "Agent", None, Some(director)).unwrap();
    store.dispatched(check, checker, None, None).unwrap();
    store.to_review(check, None).unwrap();
    store.send_back(cards[0], check, "Refuse a negative coupon.", i64::MAX).unwrap();
    store.run_again(check, i64::MAX).unwrap();
    let held = || store.directed(cards[0]).unwrap().unwrap();
    assert!(held().rerun() && held().merge.as_deref() == Some(directing::MERGED) && held().worktree.is_none(), "{:?}", held());
    assert_eq!(starting(&store, project), [cards[0]]);

    // It starts again in a worktree made anew, which is its agent's until the fix is merged.
    let to_clean = || store.to_clean(project).unwrap().iter().map(|held| held.task).collect::<Vec<_>>();
    store.ready_directed(cards[0]).unwrap();
    store.set_worktree(cards[0], "/data/worktrees/coupons", "director/coupons").unwrap();
    assert!(held().merge.is_none() && held().merge_head.is_none() && to_clean().is_empty(), "{:?}", held());
    store.dispatched(cards[0], agents[0], Some("aaaaaaa"), Some("bbbbbbb")).unwrap();
    assert_eq!(held().work_folder("/shop"), "/data/worktrees/coupons");
    store.to_review(cards[0], None).unwrap();
    assert!(to_clean().is_empty() && store.fixes_to_merge(project).unwrap().is_empty(), "still in review");
    store.review_done(cards[0]).unwrap();
    assert!(to_clean().is_empty(), "its fix is not merged yet");
    assert_eq!(store.fixes_to_merge(project).unwrap().iter().map(|held| held.task).collect::<Vec<_>>(), [cards[0]]);
    assert!(starting(&store, project).is_empty(), "the check waits for the merge");
    store.merged(cards[0]).unwrap();
    assert_eq!(to_clean(), [cards[0]]);
    assert_eq!(starting(&store, project), [check]);
}

/// A merge that waits keeps every file it waits for, a line each, with spaces and umlauts as they are. A conflict keeps
/// a commit, which is no file, and once the branch is merged nothing is kept.
#[test]
fn a_merge_that_waits_keeps_each_file_it_waits_for() {
    let (store, project, director, cards) = directed_board();
    store.hand_out(project, director, &[hand(cards[0])], "press", i64::MAX).unwrap();
    starts_beside(&store, project, director, cards[0]);
    store.to_review(cards[0], None).unwrap();
    store.review_done(cards[0]).unwrap();
    let held = || store.directed(cards[0]).unwrap().unwrap();
    assert!(held().waits_for().is_empty());
    let files = ["cart.txt", "gift cards/Grüße an alle.txt"];
    store.merge_stopped(cards[0], directing::MERGE_WAITS, Some(&files.join("\n")), "Its merge waits for cart.txt.").unwrap();
    assert_eq!(held().waits_for(), files);
    assert_eq!(store.task(cards[0]).unwrap().unwrap().problem.as_deref(), Some("Its merge waits for cart.txt."));
    assert!(starting(&store, project).is_empty() && store.to_merge(project).unwrap().len() == 1, "it is still to be merged");
    store.merge_stopped(cards[0], directing::MERGE_WAITS, None, "Git would not move on.").unwrap();
    assert!(held().merge.as_deref() == Some(directing::MERGE_WAITS) && held().waits_for().is_empty());
    store.merge_stopped(cards[0], directing::CONFLICT, Some("abc1234"), "It collided.").unwrap();
    assert!(held().merge_head.as_deref() == Some("abc1234") && held().waits_for().is_empty());
    store.merged(cards[0]).unwrap();
    assert!(held().merge_head.is_none() && store.task(cards[0]).unwrap().unwrap().problem.is_none());
}

/// A check card others wait for that is with the owner holds back what comes after it until they put it in Done.
#[test]
fn a_check_with_the_owner_holds_what_waits_for_it() {
    let (store, project, director, cards) = directed_board();
    store.hand_out(project, director, &[hand(cards[0]), hand(cards[2])], "press", i64::MAX).unwrap();
    let agents: Vec<Uuid> = cards.iter().map(|_| store.create_agent_card(project, "Agent", None, Some(director)).unwrap()).collect();
    run_through(&store, cards[0], agents[0]);
    store.hand_out_check(project, director, cards[1], true, true, "press", i64::MAX).unwrap();
    store.dispatched(cards[1], agents[1], None, None).unwrap();
    store.to_review(cards[1], None).unwrap();
    store.to_owner(cards[1]).unwrap();
    assert!(store.next_directed(project, now()).unwrap().0.is_empty(), "held back by the check with the owner");
    assert_eq!(store.task(cards[2]).unwrap().unwrap().batch, Some(2));
    assert_eq!(store.batch_place(cards[2]).unwrap(), Some((2, 2)));
    assert_eq!(store.through_agents(project, true).unwrap(), [(cards[0], agents[0])], "the check holds no agent of a card looked at");
    store.change_task(cards[1], TaskChange { lane: Some("done".into()), ..Default::default() }).unwrap();
    assert_eq!(store.next_directed(project, now()).unwrap().0.iter().map(|held| held.task).collect::<Vec<_>>(), [cards[2]]);
    assert_eq!(store.directed(cards[1]).unwrap().unwrap().state, "done");
    assert_eq!(store.through_agents(project, true).unwrap().len(), 2);
}

#[test]
fn review_and_conflict_share_two_fixes_in_either_order_with_check_fixes() {
    for review_first in [true, false] {
        let (store, project, director, ids) = directed_board();
        let (task, check) = (ids[0], ids[1]);
        store.hand_out(project, director, &[hand(task), directing::HandOut { check: true, ..hand(check) }], "press", i64::MAX).unwrap();
        let agent = store.create_agent_card(project, "Cart", None, Some(director)).unwrap();
        let checker = store.create_agent_card(project, "Check", None, Some(director)).unwrap();
        let finish = |review: bool| {
            store.dispatched(task, agent, None, None).unwrap();
            store.to_review(task, None).unwrap();
            if review {
                assert_eq!(store.fix_round(task).unwrap(), Some(2));
                store.set_worktree(task, "/work/cart", "work/cart").unwrap();
                store.to_review(task, None).unwrap();
            }
            store.review_done(task).unwrap();
            if review {
                store.merge_stopped(task, directing::CONFLICT, Some("base"), "Collision").unwrap();
                assert_eq!(store.conflict_fix(task).unwrap(), Some(3));
                assert_eq!(store.directed(task).unwrap().unwrap().fix_label(), "fix round 2 of 2");
                store.to_review(task, None).unwrap();
                assert_eq!(store.fix_round(task).unwrap(), None);
                store.review_done(task).unwrap();
                store.merged(task).unwrap();
            }
        };
        finish(review_first);
        for n in 1..=4 {
            store.dispatched(check, checker, None, None).unwrap();
            store.to_review(check, None).unwrap();
            let verdict = store.check_verdict(check, &[(task, "Fix the total.")], i64::MAX).unwrap();
            if n == 4 {
                assert_eq!(verdict, [None]);
                break;
            }
            assert_eq!(verdict, [Some(n + 1)]);
            assert_eq!(store.directed(task).unwrap().unwrap().fix_label(), format!("check fix round {n} of 3"));
            assert!(store.check_verdict(check, &[(task, "Stale.")], i64::MAX).is_err());
            finish(!review_first && n == 3);
            assert_eq!(store.take_check_fixes(check).unwrap().len(), 1);
        }
        let held = store.directed(task).unwrap().unwrap();
        assert_eq!((held.fixes_left, held.check_fixes_left, held.round()), (0, 0, 6));
        assert_eq!(held.state, "owner");
        assert_eq!(store.directed(check).unwrap().unwrap().state, "owner");
    }
}

#[test]
fn an_old_parked_check_stays_visible_until_archived() {
    let (store, project, director, ids) = directed_board();
    let gate = ids[0];
    store.hand_out(project, director, &[directing::HandOut { check: true, ..hand(gate) }], "press", i64::MAX).unwrap();
    let checker = store.create_agent_card(project, "Check", None, Some(director)).unwrap();
    store.dispatched(gate, checker, None, None).unwrap();
    store.to_owner(gate).unwrap();
    store.change_task(gate, TaskChange { lane: Some("todo".into()), ..Default::default() }).unwrap();
    for n in 0..12 {
        let id = store.add_task(project, &format!("Later {n}"), "todo", None, Some("Test the cart."), None).unwrap().id.parse().unwrap();
        store.hand_out(project, director, &[hand(id)], "press", i64::MAX).unwrap();
        store.db.lock().unwrap().execute("UPDATE directed SET state = 'owner' WHERE task_id = ?1", [id.to_string()]).unwrap();
    }
    store.db.lock().unwrap().execute("UPDATE directed SET updated_at = 1 WHERE task_id = ?1", [gate.to_string()]).unwrap();
    assert_eq!(store.directed_of(project).unwrap().iter().filter(|c| c.task == gate).count(), 1);
    store.delete_task(gate, false).unwrap();
    assert!(store.directed_of(project).unwrap().iter().all(|c| c.task != gate));
    assert_eq!(store.through_agents(project, true).unwrap(), [(gate, checker)]);
    store.restore_task(gate).unwrap();
    assert_eq!(store.directed(gate).unwrap().unwrap().state, "done");
}

#[test]
fn only_one_explicitly_independent_card_can_run_past_a_parked_check() {
    for close_early in [false, true] {
        let (store, project, director, ids) = directed_board();
        let (gate, later, free) = (ids[0], ids[1], ids[2]);
        let agent = || store.create_agent_card(project, "Agent", None, Some(director)).unwrap();
        store.hand_out(project, director, &[directing::HandOut { check: true, ..hand(gate) }, hand(later),
            directing::HandOut { folder: Some("/other".into()), ..hand(free) }], "press", i64::MAX).unwrap();
        assert!(store.release_independent(project, director, free, gate).unwrap_err().to_string().contains("No check holds it back"));
        store.db.lock().unwrap().execute("UPDATE directed SET barrier = 1 WHERE task_id = ?1", [gate.to_string()]).unwrap();
        let release = |task| store.release_independent(project, director, task, gate);
        let batch = |task| store.directed(task).unwrap().unwrap().batch;
        store.dispatched(gate, agent(), None, None).unwrap();
        assert!(release(free).is_err());
        store.to_owner(gate).unwrap();
        assert!(starting(&store, project).is_empty());
        let before = (batch(later), batch(free));
        assert!(store.release_independent(Uuid::new_v4(), director, free, gate).is_err());
        assert!(store.release_independent(project, Uuid::new_v4(), free, gate).is_err());
        assert!(store.release_independent(project, director, free, later).is_err());
        for dirty in ["covered_by = 'before'", "agent_card = task_id", "quota_hold = 'low'", "worktree = 'held'", "expires_at = 0"] {
            store.db.lock().unwrap().execute(&format!("UPDATE directed SET {dirty} WHERE task_id = ?1"), [free.to_string()]).unwrap();
            assert!(release(free).is_err());
            store.db.lock().unwrap().execute("UPDATE directed SET covered_by = NULL, agent_card = NULL, quota_hold = NULL, worktree = NULL, expires_at = ?1 WHERE task_id = ?2", params![i64::MAX, free.to_string()]).unwrap();
        }
        store.db.lock().unwrap().execute("UPDATE directed SET is_check = 1 WHERE task_id = ?1", [later.to_string()]).unwrap();
        assert!(release(free).is_err());
        store.db.lock().unwrap().execute("UPDATE directed SET is_check = 0 WHERE task_id = ?1", [later.to_string()]).unwrap();
        assert_eq!((batch(later), batch(free)), before);
        release(free).unwrap();
        directing::create_table(&store.db.lock().unwrap()).unwrap();
        assert_eq!(batch(free), batch(gate) + 1);
        assert_eq!(batch(later), before.0 + 1);
        assert_eq!(store.batch_place(free).unwrap(), Some((2, 3)));
        assert_eq!(store.task(later).unwrap().unwrap().batch, Some(3));
        assert_eq!(starting(&store, project), [free]);
        assert_eq!(store.next_up(project).unwrap()[0].task, free);
        assert!(store.ready_directed(later).is_err());
        assert!(store.ready_directed(free).is_ok());
        assert!(release(later).is_err());
        assert!(store.move_to_batch(free, 3).is_err());
        assert!(store.move_to_batch(later, 2).is_err());
        store.dispatched(free, agent(), None, None).unwrap();
        let close = || store.change_task(gate, TaskChange { lane: Some("done".into()), ..Default::default() }).unwrap();
        if close_early { close(); }
        assert!(starting(&store, project).is_empty());
        store.set_worktree(free, "/work/free", "work/free").unwrap();
        store.to_review(free, None).unwrap();
        store.review_done(free).unwrap();
        assert_eq!(store.to_merge(project).unwrap()[0].task, free);
        store.merged(free).unwrap();
        if !close_early {
            assert!(starting(&store, project).is_empty());
            assert!(store.round_to_check(project, director).unwrap().is_empty());
            close();
        }
        assert!(store.directed(free).unwrap().unwrap().independent_of.is_none());
        assert_eq!(starting(&store, project), [later]);
        run_through(&store, later, agent());
        assert!(store.covered_by(gate).unwrap().is_empty());
        let check = store.add_task(project, "Check", "todo", None, Some("Run checks."), None).unwrap().id.parse().unwrap();
        store.hand_out_check(project, director, check, false, false, "press", i64::MAX).unwrap();
        assert_eq!(store.covered_by(check).unwrap().iter().filter(|c| c.task == free).count(), 1);
    }
}

#[test]
fn manual_closure_preserves_unmerged_work_and_forgets_only_unstarted_grants() {
    let (store, project, director, ids) = directed_board();
    store.hand_out(project, director, &[hand(ids[0]), hand(ids[1]), hand(ids[2])], "press", i64::MAX).unwrap();
    let agent = store.create_agent_card(project, "Agent", None, Some(director)).unwrap();
    store.dispatched(ids[0], agent, None, None).unwrap();
    store.set_worktree(ids[0], "/work/cart", "work/cart").unwrap();
    store.to_owner(ids[0]).unwrap();
    assert!(store.delete_task(ids[0], false).is_err());
    let done = store.change_task(ids[0], TaskChange { lane: Some("done".into()), ..Default::default() }).unwrap();
    assert_eq!(done.directed.as_deref(), Some("done"));
    let held = store.directed(ids[0]).unwrap().unwrap();
    assert_eq!(held.state, "closed");
    assert_eq!(held.branch.as_deref(), Some("work/cart"));
    assert_eq!(held.covered_by.as_deref(), Some(directing::COVERED_BEFORE));
    assert!(store.to_merge(project).unwrap().is_empty());
    assert!(store.to_clean(project).unwrap().is_empty());
    assert!(store.through_agents(project, false).unwrap().is_empty());
    store.delete_task(ids[1], false).unwrap();
    store.restore_task(ids[1]).unwrap();
    assert!(store.directed(ids[1]).unwrap().is_none());
    store.change_task(ids[2], TaskChange { lane: Some("done".into()), ..Default::default() }).unwrap();
    assert!(store.directed(ids[2]).unwrap().is_none());
    assert!(store.round_to_check(project, director).unwrap().is_empty());
}

#[test]
fn old_outstanding_fix_is_counted_once_and_stale_handoffs_are_repaired() {
    let (store, project, director, ids) = directed_board();
    store.hand_out(project, director, &[hand(ids[0]), hand(ids[1]), hand(ids[2])], "press", i64::MAX).unwrap();
    let path = std::env::temp_dir().join(format!("{}.db", Uuid::new_v4()));
    {
        let db = store.db.lock().unwrap();
        db.execute_batch("ALTER TABLE directed DROP COLUMN check_fixes_left;
            ALTER TABLE directed DROP COLUMN independent_of;
            ALTER TABLE directed DROP COLUMN last_fix_from_check;
            UPDATE directed SET state = 'owner', fixes_left = 1, quota_hold = 'low', quota_fix = 'again', fix_text = 'fix';").unwrap();
        db.execute("UPDATE directed SET check_fix = ?1 WHERE task_id = ?2", params![ids[1].to_string(), ids[0].to_string()]).unwrap();
        db.execute("UPDATE tasks SET lane = 'done' WHERE id = ?1", [ids[1].to_string()]).unwrap();
        db.execute("UPDATE tasks SET archived_at = 1 WHERE id = ?1", [ids[2].to_string()]).unwrap();
        db.execute("VACUUM INTO ?1", [path.to_str().unwrap()]).unwrap();
    }
    drop(CardStore::open(path.to_str().unwrap()).unwrap());
    let store = CardStore::open(path.to_str().unwrap()).unwrap();
    let parked = store.directed(ids[0]).unwrap().unwrap();
    assert_eq!((parked.state.as_str(), parked.fixes_left, parked.check_fixes_left), ("owner", 1, 2));
    assert!(parked.last_fix_from_check);
    for id in &ids[1..] {
        let held = store.directed(*id).unwrap().unwrap();
        assert_eq!(held.state, "done");
        assert!(held.fix_text.is_none() && held.quota_hold.is_none() && held.quota_fix.is_none());
        assert_eq!(held.check_fixes_left, 3);
    }
    assert!(store.directed_of(project).unwrap().iter().all(|c| c.task != ids[2]));
    assert!(store.round_to_check(project, director).unwrap().is_empty());
    drop(store);
    std::fs::remove_file(path).unwrap();
}

/// On upgrade, the cards that ended before a check noted which cards it covers count as covered, so no check starts
/// for old work; a card still under way is not.
#[test]
fn ended_cards_count_as_covered_on_upgrade() {
    let (store, project, director, cards) = directed_board();
    store.hand_out(project, director, &[hand(cards[0]), hand(cards[1])], "press", i64::MAX).unwrap();
    let agent = store.create_agent_card(project, "Agent", None, Some(director)).unwrap();
    run_through(&store, cards[0], agent);
    {
        let db = store.db.lock().unwrap();
        db.execute_batch("ALTER TABLE directed DROP COLUMN covered_by").unwrap();
        directing::create_table(&db).unwrap();
    }
    assert_eq!(store.directed(cards[0]).unwrap().unwrap().covered_by.as_deref(), Some(directing::COVERED_BEFORE));
    assert!(store.directed(cards[1]).unwrap().unwrap().covered_by.is_none());
    assert!(store.round_to_check(project, director).unwrap().is_empty());
}

/// Batches: the cards of one start side by side, at most four at once, and the next batch waits until each card of
/// this one is done or the owner's and the branches of those done are merged. A later hand-out's batches run after
/// those handed out before, and the board says where each waiting card stands.
#[test]
fn a_batch_runs_side_by_side_and_the_next_waits_for_its_merge() {
    let (store, project, director, mut cards) = directed_board();
    for title in ["Gifts", "Stamps", "Totals"] {
        cards.push(store.add_task(project, title, "todo", None, Some(&format!("Add {title} to the cart.")), None).unwrap().id.parse().unwrap());
    }
    let batch = |task: Uuid, batch: i64| directing::HandOut { batch: Some(batch), ..hand(task) };
    // Every card gets a batch or none does, and a check card is a batch of its own.
    assert!(store.hand_out(project, director, &[batch(cards[0], 1), hand(cards[1])], "press", i64::MAX).unwrap_err().contains("every card a batch, or none"));
    let check = directing::HandOut { check: true, ..batch(cards[1], 1) };
    assert!(store.hand_out(project, director, &[batch(cards[0], 1), check], "press", i64::MAX).unwrap_err().contains("batch of its own"));
    assert!(store.hand_out(project, director, &[batch(cards[0], 0)], "press", i64::MAX).unwrap_err().contains("from 1"));
    // Five cards in batch 1, numbered 5 in this hand-out, and one in batch 2.
    let handed = [batch(cards[0], 5), batch(cards[1], 5), batch(cards[2], 5), batch(cards[3], 5), batch(cards[4], 5), batch(cards[5], 9)];
    store.hand_out(project, director, &handed, "press", i64::MAX).unwrap();
    let place = |task: Uuid| store.task(task).unwrap().unwrap().batch;
    assert_eq!((place(cards[0]), place(cards[5])), (Some(1), Some(2)));
    assert_eq!(store.batch_place(cards[5]).unwrap(), Some((2, 2)));
    assert!(store.directed(cards[0]).unwrap().unwrap().side_by_side() && store.directed(cards[0]).unwrap().unwrap().batch_size == 5);

    // Four start at once; the fifth waits for a free place.
    assert_eq!(directing::SIDE_BY_SIDE, 4);
    let (next, _) = store.next_directed(project, now()).unwrap();
    assert_eq!(next.iter().map(|next| next.task).collect::<Vec<_>>(), cards[..4]);
    let agents: Vec<Uuid> = cards[..5].iter().map(|_| store.create_agent_card(project, "Agent", None, Some(director)).unwrap()).collect();
    for (number, task) in cards[..4].iter().enumerate() {
        store.dispatched(*task, agents[number], None, None).unwrap();
        store.set_worktree(*task, &format!("/data/worktrees/{task}"), &format!("director/{number}")).unwrap();
    }
    assert!(store.next_directed(project, now()).unwrap().0.is_empty(), "four at most");
    assert!(store.ready_directed(cards[4]).unwrap_err().contains("waits for its turn"), "nor does it start out of turn");
    assert_eq!(store.directed(cards[1]).unwrap().unwrap().work_folder("/shop"), format!("/data/worktrees/{}", cards[1]));
    store.to_review(cards[0], None).unwrap();
    store.review_done(cards[0]).unwrap();
    assert_eq!(store.next_directed(project, now()).unwrap().0.iter().map(|next| next.task).collect::<Vec<_>>(), [cards[4]], "a free place, while the other three work");
    let merging = || store.to_merge(project).unwrap().iter().map(|held| held.task).collect::<Vec<_>>();
    assert_eq!(merging(), [cards[0]], "a card is merged once it is done, while the others work");
    store.dispatched(cards[4], agents[4], None, None).unwrap();
    store.set_worktree(cards[4], "/data/worktrees/stamps", "director/4").unwrap();

    // Every card done or the owner's: the next batch starts once the done ones are merged.
    for task in &cards[1..4] {
        store.to_review(*task, None).unwrap();
        store.review_done(*task).unwrap();
    }
    assert_eq!(merging(), cards[..4], "the done ones, while the fifth is still at work");
    store.step_in(agents[4]).unwrap();
    assert!(store.next_directed(project, now()).unwrap().0.is_empty(), "batch 2 waits for the merge");
    assert_eq!(merging(), cards[..4], "in the order handed out, without the owner's");
    assert!(store.directing_projects().unwrap().contains(&project), "a batch to merge keeps its project in view");
    store.merge_stopped(cards[1], directing::CONFLICT, Some("abc1234"), "Its branch collides with Coupons.").unwrap();
    assert_eq!(store.task(cards[1]).unwrap().unwrap().problem.as_deref(), Some("Its branch collides with Coupons."), "the board shows why");
    store.merged(cards[0]).unwrap();
    assert!(store.next_directed(project, now()).unwrap().0.is_empty(), "a conflict holds up the next batch");
    // Resolved in its worktree, its card is at work again on a fix round, and in In progress.
    assert_eq!(store.conflict_fix(cards[1]).unwrap(), Some(2));
    let task = store.task(cards[1]).unwrap().unwrap();
    assert_eq!((task.lane.as_str(), task.directed.as_deref()), ("in_progress", Some("working")));
    assert!(store.task(cards[1]).unwrap().unwrap().problem.is_none());
    store.to_review(cards[1], None).unwrap();
    store.review_done(cards[1]).unwrap();
    for task in &cards[1..4] {
        store.merged(*task).unwrap();
    }
    assert_eq!(store.next_directed(project, now()).unwrap().0.iter().map(|next| next.task).collect::<Vec<_>>(), [cards[5]]);
    assert_eq!(store.to_clean(project).unwrap().len(), 4, "their worktrees and branches are still to remove");
    store.cleaned(cards[0]).unwrap();
    assert_eq!(store.to_clean(project).unwrap().len(), 3);
    // A card alone in its batch runs in its folder.
    assert!(!store.directed(cards[5]).unwrap().unwrap().side_by_side());
    assert_eq!(store.directed(cards[5]).unwrap().unwrap().work_folder("/shop"), "/shop");
}

/// As many cards of a batch start side by side as the owner set, each also as it is dispatched. A lower number stops none
/// of those at work, and starts none while more than that are.
#[test]
fn as_many_cards_start_side_by_side_as_the_owner_set() {
    let (store, project, director, mut cards) = directed_board();
    for title in ["Gifts", "Stamps", "Totals", "Returns"] {
        cards.push(store.add_task(project, title, "todo", None, Some(&format!("Add {title} to the cart.")), None).unwrap().id.parse().unwrap());
    }
    let handed: Vec<_> = cards.iter().map(|task| directing::HandOut { batch: Some(1), ..hand(*task) }).collect();
    store.hand_out(project, director, &handed, "press", i64::MAX).unwrap();
    store.set_cards_at_once(6);
    assert_eq!(starting(&store, project), cards[..6]);
    for task in &cards[..6] {
        starts_beside(&store, project, director, *task);
    }
    assert!(starting(&store, project).is_empty(), "six at most");
    store.set_cards_at_once(2);
    for task in &cards[..3] {
        store.to_review(*task, None).unwrap();
        store.review_done(*task).unwrap();
    }
    assert!(starting(&store, project).is_empty(), "three are still at work");
}

/// Starts a card of a batch in a worktree of its own, as the Bridge Service does, and returns its agent.
fn starts_beside(store: &CardStore, project: Uuid, director: Uuid, task: Uuid) -> Uuid {
    let agent = store.create_agent_card(project, "Agent", None, Some(director)).unwrap();
    store.ready_directed(task).unwrap();
    store.set_worktree(task, &format!("/data/worktrees/{task}"), &format!("director/{task}")).unwrap();
    store.dispatched(task, agent, Some("aaaaaaa"), Some("bbbbbbb")).unwrap();
    agent
}

/// The cards that would start now.
fn starting(store: &CardStore, project: Uuid) -> Vec<Uuid> {
    store.next_directed(project, now()).unwrap().0.iter().map(|next| next.task).collect()
}

/// A waiting card joins a batch whose cards run in worktrees of their own, also once some of them are done or merged,
/// and takes the free place. While every card of the batch is done, none joins it.
#[test]
fn a_waiting_card_joins_a_batch_under_way_until_its_work_is_through() {
    let (store, project, director, mut cards) = directed_board();
    cards.push(store.add_task(project, "Gifts", "todo", None, Some("Add Gifts to the cart."), None).unwrap().id.parse().unwrap());
    let batch = |task: Uuid, batch: i64| directing::HandOut { batch: Some(batch), ..hand(task) };
    store.hand_out(project, director, &[batch(cards[0], 1), batch(cards[1], 1), batch(cards[2], 2), batch(cards[3], 3)], "press", i64::MAX).unwrap();
    for task in &cards[..2] {
        starts_beside(&store, project, director, *task);
    }
    store.to_review(cards[0], None).unwrap();
    store.review_done(cards[0]).unwrap();
    assert!(starting(&store, project).is_empty(), "the next batch waits");
    // One done and one at work: the third joins them and may start at once, in a worktree of its own.
    assert!(store.move_to_batch(cards[2], 1).unwrap().contains("batch 1"));
    assert_eq!(starting(&store, project), [cards[2]]);
    assert!(store.directed(cards[2]).unwrap().unwrap().side_by_side());
    starts_beside(&store, project, director, cards[2]);
    assert_eq!(store.to_merge(project).unwrap().iter().map(|held| held.task).collect::<Vec<_>>(), [cards[0]], "the done one is merged while two work");

    // Every card of it done, its work only waits to be merged.
    for task in &cards[1..3] {
        store.to_review(*task, None).unwrap();
        store.review_done(*task).unwrap();
    }
    assert!(store.move_to_batch(cards[3], 1).unwrap_err().contains("waits to be merged"));
    // Nor does a card join while a merge stopped and nothing of the batch is at work.
    for how in [directing::CONFLICT, directing::MERGE_WAITS] {
        store.merge_stopped(cards[1], how, Some("abc1234"), "It stopped.").unwrap();
        assert!(store.move_to_batch(cards[3], 1).unwrap_err().contains("waits to be merged"), "{how}");
    }
    assert_eq!(store.directed(cards[3]).unwrap().unwrap().batch_size, 1, "it stays where it was");
    // One of them at work on its conflict again, a card joins, though another is merged already.
    store.merge_stopped(cards[1], directing::CONFLICT, Some("abc1234"), "It stopped.").unwrap();
    store.merged(cards[0]).unwrap();
    store.conflict_fix(cards[1]).unwrap();
    assert!(store.move_to_batch(cards[3], 1).unwrap().contains("batch 1"));
    assert_eq!(store.directed(cards[3]).unwrap().unwrap().batch_size, 4, "it joined the other three");
}

/// No card joins a batch whose agent works in the repository's folder itself, and a card a check sent back is in none.
#[test]
fn no_card_joins_a_batch_at_work_in_the_folder_itself() {
    let (store, project, director, cards) = directed_board();
    store.hand_out(project, director, &[hand(cards[0]), hand(cards[1])], "press", i64::MAX).unwrap();
    let agent = store.create_agent_card(project, "Agent", None, Some(director)).unwrap();
    store.dispatched(cards[0], agent, Some("aaaaaaa"), Some("bbbbbbb")).unwrap();
    assert!(store.move_to_batch(cards[1], 1).unwrap_err().contains("folder itself"), "at work");
    store.to_review(cards[0], None).unwrap();
    assert!(store.move_to_batch(cards[1], 1).unwrap_err().contains("folder itself"), "in review");
    assert!(!store.directed(cards[0]).unwrap().unwrap().side_by_side(), "it still runs alone");
    store.review_done(cards[0]).unwrap();

    // Sent back by its check, it waits to start again there. The card behind the check stays behind it.
    let check = store.hand_out_check(project, director, cards[2], true, false, "press", i64::MAX).unwrap();
    let checker = store.create_agent_card(project, "Agent", None, Some(director)).unwrap();
    store.dispatched(check.task, checker, None, None).unwrap();
    store.to_review(check.task, None).unwrap();
    store.send_back(cards[0], check.task, "Refuse a negative coupon.", i64::MAX).unwrap();
    store.run_again(check.task, i64::MAX).unwrap();
    assert!(store.move_to_batch(cards[1], 1).unwrap_err().contains("check card"));
    assert_eq!((store.batch_place(cards[0]).unwrap(), store.batch_place(cards[1]).unwrap()), (None, Some((2, 2))));
}

/// A check covers the cards that run before it, so no card moves past one, either way, and a check card stays put.
#[test]
fn no_card_moves_past_a_check_card() {
    let (store, project, director, mut cards) = directed_board();
    cards.push(store.add_task(project, "Gifts", "todo", None, Some("Add Gifts to the cart."), None).unwrap().id.parse().unwrap());
    let batch = |task: Uuid, batch: i64| directing::HandOut { batch: Some(batch), ..hand(task) };
    let check = directing::HandOut { check: true, ..batch(cards[2], 3) };
    store.hand_out(project, director, &[batch(cards[0], 1), batch(cards[1], 2), check, batch(cards[3], 4)], "press", i64::MAX).unwrap();
    for (task, place) in [(cards[3], 1), (cards[3], 2), (cards[0], 4), (cards[1], 5)] {
        let why = store.move_to_batch(task, place).unwrap_err();
        assert!(why.contains("check card \u{201c}Refunds\u{201d}") && why.contains("no card moves past it"), "{why}");
    }
    for place in [1, 4, 5] {
        assert!(store.move_to_batch(cards[2], place).unwrap_err().contains("check card"));
    }
    assert!(store.move_to_batch(cards[3], 3).unwrap_err().contains("check card"));
    // On its own side of the check a card moves as ever, and the check covers what it did.
    store.move_to_batch(cards[1], 1).unwrap();
    store.move_to_batch(cards[3], 4).unwrap();
    assert_eq!(store.covered_by(cards[2]).unwrap().iter().map(|held| held.task).collect::<Vec<_>>(), cards[..2]);
}

/// A card at work in its worktree stays there once the last card beside it moved to another batch: its branch is
/// merged before that batch starts.
#[test]
fn a_card_keeps_its_worktree_once_the_card_beside_it_moved_away() {
    let (store, project, director, cards) = directed_board();
    let batch = |task: Uuid| directing::HandOut { batch: Some(1), ..hand(task) };
    store.hand_out(project, director, &[batch(cards[0]), batch(cards[1])], "press", i64::MAX).unwrap();
    starts_beside(&store, project, director, cards[0]);
    store.move_to_batch(cards[1], 2).unwrap();
    let held = store.directed(cards[0]).unwrap().unwrap();
    assert!(held.batch_size == 1 && held.side_by_side(), "{held:?}");
    assert_eq!(held.work_folder("/shop"), format!("/data/worktrees/{}", cards[0]));
    assert!(starting(&store, project).is_empty(), "the card that moved waits for this batch");
    // It may come back, as the batch still runs in worktrees.
    store.move_to_batch(cards[1], 1).unwrap();
    assert_eq!(starting(&store, project), [cards[1]]);
    store.move_to_batch(cards[1], 2).unwrap();
    store.to_review(cards[0], None).unwrap();
    store.review_done(cards[0]).unwrap();
    assert!(starting(&store, project).is_empty(), "its branch is merged first");
    assert_eq!(store.to_merge(project).unwrap().iter().map(|held| held.task).collect::<Vec<_>>(), [cards[0]]);
    store.merged(cards[0]).unwrap();
    assert_eq!(starting(&store, project), [cards[1]]);
    assert!(!store.directed(cards[1]).unwrap().unwrap().side_by_side(), "alone, it works in the folder");
}

/// The Bridge Service picks the cards to start and then starts them one by one: a card moved to another batch
/// meanwhile does not start out of turn, and one another card joined does not start in the folder itself. Either
/// waits on in Next, without a worktree, and the conversation made for it is in History.
#[test]
fn a_card_whose_batch_changed_since_it_was_picked_does_not_start() {
    let (store, project, director, cards) = directed_board();
    let batch = |task: Uuid, batch: i64| directing::HandOut { batch: Some(batch), ..hand(task) };
    store.hand_out(project, director, &[batch(cards[0], 1), batch(cards[1], 1), batch(cards[2], 2)], "press", i64::MAX).unwrap();
    assert_eq!(starting(&store, project), cards[..2], "both are picked");
    starts_beside(&store, project, director, cards[0]);
    // The second moves away while its worktree is made.
    let late = store.create_agent_card(project, "Agent", None, Some(director)).unwrap();
    store.set_worktree(cards[1], "/data/worktrees/receipts", "director/receipts").unwrap();
    store.move_to_batch(cards[1], 2).unwrap();
    assert!(store.ready_directed(cards[1]).unwrap_err().contains("its batch changed"));
    assert!(store.dispatched(cards[1], late, Some("aaaaaaa"), Some("bbbbbbb")).unwrap_err().contains("its batch changed"));
    let held = store.directed(cards[1]).unwrap().unwrap();
    assert!(held.state == directing::WAITING && held.agent.is_none() && held.worktree.is_none() && held.branch.is_none(), "{held:?}");
    assert_eq!(store.task(cards[1]).unwrap().unwrap().lane, "next", "it is not given back");
    assert_eq!(store.agent_of_card(late).unwrap().unwrap().stage, Stage::History);

    // Batch 2 comes: its two cards are parted, so the first is picked to start alone, and then joined again.
    store.to_review(cards[0], None).unwrap();
    store.review_done(cards[0]).unwrap();
    store.merged(cards[0]).unwrap();
    store.move_to_batch(cards[2], 2).unwrap();
    assert_eq!(starting(&store, project), [cards[1]]);
    store.move_to_batch(cards[2], 1).unwrap();
    let alone = store.create_agent_card(project, "Agent", None, Some(director)).unwrap();
    assert!(store.dispatched(cards[1], alone, Some("aaaaaaa"), Some("bbbbbbb")).unwrap_err().contains("in a worktree of its own"));
    assert_eq!(store.directed(cards[1]).unwrap().unwrap().state, directing::WAITING);
    // At the next look both start side by side.
    assert_eq!(starting(&store, project), cards[1..]);
    for task in &cards[1..] {
        starts_beside(&store, project, director, *task);
    }
    assert!(store.directed(cards[1]).unwrap().unwrap().worktree.is_some());
}

/// A waiting card moves to another batch, by its place as the board shows it; a later hand-out goes after the
/// batches handed out before; a check card stays a batch of its own; and a card names the repository it works in.
#[test]
fn a_waiting_card_moves_between_batches() {
    let (store, project, director, cards) = directed_board();
    let batch = |task: Uuid, batch: i64| directing::HandOut { batch: Some(batch), ..hand(task) };
    store.hand_out(project, director, &[batch(cards[0], 1), batch(cards[1], 1)], "press", i64::MAX).unwrap();
    let elsewhere = directing::HandOut { folder: Some("/till".into()), ..batch(cards[2], 1) };
    store.hand_out(project, director, &[elsewhere], "press", i64::MAX).unwrap();
    assert_eq!(store.batch_place(cards[2]).unwrap(), Some((2, 2)), "after the batches handed out before");
    let held = store.directed(cards[2]).unwrap().unwrap();
    assert_eq!((held.repository("/shop"), held.work_folder("/shop")), ("/till", "/till"));
    // Into batch 1, then on its own after the others.
    assert!(store.move_to_batch(cards[2], 1).unwrap().contains("batch 1"));
    assert_eq!((store.batch_place(cards[2]).unwrap(), store.directed(cards[2]).unwrap().unwrap().batch_size), (Some((1, 1)), 3));
    store.move_to_batch(cards[0], 2).unwrap();
    assert_eq!(store.batch_place(cards[0]).unwrap(), Some((2, 2)));
    assert!(store.move_to_batch(cards[0], 4).unwrap_err().contains("from 1 to 3"));
    assert!(store.move_to_batch(cards[0], 2).unwrap().contains("already"));
    // A card at work stays where it is.
    let agent = store.create_agent_card(project, "Receipts", None, Some(director)).unwrap();
    store.dispatched(cards[1], agent, None, None).unwrap();
    assert!(store.move_to_batch(cards[1], 2).unwrap_err().contains("only a card waiting"));
    // A check card is a batch of its own.
    let check: Uuid = store.add_task(project, "Check the round", "todo", None, Some("Run the checks."), None).unwrap().id.parse().unwrap();
    store.hand_out(project, director, &[directing::HandOut { check: true, ..hand(check) }], "press", i64::MAX).unwrap();
    assert!(store.move_to_batch(cards[0], 3).unwrap_err().contains("check card"));
    assert!(store.move_to_batch(check, 1).unwrap_err().contains("check card"));
}

/// Places are counted as the board shows them, the card's own among them: with batches 1, 2 and 3 of one card each,
/// the first moved to 2 joins the second.
#[test]
fn a_card_moves_to_the_batch_the_board_names() {
    let (store, project, director, cards) = directed_board();
    let batch = |task: Uuid, batch: i64| directing::HandOut { batch: Some(batch), ..hand(task) };
    store.hand_out(project, director, &[batch(cards[0], 1), batch(cards[1], 2), batch(cards[2], 3)], "press", i64::MAX).unwrap();
    store.move_to_batch(cards[0], 2).unwrap();
    assert_eq!(store.directed(cards[0]).unwrap().unwrap().batch, store.directed(cards[1]).unwrap().unwrap().batch);
    assert_eq!((store.batch_place(cards[0]).unwrap(), store.batch_place(cards[2]).unwrap()), (Some((1, 2)), Some((2, 2))));
}

/// Cards in To do with a brief, one for each title.
fn briefed<const N: usize>(store: &CardStore, project: Uuid, titles: [&str; N]) -> [Uuid; N] {
    titles.map(|title| store.add_task(project, title, "todo", None, Some(&format!("Add {title} to the cart.")), None).unwrap().id.parse().unwrap())
}

/// A card with `after` starts once the work of the cards it names is in, whatever the batches do, and one that names none
/// at once. They share four places with the batch under way, and the batches after them wait for them. A card that is
/// done and not merged is not in yet, and a fix it goes back for after its merge holds nothing back that waited for it.
#[test]
fn a_card_with_after_waits_only_for_the_cards_it_names() {
    let (store, project) = store_with_project();
    let director = store.open_director(project).unwrap();
    let [coupons, receipts, refunds, gifts, stamps, totals, labels] = briefed(&store, project, ["Coupons", "Receipts", "Refunds", "Gifts", "Stamps", "Totals", "Labels"]);
    let card = |task: Uuid, batch: i64, after: Option<Vec<Uuid>>| directing::HandOut { batch: Some(batch), after, ..hand(task) };
    let handed = [
        card(coupons, 1, None),
        card(receipts, 1, None),
        card(refunds, 2, Some(vec![])),
        card(gifts, 2, Some(vec![coupons])),
        card(stamps, 2, Some(vec![receipts])),
        card(totals, 3, Some(vec![])),
        card(labels, 3, None),
    ];
    store.hand_out(project, director, &handed, "press", i64::MAX).unwrap();
    let after = |task: Uuid| store.task(task).unwrap().unwrap().after;
    assert_eq!((after(gifts), after(refunds), after(labels)), (Some(vec![coupons.to_string()]), Some(vec![]), None));
    assert_eq!((store.waits_after(gifts).unwrap(), store.waits_after(labels).unwrap()), (Some(vec!["Coupons".to_string()]), None));

    // Batch 1 and the two that wait for nothing take the four places.
    assert_eq!(starting(&store, project), [coupons, receipts, refunds, totals]);
    for task in [coupons, receipts, refunds, totals] {
        starts_beside(&store, project, director, task);
    }
    store.finished(coupons, None).unwrap();
    assert!(starting(&store, project).is_empty(), "a place is free, but the card is not merged yet");
    store.merged(coupons).unwrap();
    assert_eq!(starting(&store, project), [gifts]);
    assert_eq!(store.waits_after(gifts).unwrap(), Some(vec![]), "a free place is all it waits for");

    // Back for a fix, the merged card holds it up no more, and the fix takes none of the four places.
    store.cleaned(coupons).unwrap();
    assert!(store.review_fix(coupons, "Refuse a negative coupon.", i64::MAX).unwrap().is_some());
    assert_eq!(starting(&store, project), [coupons, gifts]);
    starts_beside(&store, project, director, gifts);
    assert!(after(gifts).is_none(), "it started");
    store.finished(receipts, None).unwrap();
    store.merged(receipts).unwrap();
    assert_eq!(starting(&store, project), [coupons, stamps]);
    for task in [refunds, totals, gifts] {
        store.finished(task, None).unwrap();
        store.merged(task).unwrap();
    }
    assert_eq!(starting(&store, project), [coupons, stamps], "batch 3 waits for every card of batch 2");
    starts_beside(&store, project, director, stamps);
    store.finished(stamps, None).unwrap();
    store.merged(stamps).unwrap();
    assert_eq!(starting(&store, project), [coupons, labels]);
}

/// Cards that would wait for each other are refused, by `after` alone or through a batch, as they are handed out and as a
/// waiting one is changed. So is an `after` that names a card nobody has, one the owner has, or a check card. Nothing of
/// what is refused is kept.
#[test]
fn cards_that_would_wait_for_each_other_are_refused_and_nothing_changes() {
    let (store, project) = store_with_project();
    let director = store.open_director(project).unwrap();
    let [coupons, receipts, refunds, gifts] = briefed(&store, project, ["Coupons", "Receipts", "Refunds", "Gifts"]);
    let card = |task: Uuid, batch: i64, after: Option<Vec<Uuid>>| directing::HandOut { batch: Some(batch), after, ..hand(task) };
    let refused = |handed: &[directing::HandOut], why: &str| {
        let before = every_row(&store);
        let said = store.hand_out(project, director, handed, "press", i64::MAX).unwrap_err();
        assert!(said.contains(why), "{said}");
        assert_eq!(every_row(&store), before, "{why}");
    };
    refused(&[card(coupons, 1, Some(vec![receipts])), card(receipts, 1, Some(vec![coupons]))], "\u{201c}Coupons\u{201d}, \u{201c}Receipts\u{201d} would wait for each other");
    refused(&[card(coupons, 1, Some(vec![receipts])), card(receipts, 2, None)], "would wait for each other");
    refused(&[card(coupons, 1, Some(vec![Uuid::new_v4()]))], "there is no card");
    refused(&[card(coupons, 1, Some(vec![receipts]))], "neither done nor handed out");
    refused(&[card(coupons, 1, Some(vec![receipts])), directing::HandOut { check: true, ..card(receipts, 2, None) }], "use check with wait");
    store.hand_out(project, director, &[hand(gifts)], "press", i64::MAX).unwrap();
    starts_beside(&store, project, director, gifts);
    store.to_owner(gifts).unwrap();
    refused(&[card(coupons, 1, Some(vec![gifts]))], "is with the owner");

    // The same for cards that wait already.
    store.hand_out(project, director, &[card(coupons, 1, None), card(receipts, 2, Some(vec![])), card(refunds, 2, Some(vec![]))], "press", i64::MAX).unwrap();
    assert!(store.set_after(coupons, &[receipts]).unwrap().contains("starts after \u{201c}Receipts\u{201d}"));
    let before = every_row(&store);
    assert!(store.set_after(receipts, &[coupons]).unwrap_err().contains("would wait for each other"));
    assert!(store.set_after(receipts, &[gifts]).unwrap_err().contains("is with the owner"));
    assert!(store.move_to_batch(receipts, 2).unwrap_err().contains("would wait for each other"), "by its batch again, it waits for batch 1");
    assert_eq!(every_row(&store), before);
    store.move_to_batch(refunds, 2).unwrap();
    assert!(store.waits_after(refunds).unwrap().is_none(), "it runs by its batch again");
    assert_eq!(starting(&store, project), [receipts]);
}

/// What a check of the Director's own making builds only its brief says. With `after` it covers the cards it names,
/// whatever their batch, and starts once those are in. One without covers what came before it only while it runs: done, it
/// gives its cards back, and the round's check covers them.
#[test]
fn a_directors_own_check_counts_for_the_cards_it_names_alone() {
    let (store, project) = store_with_project();
    let director = store.open_director(project).unwrap();
    let [coupons, receipts, refunds, named, own, round] = briefed(&store, project, ["Coupons", "Receipts", "Refunds", "Check two", "Check it", "Check the round"]);
    let agent = || store.create_agent_card(project, "Agent", None, Some(director)).unwrap();
    let covered = |check: Uuid| store.covered_by(check).unwrap().iter().map(|held| held.task).collect::<Vec<_>>();
    let to_check = || store.round_to_check(project, director).unwrap().iter().map(|held| held.task).collect::<Vec<_>>();
    let card = |task: Uuid, batch: i64, after: Option<Vec<Uuid>>| directing::HandOut { batch: Some(batch), after, ..hand(task) };
    let check = directing::HandOut { check: true, ..card(named, 3, Some(vec![coupons, refunds])) };
    store.hand_out(project, director, &[card(coupons, 1, None), card(receipts, 2, None), check, card(refunds, 4, Some(vec![]))], "press", i64::MAX).unwrap();
    assert_eq!(covered(named), [coupons, refunds], "not the one between them, and one after it");
    assert_eq!(starting(&store, project), [coupons, refunds]);
    run_through(&store, coupons, agent());
    assert_eq!(starting(&store, project), [receipts, refunds], "the check waits for the other it names");
    run_through(&store, refunds, agent());
    assert_eq!(starting(&store, project), [receipts, named]);
    run_through(&store, named, agent());
    assert_eq!(covered(named), [coupons, refunds], "they stay checked");
    run_through(&store, receipts, agent());
    assert_eq!(to_check(), [receipts]);

    store.hand_out(project, director, &[directing::HandOut { check: true, ..hand(own) }], "press", i64::MAX).unwrap();
    assert_eq!(covered(own), [receipts]);
    store.dispatched(own, agent(), None, None).unwrap();
    store.to_review(own, None).unwrap();
    assert!(to_check().is_empty(), "covered while it runs");
    store.review_done(own).unwrap();
    assert!(covered(own).is_empty());
    assert_eq!(to_check(), [receipts]);
    store.hand_out_check(project, director, round, false, false, "press", i64::MAX).unwrap();
    assert_eq!(covered(round), [receipts]);
    run_through(&store, round, agent());
    assert_eq!(covered(round), [receipts], "the Bridge Service's own keeps its cards");
    assert!(to_check().is_empty());
}

/// A database from before batches gains their columns, and each card it handed out before is a batch of its own, in
/// the order handed out.
#[test]
fn a_database_from_before_batches_is_brought_up_to_date() {
    let (store, project, director, cards) = directed_board();
    store.hand_out(project, director, &[hand(cards[0]), hand(cards[1])], "press", i64::MAX).unwrap();
    {
        let db = store.db.lock().unwrap();
        for column in ["batch", "folder", "worktree", "branch", "merge", "merge_head"] {
            db.execute_batch(&format!("ALTER TABLE directed DROP COLUMN {column}")).unwrap();
        }
        crate::directing::create_table(&db).unwrap();
        crate::directing::create_table(&db).unwrap();
    }
    assert_eq!((store.batch_place(cards[0]).unwrap(), store.batch_place(cards[1]).unwrap()), (Some((1, 2)), Some((2, 2))));
    assert_eq!(store.next_directed(project, now()).unwrap().0.iter().map(|next| next.task).collect::<Vec<_>>(), [cards[0]]);
}

// ----- cards other agents ask a Director for ---------------------------------------------------------

/// The question that puts a card request to the owner.
fn request_ask(request: &CardRequest) -> Ask {
    let options = ["Put it on the board", "No"].into_iter().map(|label| AskOption { label: label.into(), description: String::new() }).collect();
    Ask { id: request.id.clone(), kind: AskKind::Question { questions: vec![AskedQuestion { id: "0".into(), question: request.title.clone(), options, ..Default::default() }] } }
}

/// A request is kept as the owner will read it: its title on one line and with no quotation marks of its own, and a
/// title or a note they could not read whole is refused rather than cut. One title is asked once, and five at most.
#[test]
fn a_card_request_is_kept_as_its_owner_reads_it() {
    let (store, project) = store_with_project();
    let add = |title: &str, note: &str| store.add_request(project, "Billing", title, note, "todo");
    let (request, new) = add("  The export\n is \u{201c}broken\u{201d}  ", " Line one.\n\nLine two. ").unwrap();
    assert!(new && is_card_request(&request.id) && !request.told);
    assert_eq!((request.title.as_str(), request.note.as_str(), request.asker.as_str(), request.lane.as_str()), ("The export is 'broken'", "Line one.\n\nLine two.", "Billing", "todo"));
    assert_eq!(store.front_request(project).unwrap().as_ref(), Some(&request));
    assert_eq!(store.request(&request.id, project).unwrap().as_ref(), Some(&request));
    // The same title keeps what was asked first, whatever the note says now.
    let (again, new) = store.add_request(project, "Shop", "the EXPORT is 'broken'", "Something else.", "ideas").unwrap();
    assert!(!new && again == request);
    // Nothing is cut.
    assert!(add(" \n ", "No title.").unwrap_err().contains("title"));
    assert!(add(&"x".repeat(81), "").unwrap_err().contains("shorten"));
    assert!(add("Long", &"x".repeat(1_001)).unwrap_err().contains("shorten"));
    assert!(store.add_request(project, "Billing", "Straight to Next", "", "next").unwrap_err().contains("Ideas or To do"));
    assert!(add(&"x".repeat(80), &"x".repeat(1_000)).unwrap().1);
    // Five are open at once, in each project.
    for title in ["Three", "Four", "Five"] {
        assert!(add(title, "").unwrap().1);
    }
    assert!(add("Six", "").unwrap_err().starts_with('5'));
    let other = Uuid::new_v4();
    assert!(store.add_request(other, "Billing", "Six", "", "todo").unwrap().1);
    // Nothing is on the board for any of it.
    assert!(store.tasks_of(project).unwrap().is_empty());
}

/// A request is answered once: whoever takes it has it, the oldest is asked first, and switching the Director off drops
/// what is left.
#[test]
fn a_card_request_is_taken_once_and_the_oldest_is_asked_first() {
    let (store, project) = store_with_project();
    let titles = |requests: Vec<CardRequest>| requests.into_iter().map(|request| request.title).collect::<Vec<_>>();
    let first = store.add_request(project, "Billing", "One", "", "todo").unwrap().0;
    for title in ["Two", "Three"] {
        store.add_request(project, "Billing", title, "", "todo").unwrap();
    }
    let other = store.add_request(Uuid::new_v4(), "Billing", "Elsewhere", "", "todo").unwrap().0;
    store.request_told(&first.id).unwrap();
    assert!(store.front_request(project).unwrap().unwrap().told);
    assert_eq!(store.take_request(&other.id, project).unwrap(), None, "another project's is not this one's to take");
    assert_eq!(store.take_request(&first.id, project).unwrap().map(|request| request.title), Some("One".into()));
    assert_eq!((store.take_request(&first.id, project).unwrap(), store.request(&first.id, project).unwrap()), (None, None), "once");
    assert_eq!(store.front_request(project).unwrap().unwrap().title, "Two");
    assert_eq!(titles(store.drop_requests(project).unwrap()), ["Two", "Three"]);
    assert_eq!((store.front_request(project).unwrap(), store.drop_requests(project).unwrap().len()), (None, 0));
    assert!(store.request(&other.id, other.project).unwrap().is_some());
}

/// The question goes on a Director's conversation only while that is at rest, asks nothing and is the one its project
/// has now. A turn that starts takes it off, and no ask of the Director's own goes with it.
#[tokio::test]
async fn a_card_request_shows_only_on_a_directors_conversation_at_rest() {
    let (store, project) = store_with_project();
    let talk = director_talk(&store, project).await;
    let request = talk.store.add_request(talk.project, "Billing", "The export is broken", "", "todo").unwrap().0;
    let ask = request_ask(&request);
    let show = || talk.store.show_request(talk.card, &ask).unwrap();
    let shown = || talk.store.ask_of(talk.card).unwrap().map(|ask| ask.id);
    // On a conversation that has not begun too, and once at a time.
    assert!(show() && !show());
    assert_eq!((shown(), talk.stage().await.as_str()), (Some(request.id.clone()), "drafting"));
    assert!(!talk.store.waits_on_owner(talk.card), "the Director itself waits on nothing");
    // A turn starts: it goes, and is refused while the turn runs.
    talk.report(RunEventKind::Session { session_id: "s1".into() });
    talk.report(RunEventKind::Started);
    assert_eq!((shown(), show()), (None, false), "working");
    // The Director asks something itself: that stays, and hides nothing.
    talk.report(RunEventKind::Asked { ask: question_ask() });
    assert!(!show() && talk.store.waits_on_owner(talk.card));
    talk.store.hide_request(talk.card).unwrap();
    assert_eq!(shown().as_deref(), Some("r1"));
    talk.report(RunEventKind::TurnEnded { final_message: "Done.".into() });
    assert!(show());
    talk.store.hide_request(talk.card).unwrap();
    assert_eq!((shown(), talk.stage().await.as_str()), (None, "your_turn"));
    // Queued for the owner's message, it is not at rest.
    assert_eq!(talk.press(InstructionKind::Message, "Look at the cart.").await.0, 200);
    assert!(!show(), "queued");
    talk.report(RunEventKind::Started);
    talk.report(RunEventKind::TurnEnded { final_message: "Looked.".into() });
    // A newer conversation took its place, which it goes to instead. While it shows, that waits.
    assert!(show());
    assert_eq!(talk.store.renew_director(talk.card), Err(STOP_FIRST.to_string()));
    talk.store.hide_request(talk.card).unwrap();
    let fresh = talk.store.renew_director(talk.card).unwrap();
    assert!(!show(), "replaced");
    assert!(talk.store.show_request(fresh, &ask).unwrap());
    // Answered meanwhile, it is asked no more.
    talk.store.hide_request(fresh).unwrap();
    talk.store.take_request(&request.id, talk.project).unwrap().unwrap();
    assert!(!talk.store.show_request(fresh, &ask).unwrap());
}

#[tokio::test]
async fn restart_hides_a_quota_question_without_a_restart_message() {
    let (store, project) = store_with_project();
    let talk = director_talk(&store, project).await;
    let (id, ..) = store.quota_request("run", "revision", project, &["Hold".into()]).unwrap();
    let ask = Ask { id, ..question_ask() };
    assert!(store.present_quota(talk.card, &ask).unwrap());
    let before = talk.detail().await["messages"].clone();
    store.forget_asks().unwrap();
    assert_eq!(store.ask_of(talk.card).unwrap(), None);
    assert_eq!(talk.detail().await["messages"], before);
    assert!(store.has_quota_request("run").unwrap());
    assert!(!store.present_quota(talk.card, &ask).unwrap(), "no second notification");
    assert_eq!(store.ask_of(talk.card).unwrap(), Some(ask));
    talk.report(RunEventKind::Started);
    assert_eq!(store.ask_of(talk.card).unwrap(), None);
}

/// The owner's phones are not told of it again as each turn ends, and after a restart it only comes off: the machine's
/// own question was cut short by nothing.
#[tokio::test]
async fn a_card_request_is_no_news_at_a_turns_end_and_no_loss_at_a_restart() {
    let (store, project) = store_with_project();
    let talk = director_talk(&store, project).await;
    talk.report(RunEventKind::Session { session_id: "s1".into() });
    talk.report(RunEventKind::TurnEnded { final_message: "The cart is fine.".into() });
    let request = talk.store.add_request(talk.project, "Billing", "The export is broken", "", "todo").unwrap().0;
    assert!(talk.store.show_request(talk.card, &request_ask(&request)).unwrap());
    let alert = talk.store.alert(talk.card).unwrap().unwrap();
    assert_eq!((alert.text.as_str(), alert.asking), ("The cart is fine.", None));
    let before = talk.detail().await["messages"].as_array().unwrap().len();
    talk.store.forget_asks().unwrap();
    assert_eq!(talk.store.ask_of(talk.card).unwrap(), None);
    assert_eq!(talk.detail().await["messages"].as_array().unwrap().len(), before, "nothing is said of it");
    assert!(talk.store.front_request(talk.project).unwrap().is_some(), "it is still to be answered");
    // What the agent asked itself is gone, and said so.
    talk.report(RunEventKind::Asked { ask: question_ask() });
    talk.store.forget_asks().unwrap();
    assert!(talk.detail().await["messages"].as_array().unwrap().len() > before);
}

/// Its answer queues the Card, which no agent picks up: settled, it is at rest again, and one queued for something sent
/// since stays so. Stop is taken too, also where the conversation has not begun.
#[tokio::test]
async fn a_card_whose_request_was_answered_is_at_rest_again() {
    let (store, project) = store_with_project();
    let talk = director_talk(&store, project).await;
    let request = talk.store.add_request(talk.project, "Billing", "The export is broken", "", "todo").unwrap().0;
    let ask = request_ask(&request);
    assert!(talk.store.show_request(talk.card, &ask).unwrap());
    assert_eq!(talk.press(InstructionKind::Cancel, "").await.0, 200, "Stop, before the conversation began");
    assert_eq!(talk.store.ask_of(talk.card).unwrap().map(|ask| ask.id), Some(request.id.clone()), "the Bridge Service takes it off");
    let answer = |label: &str| serde_json::to_string(&Answers { ask: request.id.clone(), answers: vec![QuestionAnswer { question: "0".into(), answer: label.into() }] }).unwrap();
    let (status, detail, pressed) = talk.press(InstructionKind::Answer, &answer("No")).await;
    assert_eq!((status, detail["card"]["stage"].as_str()), (200, Some("queued")), "{detail}");
    assert_eq!(talk.press(InstructionKind::Answer, &answer("Put it on the board")).await.0, 409, "answered already");
    talk.store.request_settled(talk.card, Uuid::new_v4()).unwrap();
    assert_eq!(talk.stage().await, "queued", "queued for another");
    talk.store.request_settled(talk.card, pressed.instruction.id).unwrap();
    assert_eq!(talk.stage().await, "drafting");
}

/// A database from before card requests gains their table, and keeps what is in it when it is opened again.
#[test]
fn a_database_from_before_card_requests_gains_them() {
    let path = std::env::temp_dir().join(format!("unimatrix-{}.db", Uuid::new_v4()));
    let path_text = path.to_str().unwrap().to_string();
    let project = Uuid::new_v4();
    let open = || CardStore::open(&path_text).unwrap();
    {
        let before = open();
        before.db.lock().unwrap().execute_batch("DROP TABLE card_requests").unwrap();
    }
    let kept = {
        let store = open();
        assert_eq!(store.front_request(project).unwrap(), None);
        store.add_request(project, "Billing", "The export is broken", "It stops at row 100.", "todo").unwrap().0
    };
    assert_eq!(open().front_request(project).unwrap(), Some(kept));
    let _ = std::fs::remove_file(&path);
}

#[test]
fn an_exhausted_fix_and_its_sibling_wait_for_the_owners_check() {
    let (store, project, director, ids) = directed_board();
    let check = ids[2];
    store.hand_out(project, director, &[hand(ids[0]), hand(ids[1]), directing::HandOut { check: true, ..hand(check) }], "press", i64::MAX).unwrap();
    let agents = [0, 1, 2].map(|_| store.create_agent_card(project, "Agent", None, Some(director)).unwrap());
    let through = || store.through_agents(project, true).unwrap();
    let lane = |task, lane: &str| store.change_task(task, TaskChange { lane: Some(lane.into()), ..Default::default() }).unwrap();
    run_through(&store, ids[0], agents[0]);
    run_through(&store, ids[1], agents[1]);
    store.dispatched(check, agents[2], None, None).unwrap();
    assert_eq!(through().len(), 2, "both were looked at");
    store.to_review(check, None).unwrap();
    assert_eq!(through().len(), 2);
    store.db.lock().unwrap().execute("UPDATE directed SET check_fixes_left = 0 WHERE task_id = ?1", [ids[0].to_string()]).unwrap();
    assert_eq!(store.send_back(ids[0], check, "Fix totals.", i64::MAX).unwrap(), None);
    store.to_owner(check).unwrap();
    assert_eq!(through(), [(ids[1], agents[1])], "the other is the owner's");
    lane(ids[0], "done");
    assert_eq!(through().len(), 2);
    lane(check, "done");
    assert_eq!(through().len(), 3);
    for task in [ids[0], check] {
        assert_eq!(store.directed(task).unwrap().unwrap().state, "done");
        store.delete_task(task, false).unwrap();
    }
    assert_eq!(through().len(), 3);
    store.set_worktree(ids[1], "/work/cart", "round/cart").unwrap();
    assert_eq!(through().len(), 2);
    store.merged(ids[1]).unwrap();
    assert_eq!(through().len(), 3);
    lane(ids[1], "todo");
    assert!(store.send_back(ids[1], check, "Again.", i64::MAX).is_err());
    store.delete_task(ids[1], false).unwrap();
    assert_eq!(through().len(), 2);
    store.restore_task(check).unwrap();
    lane(check, "todo");
    assert_eq!(through(), [(ids[0], agents[0])]);
}

#[test]
fn old_owner_work_is_discovered_off_and_rechecked_at_close() {
    let (store, project, director, ids) = directed_board();
    let task = ids[0];
    store.hand_out(project, director, &[hand(task)], "press", i64::MAX).unwrap();
    let agent = store.create_agent_card(project, "Cart", None, Some(director)).unwrap();
    store.dispatched(task, agent, None, None).unwrap();
    store.to_owner(task).unwrap();
    store.change_task(task, TaskChange { lane: Some("done".into()), ..Default::default() }).unwrap();
    store.db.lock().unwrap().execute("UPDATE directed SET updated_at = 1", []).unwrap();
    for i in 0..12 {
        let newer = store.add_task(project, &format!("Later {i}"), "todo", None, Some("Add a test."), None).unwrap();
        let id = newer.id.parse().unwrap();
        store.hand_out(project, director, &[hand(id)], "press", i64::MAX).unwrap();
        let other = store.create_agent_card(project, "Later", None, Some(director)).unwrap();
        store.dispatched(id, other, None, None).unwrap();
        store.to_owner(id).unwrap();
    }
    assert!(store.directing_projects().unwrap().contains(&project));
    for led in [false, true] {
        assert_eq!(store.through_agents(project, led).unwrap(), [(task, agent)]);
    }
    assert!(!store.directed_of(project).unwrap().iter().any(|d| d.task == task));
    store.delete_task(task, false).unwrap();
    assert_eq!(store.through_agents(project, true).unwrap(), [(task, agent)]);
    let reason = Some(directing::Retirement::Board { project, led: false, task });
    store.defer_spawn("hold", agent, project, "Look up pricing").unwrap();
    assert!(!store.put_away_if(agent, reason));
    store.forget_spawn("hold").unwrap();
    store.db.lock().unwrap().execute("INSERT INTO messages (card_id, role, text, queued, created_at) VALUES (?1, 'reply', 'Wait', 1, 1)", [agent.to_string()]).unwrap();
    assert!(!store.put_away_if(agent, reason));
    an_agent_ends(&store, agent, RunEventKind::Delivered);
    assert_eq!(store.through_agents(project, false).unwrap(), [(task, agent)]);
    store.db.lock().unwrap().execute("UPDATE tasks SET card_id = NULL WHERE id = ?1", [task.to_string()]).unwrap();
    assert!(!store.put_away_if(agent, reason));
    store.db.lock().unwrap().execute("UPDATE tasks SET card_id = ?1 WHERE id = ?2", params![agent.to_string(), task.to_string()]).unwrap();
    store.stepped_in(agent).unwrap();
    assert!(!store.put_away_if(agent, reason));
}

/// A project's conversations as its agents look them up: those in History too, with how they ended, and never a room's,
/// a quota card, one nothing was said in or another project's.
#[test]
fn recall_leaves_out_rooms_and_quota_cards_and_keeps_history() {
    let (store, project) = store_with_project();
    let says = |card: Uuid, text: &str, at: i64| {
        store.record(&RunEvent { event_id: Uuid::new_v4(), instruction_id: Uuid::new_v4(), card_id: card, kind: RunEventKind::Message { text: text.into() } }).unwrap();
        store.db.lock().unwrap().execute("UPDATE messages SET created_at = ?1 WHERE card_id = ?2", params![at, card.to_string()]).unwrap();
    };
    let open = store.create_agent_card(project, "Coupons", Some(Harness::Codex), None).unwrap();
    let ended = store.create_agent_card(project, "Checkout", None, None).unwrap();
    let silent = store.create_agent_card(project, "Nothing yet", None, None).unwrap();
    let room = store.create_room_card(Uuid::new_v4(), project, "Release").unwrap();
    let quota = store.quota_card(project).unwrap();
    for (card, at) in [(open, 200), (ended, 300), (room, 400), (quota, 500)] {
        says(card, "The cart takes one coupon.", at);
    }
    store.db.lock().unwrap().execute("UPDATE cards SET session_id = 's-1', harness = 'codex' WHERE id = ?1", [open.to_string()]).unwrap();
    assert!(store.put_away(ended));

    let found = store.recall(project).unwrap();
    assert_eq!(found.iter().map(|one| (one.agent.id, one.last_at)).collect::<Vec<_>>(), [(ended, 300), (open, 200)], "last active first");
    assert_eq!((found[0].agent.stage, found[0].outcome, found[0].agent.harness), (Stage::History, Some(Outcome::Done), Some(Harness::Claude)));
    assert_eq!((found[1].outcome, found[1].agent.harness, found[1].session_id.as_deref()), (None, Some(Harness::Codex), Some("s-1")));
    assert_eq!((found[1].agent.title.as_str(), found[1].agent.project_name.as_str()), ("Coupons", "Sample"));

    assert_eq!(store.recall_one(project, ended).unwrap().map(|one| one.agent.id), Some(ended));
    for card in [silent, room, quota, Uuid::new_v4()] {
        assert!(store.recall_one(project, card).unwrap().is_none(), "{card}");
    }
    // Another project's is not there, and neither is this one's for it.
    let other = Uuid::new_v4();
    assert!(store.recall(other).unwrap().is_empty() && store.recall_one(other, open).unwrap().is_none());
    // A session leads to its conversation whatever kind it is, so what holds for the one holds for the other.
    assert_eq!(store.conversation_of_session("s-1").unwrap(), Some(open));
    assert_eq!(store.conversation_of_session("s-2").unwrap(), None);
}

/// What was said is read back from the end in reads of its own, with no gap and no repeat, and a search goes the same way.
#[test]
fn recall_pages_and_finds_messages() {
    let (store, project) = store_with_project();
    let card = store.create_agent_card(project, "Coupons", None, None).unwrap();
    let beside = store.create_agent_card(project, "Checkout", None, None).unwrap();
    let says = |card: Uuid, text: String| {
        store.record(&RunEvent { event_id: Uuid::new_v4(), instruction_id: Uuid::new_v4(), card_id: card, kind: RunEventKind::Message { text } }).unwrap();
    };
    for number in 0..250 {
        says(card, if number == 20 { "The Marzipan coupon".into() } else { format!("Message {number}") });
        says(beside, format!("Beside {number}"));
    }
    let mut all = Vec::new();
    assert!(store.recall_back(card, None, |message| { all.push(message); true }).unwrap(), "to the first message");
    assert_eq!(all.len(), 250, "more than one read holds");
    assert!(all.windows(2).all(|two| two[0].id > two[1].id), "newest first");
    assert_eq!((all[0].text.as_str(), all[249].text.as_str(), all[0].role.as_str()), ("Message 249", "Message 0", "project_agent"));

    // From before a message on, for as long as more is asked for.
    let mut page = Vec::new();
    let start = store.recall_back(card, Some(all[9].id), |message| { page.push(message); page.len() < 5 }).unwrap();
    assert!(!start && page == all[10..15], "{page:?}");
    assert!(store.recall_back(card, Some(all[249].id), |_| panic!("nothing is before the first")).unwrap());

    // It may ask the store itself, since the database is free meanwhile.
    let mut found = None;
    let start = store
        .recall_back(card, None, |message| {
            let hit = message.text.to_lowercase().contains("marzipan");
            if hit {
                found = store.recall_message(card, message.id).unwrap();
            }
            !hit
        })
        .unwrap();
    assert!(!start);
    let found = found.unwrap();
    assert_eq!(found, all[229]);
    assert_eq!(store.recall_message(beside, found.id).unwrap(), None, "a message is its own conversation's");
}

// ----- decisions a Director put to the owner -------------------------------------------------------------

/// A question with two options, the first the one its Director recommends.
fn choice(question: &str) -> NewDecision {
    let option = |label: &str, description: &str| AskOption { label: label.into(), description: description.into() };
    NewDecision { question: question.into(), options: vec![option("Postgres", "What the reports use"), option("Stay on SQLite", "")], ..NewDecision::default() }
}

fn put_to_owner(store: &CardStore, project: Uuid, question: &str) -> Decision {
    let (kept, new) = store.put_decision(project, &choice(question)).unwrap();
    assert!(new);
    kept
}

impl Talk {
    /// The questions of the decisions open on its Card, or none where the Card says nothing of decisions.
    async fn open(&self) -> Option<Vec<String>> {
        let detail = self.detail().await;
        let listed = detail["card"].get("decisions")?.as_array().unwrap().clone();
        Some(listed.iter().map(|decision| decision["question"].as_str().unwrap().to_string()).collect())
    }

    /// The owner's signed answer to a decision, as an App sends it.
    async fn decides(&self, decision: &str, answer: &str) -> (u16, serde_json::Value, SignedInstruction) {
        let answers = Answers { ask: decision.into(), answers: vec![QuestionAnswer { question: "0".into(), answer: answer.into() }] };
        self.press(InstructionKind::Answer, &serde_json::to_string(&answers).unwrap()).await
    }

    /// The Bridge Service checked that answer and settled the decision with it.
    fn settles(&self, signed: &SignedInstruction, answer: &str, picked: bool) -> Option<Decision> {
        let settled = self.store.settle_press(self.project, signed.instruction.id, answer, picked, "Robin").unwrap();
        self.store.acknowledge(signed.instruction.id).unwrap();
        settled
    }

    /// Whether the Bridge Service is offered that instruction.
    fn offered(&self, signed: &SignedInstruction) -> bool {
        self.store.waiting(&HashMap::new(), None).unwrap().iter().any(|waiting| waiting.instruction.id == signed.instruction.id)
    }
}

/// Nothing said, no turn that starts or ends and no restart takes a decision off its Director's Card.
#[tokio::test]
async fn a_decision_stays_through_messages_turns_and_a_restart() {
    let file = StoreFile::new();
    let project = Uuid::new_v4();
    let listed = [ProjectInfo { id: project, name: "Sample".to_string(), harness: Harness::Claude, access: Access::EditFolder, busy: false, director: true }];
    let open = Some(vec!["Which database?".to_string()]);
    {
        let store = file.open();
        store.describe(Uuid::new_v4(), "DESK", &listed).unwrap();
        let talk = director_talk(&store, project).await;
        assert_eq!(talk.open().await, Some(Vec::new()), "a Director with none says so");
        talk.report(RunEventKind::Session { session_id: "s1".into() });
        talk.report(RunEventKind::Started);
        let kept = put_to_owner(&store, project, "Which database?");
        assert!(kept.is_open() && is_decision(&kept.id));
        assert_eq!((talk.open().await, talk.stage().await.as_str()), (open.clone(), "running"), "its turn goes on");
        talk.report(RunEventKind::TurnEnded { final_message: "The rest is under way.".into() });
        assert_eq!((talk.open().await, talk.stage().await.as_str()), (open.clone(), "your_turn"));
        assert!(!store.waits_on_owner(talk.card), "the Director itself waits on nothing");
        assert_eq!(talk.press(InstructionKind::Message, "What would Postgres cost us?").await.0, 200);
        assert_eq!(talk.open().await, open);
        talk.report(RunEventKind::Started);
        talk.report(RunEventKind::Asked { ask: question_ask() });
        talk.report(RunEventKind::Cancelled);
        assert_eq!(talk.open().await, open);
        assert_eq!(talk.press(InstructionKind::Message, "Leave it for now.").await.0, 200);
        assert_eq!(talk.press(InstructionKind::Cancel, "").await.0, 200, "Stop is about the turn");
        assert_eq!(talk.open().await, open);
    }
    let store = file.open();
    store.forget_asks().unwrap();
    assert_eq!(director_talk(&store, project).await.open().await, open);
    // In the list too, and on no other conversation.
    let agent = store.create_agent_card(project, "Coupons", None, None).unwrap();
    let (_, cards) = store.call("GET", "/v1/cards", None).await;
    for card in cards.as_array().unwrap() {
        assert_eq!(card.get("decisions").is_some(), card["id"] != agent.to_string(), "{card}");
    }
}

/// What an App is sent of an open decision, to the letter: the App's side is built on it.
#[tokio::test]
async fn an_open_decision_is_sent_with_what_it_is_about() {
    let (store, project, _, cards) = directed_board();
    let talk = director_talk(&store, project).await;
    let mut asked = choice("Which database should orders move to?");
    (asked.card, asked.waits, asked.asker) = (Some(cards[0]), "The two cards that build on it".into(), "Billing".into());
    let kept = store.put_decision(project, &asked).unwrap().0;
    let bare = put_to_owner(&store, project, "And the receipts?");
    let options = json!([{ "label": "Postgres", "description": "What the reports use" }, { "label": "Stay on SQLite", "description": "" }]);
    assert_eq!(
        talk.detail().await["card"]["decisions"],
        json!([
            { "id": kept.id, "question": "Which database should orders move to?", "options": options, "card": { "id": cards[0], "title": "Coupons" },
              "waits": "The two cards that build on it", "asker": "Billing", "created_at": kept.created_at },
            { "id": bare.id, "question": "And the receipts?", "options": options, "created_at": bare.created_at },
        ])
    );
}

/// The answer to a decision is queued for the Bridge Service and changes nothing in the conversation, whatever that is
/// doing: no agent waits on it.
#[tokio::test]
async fn an_answer_to_a_decision_leaves_the_conversation_alone() {
    let (store, project) = store_with_project();
    let talk = director_talk(&store, project).await;
    let as_it_is = || async {
        let detail = talk.detail().await;
        let card = &detail["card"];
        (card["stage"].clone(), card["ask"].clone(), card["current_instruction"].clone(), card["outcome"].clone(), detail["messages"].clone())
    };
    talk.report(RunEventKind::Session { session_id: "s1".into() });
    talk.report(RunEventKind::TurnEnded { final_message: "The cart is fine.".into() });
    let answered = |question: &'static str| {
        let (talk, as_it_is) = (&talk, &as_it_is);
        async move {
            let kept = put_to_owner(&talk.store, talk.project, question);
            let before = as_it_is().await;
            let (status, detail, signed) = talk.decides(&kept.id, " Postgres ").await;
            assert_eq!(status, 200, "{detail}");
            assert_eq!(as_it_is().await, before, "{question}");
            assert!(talk.offered(&signed), "the Bridge Service takes it now");
            let settled = talk.settles(&signed, "Postgres", true).unwrap().settled.unwrap();
            assert_eq!((settled.answer.as_str(), settled.was, settled.how.as_str(), settled.by.as_str()), ("Postgres", None, "pick", "Robin"));
            assert!(!talk.offered(&signed));
            assert_eq!(as_it_is().await, before, "{question}, settled");
        }
    };
    answered("At rest?").await;
    assert_eq!(talk.stage().await, "your_turn");
    assert_eq!(talk.press(InstructionKind::Message, "Look at the cart.").await.0, 200);
    answered("Queued for a message?").await;
    talk.report(RunEventKind::Started);
    answered("At work?").await;
    assert_eq!(talk.stage().await, "running");
    talk.report(RunEventKind::TurnEnded { final_message: "Looked.".into() });
    let request = store.add_request(project, "Billing", "The export is broken", "", "todo").unwrap().0;
    assert!(store.show_request(talk.card, &request_ask(&request)).unwrap());
    answered("With a card request showing?").await;
    assert_eq!(store.ask_of(talk.card).unwrap().map(|ask| ask.id), Some(request.id));
}

/// The owner sees their answer taken at once. One the Bridge Service refuses brings the decision back.
#[tokio::test]
async fn a_press_takes_it_off_at_once_and_a_refused_one_brings_it_back() {
    let (store, project) = store_with_project();
    let talk = director_talk(&store, project).await;
    let kept = put_to_owner(&store, project, "Which database?");
    let open = Some(vec!["Which database?".to_string()]);
    let (status, detail, refused) = talk.decides(&kept.id, "Postgres").await;
    assert_eq!((status, &detail["card"]["decisions"]), (200, &json!([])), "off the Card in the answer to the press itself");
    // Meanwhile nothing else settles it, changes it or takes it back.
    assert_eq!(talk.decides(&kept.id, "Stay on SQLite").await.0, 409);
    assert!(matches!(store.settle_in_words(project, &kept.id, "Stay on SQLite", "Robin"), Err(Stands::Pressed(_))));
    assert!(matches!(store.withdraw_decision(project, &kept.id, "No need."), Err(Stands::Pressed(_))));
    assert!(store.put_decision(project, &NewDecision { replaces: Some(kept.id.clone()), ..choice("Which one?") }).unwrap_err().contains("on its way"));
    // Refused, it was dealt with and settled nothing.
    store.acknowledge(refused.instruction.id).unwrap();
    assert_eq!(talk.open().await, open);
    assert!(store.settle_press(project, refused.instruction.id, "Postgres", true, "Robin").unwrap().is_none(), "that press is over");

    // Words of the owner's own are taken as they are, and nothing at all is no answer.
    for nothing in ["", "  "] {
        assert_eq!(talk.decides(&kept.id, nothing).await.0, 400);
    }
    assert_eq!(talk.open().await, open);
    let (_, _, signed) = talk.decides(&kept.id, "MariaDB, as before").await;
    let settled = talk.settles(&signed, "MariaDB, as before", false).unwrap();
    assert_eq!(settled.settled.as_ref().map(|settled| settled.how.as_str()), Some("words"));
    assert_eq!((talk.open().await, store.unheard_decisions(project).unwrap()), (Some(Vec::new()), vec![settled.clone()]), "the Director is still to be told");

    // A settled one is changed the same way, and says what it was. Refused, it stays as it was settled.
    let (status, _, refused) = talk.decides(&kept.id, "Postgres").await;
    assert_eq!(status, 200);
    store.acknowledge(refused.instruction.id).unwrap();
    assert_eq!(store.decision(&kept.id, project).unwrap().unwrap().settled, settled.settled);
    let (_, _, signed) = talk.decides(&kept.id, "Postgres").await;
    let changed = talk.settles(&signed, "Postgres", true).unwrap();
    assert_eq!(changed.settled.as_ref().map(|settled| (settled.answer.as_str(), settled.was.as_deref())), Some(("Postgres", Some("MariaDB, as before"))));
    // Told of the answer before, the Director is still to be told of this one.
    store.decisions_heard(&[settled]).unwrap();
    assert_eq!(store.unheard_decisions(project).unwrap(), vec![changed.clone()]);
    store.decisions_heard(&[changed]).unwrap();
    assert!(store.unheard_decisions(project).unwrap().is_empty());
    // The same answer once more is nothing new to it.
    let (_, _, signed) = talk.decides(&kept.id, "Postgres").await;
    let same = talk.settles(&signed, "Postgres", true).unwrap();
    assert_eq!((same.unheard, same.settled.unwrap().was.as_deref()), (false, Some("MariaDB, as before")));
}

/// An answer the Director takes from the owner's words gives way to one pressed in an App, and one switched off while an
/// answer was on its way has the decision open again once it is on.
#[tokio::test]
async fn an_answer_in_words_gives_way_to_one_pressed() {
    let (store, project) = store_with_project();
    let talk = director_talk(&store, project).await;
    let kept = put_to_owner(&store, project, "Which database?");
    let (_, _, signed) = talk.decides(&kept.id, "Postgres").await;
    talk.settles(&signed, "Postgres", true).unwrap();
    let Err(Stands::Unheard(stands)) = store.settle_in_words(project, &kept.id, "Stay on SQLite", "Robin") else { panic!("a pick not told of stands") };
    assert_eq!(stands.settled.as_ref().map(|settled| settled.answer.as_str()), Some("Postgres"));
    store.decisions_heard(&[stands]).unwrap();
    let changed = store.settle_in_words(project, &kept.id, "Stay on SQLite", "Robin").unwrap().settled.unwrap();
    assert_eq!((changed.answer.as_str(), changed.was.as_deref(), changed.how.as_str()), ("Stay on SQLite", Some("Postgres"), "words"));
    assert!(store.unheard_decisions(project).unwrap().is_empty(), "the Director recorded it itself");
    assert!(matches!(store.settle_in_words(project, &kept.id, "Stay on SQLite", "Robin"), Err(Stands::Settled(_))), "as it is already");
    assert!(matches!(store.settle_in_words(project, "decision-1", "Postgres", "Robin"), Err(Stands::Unknown)));

    let next = put_to_owner(&store, project, "And the receipts?");
    let (_, _, lost) = talk.decides(&next.id, "Postgres").await;
    store.close_director(project).unwrap();
    assert!(!talk.offered(&lost));
    store.open_director(project).unwrap();
    assert_eq!(talk.open().await, Some(vec!["And the receipts?".into()]));
}

/// An answer to a question that was changed or taken back settles nothing, and says so.
#[tokio::test]
async fn a_replaced_or_withdrawn_decision_takes_no_answer() {
    let (store, project) = store_with_project();
    let talk = director_talk(&store, project).await;
    let first = put_to_owner(&store, project, "Which database?");
    let second = put_to_owner(&store, project, "Which colour?");
    let (instead, new) = store.put_decision(project, &NewDecision { replaces: Some(first.id.clone()), ..choice("Which database should orders move to?") }).unwrap();
    assert!(new && instead.id != first.id);
    assert_eq!(talk.open().await, Some(vec!["Which database should orders move to?".into(), "Which colour?".into()]), "in its place in the order");
    let (status, refused, signed) = talk.decides(&first.id, "Postgres").await;
    assert_eq!((status, refused["error"].as_str()), (409, Some(DECISION_GONE)));
    assert!(!talk.offered(&signed));

    let gone = store.withdraw_decision(project, &second.id, "Blue is on the brand page.").unwrap();
    assert!(gone.withdrawn && !gone.is_open());
    assert_eq!(talk.decides(&second.id, "Postgres").await.0, 409);
    assert!(matches!(store.withdraw_decision(project, &second.id, "Again."), Err(Stands::Withdrawn(_))));
    assert!(matches!(store.settle_in_words(project, &second.id, "Blue", "Robin"), Err(Stands::Withdrawn(_))));
    assert!(store.put_decision(project, &NewDecision { replaces: Some(second.id.clone()), ..choice("Which blue?") }).unwrap_err().contains("taken back"));
    assert!(store.put_decision(project, &NewDecision { replaces: Some("decision-1".into()), ..choice("Which blue?") }).unwrap_err().contains("no decision"));
    // A settled one is changed, never taken back or replaced.
    store.settle_in_words(project, &instead.id, "Postgres", "Robin").unwrap();
    assert!(matches!(store.withdraw_decision(project, &instead.id, "Too late."), Err(Stands::Settled(_))));
    assert!(store.put_decision(project, &NewDecision { replaces: Some(instead.id.clone()), ..choice("Which blue?") }).unwrap_err().contains("settled already: Postgres"));

    // One that is no decision, and a decision answered on another conversation, are refused alike.
    assert_eq!(talk.decides(&format!("decision-{}", Uuid::new_v4()), "Postgres").await.0, 409);
    let other = put_to_owner(&store, project, "Which font?");
    let agent = Talk { card: store.create_agent_card(project, "Coupons", None, None).unwrap(), machine: talk.machine, project, store: store.clone() };
    assert_eq!(agent.decides(&other.id, "Postgres").await.0, 409, "it is answered on the Director's Card");
    assert_eq!(talk.open().await, Some(vec!["Which font?".into()]));
}

/// A decision is its project's: a Director moved to History, put on another agent program or switched off and on again
/// has them as they were, and only the current one shows them.
#[tokio::test]
async fn decisions_belong_to_the_project() {
    let (store, project) = store_with_project();
    let talk = director_talk(&store, project).await;
    let kept = put_to_owner(&store, project, "Which database?");
    let open = Some(vec!["Which database?".to_string()]);
    talk.report(RunEventKind::Session { session_id: "s1".into() });
    talk.report(RunEventKind::TurnEnded { final_message: "Asked.".into() });

    let fresh = Talk { card: store.renew_director(talk.card).unwrap(), machine: talk.machine, project, store: store.clone() };
    assert_eq!((fresh.open().await, talk.open().await), (open.clone(), None), "a replaced Director says nothing of them");
    assert_eq!(talk.decides(&kept.id, "Postgres").await.0, 409, "nor takes an answer");

    assert!(store.set_director_program(project, Harness::Codex).unwrap());
    assert_eq!(fresh.open().await, open);

    store.close_director(project).unwrap();
    assert_eq!(fresh.open().await, None, "shown nowhere while it is off");
    let (status, refused, _) = fresh.decides(&kept.id, "Postgres").await;
    assert_eq!((status, refused["error"].as_str()), (409, Some(DIRECTOR_OFF)));
    assert_eq!(store.open_director(project).unwrap(), fresh.card);
    assert_eq!(fresh.open().await, open);
    let (status, _, signed) = fresh.decides(&kept.id, "Postgres").await;
    assert_eq!(status, 200);
    assert!(fresh.settles(&signed, "Postgres", true).is_some());

    // Another project's are its own.
    let elsewhere = Uuid::new_v4();
    let next = put_to_owner(&store, project, "And the receipts?");
    assert_eq!(store.decision(&next.id, elsewhere).unwrap(), None);
    assert!(matches!(store.settle_in_words(elsewhere, &next.id, "Postgres", "Robin"), Err(Stands::Unknown)));
}

/// What the owner could not read whole is refused rather than cut, a question is asked once, and what is kept is bounded.
#[test]
fn decisions_have_limits() {
    let (store, project, _, cards) = directed_board();
    let refused = |new: NewDecision| store.put_decision(project, &new).unwrap_err();
    let option = |label: &str, description: &str| AskOption { label: label.into(), description: description.into() };
    assert!(refused(choice(" \n ")).contains("question"));
    assert!(refused(choice(&"x".repeat(401))).contains("shorten"));
    for options in [vec![], vec![option("One", "")], (0..5).map(|n| option(&n.to_string(), "")).collect()] {
        assert!(refused(NewDecision { options, ..choice("Which?") }).contains("2 to 4"));
    }
    assert!(refused(NewDecision { options: vec![option("Yes", ""), option(" yes ", "")], ..choice("Which?") }).contains("label of its own"));
    assert!(refused(NewDecision { options: vec![option("Yes", ""), option(" ", "")], ..choice("Which?") }).contains("a label"));
    assert!(refused(NewDecision { options: vec![option("Yes", ""), option(&"x".repeat(61), "")], ..choice("Which?") }).contains("shorten"));
    assert!(refused(NewDecision { options: vec![option("Yes", ""), option("No", &"x".repeat(201))], ..choice("Which?") }).contains("shorten"));
    assert!(refused(NewDecision { waits: "x".repeat(121), ..choice("Which?") }).contains("shorten"));
    assert!(refused(NewDecision { card: Some(Uuid::new_v4()), ..choice("Which?") }).contains("board"));
    assert!(store.open_decisions(project).unwrap().is_empty(), "nothing is kept of a refused one");

    // As long as each may be, on one line and with nothing in it that ends a quotation.
    let long = NewDecision {
        question: format!("{}\n \u{201c}x\u{201d}", "x".repeat(396)),
        options: vec![option(&"x".repeat(60), &"y".repeat(200)), option("No", "")],
        card: Some(cards[0]),
        waits: "x".repeat(120),
        ..NewDecision::default()
    };
    assert_eq!(store.put_decision(project, &long).unwrap().0.question, format!("{} 'x'", "x".repeat(396)));
    // A question open already is that one, as it was put.
    let first = put_to_owner(&store, project, "Which database?");
    let again = NewDecision { options: vec![option("A", ""), option("B", "")], ..choice(" which  DATABASE? ") };
    assert_eq!(store.put_decision(project, &again).unwrap(), (first.clone(), false));
    for number in 3..=8 {
        put_to_owner(&store, project, &format!("Question {number}?"));
    }
    assert!(refused(choice("Question 9?")).starts_with('8'));
    // One in another's place is none more, and no second one of a question that is open.
    assert!(refused(NewDecision { replaces: Some(first.id.clone()), ..choice("Question 3?") }).contains("open already"));
    assert!(store.put_decision(project, &NewDecision { replaces: Some(first.id), ..choice("Which database, then?") }).unwrap().1);
    assert_eq!(store.open_decisions(project).unwrap().len(), 8);

    // The newest hundred closed ones are kept, and one the Director was not told of whatever its age.
    let (other, count) = (Uuid::new_v4(), |project: Uuid| -> i64 {
        store.db.lock().unwrap().query_row("SELECT COUNT(*) FROM decisions WHERE project_id = ?1", [project.to_string()], |row| row.get(0)).unwrap()
    });
    let mut oldest = Vec::new();
    for number in 0..105 {
        let kept = put_to_owner(&store, other, &format!("Question {number}?"));
        store.settle_in_words(other, &kept.id, "Postgres", "Robin").unwrap();
        let db = store.db.lock().unwrap();
        db.execute("UPDATE decisions SET settled_at = ?1, heard = ?2 WHERE id = ?3", params![number, number != 0, kept.id]).unwrap();
        oldest.push(kept.id);
    }
    assert_eq!(count(other), 101);
    assert!(store.decision(&oldest[0], other).unwrap().unwrap().unheard);
    assert_eq!((store.decision(&oldest[1], other).unwrap(), store.settled_decisions(other, 200).unwrap().len()), (None, 101));
    assert_eq!(count(project), 9, "eight open and the one replaced");
}

/// The settled ones of every project of the machine, as an App lists them, with where to change each.
#[tokio::test]
async fn settled_decisions_are_listed_newest_first() {
    let store = CardStore::open(":memory:").unwrap();
    let (shop, till) = (Uuid::new_v4(), Uuid::new_v4());
    let listed = [(shop, "Shop"), (till, "Till")].map(|(id, name)| ProjectInfo { id, name: name.into(), harness: Harness::Claude, access: Access::EditFolder, busy: false, director: true });
    store.describe(Uuid::new_v4(), "DESK", &listed).unwrap();
    let director = store.open_director(shop).unwrap();
    let list = || async {
        let (status, listed) = store.call("GET", "/v1/decisions", None).await;
        assert_eq!(status, 200);
        listed.as_array().unwrap().clone()
    };
    assert!(list().await.is_empty());
    let first = put_to_owner(&store, shop, "Which database?");
    let second = put_to_owner(&store, till, "Which colour?");
    let third = put_to_owner(&store, shop, "Which font?");
    let taken_back = put_to_owner(&store, shop, "Which size?");
    put_to_owner(&store, shop, "Still open?");
    store.withdraw_decision(shop, &taken_back.id, "The brand page says.").unwrap();
    for (at, project, decision) in [(100, shop, &first), (300, till, &second), (200, shop, &third)] {
        store.settle_in_words(project, &decision.id, "Postgres", "Robin").unwrap();
        store.db.lock().unwrap().execute("UPDATE decisions SET settled_at = ?1 WHERE id = ?2", params![at, decision.id]).unwrap();
    }
    let ids: Vec<String> = list().await.iter().map(|decision| decision["id"].as_str().unwrap().to_string()).collect();
    assert_eq!(ids, [second.id.clone(), third.id, first.id.clone()], "neither an open one nor one taken back");
    // Changed, it is the newest, and says what it was.
    store.settle_in_words(shop, &first.id, "Stay on SQLite", "Robin").unwrap();
    let listed = list().await;
    let options = json!([{ "label": "Postgres", "description": "What the reports use" }, { "label": "Stay on SQLite", "description": "" }]);
    let settled_at = listed[0]["settled_at"].as_i64().unwrap();
    assert!(settled_at > 300);
    assert_eq!(
        listed[0],
        json!({ "id": first.id, "question": "Which database?", "options": options, "created_at": first.created_at, "project_id": shop, "project_name": "Shop",
                "machine_name": "DESK", "answer": "Stay on SQLite", "was": "Postgres", "how": "words", "by": "Robin", "settled_at": settled_at, "director": director })
    );
    // Till's Director is off, so there is no Card to change it on.
    assert_eq!((&listed[1]["id"], listed[1].get("director"), listed[1].get("was")), (&json!(second.id), None, None));
    assert_eq!(store.settled_decisions(shop, 1).unwrap()[0].id, first.id);
}

/// An App keeps the newer of two copies of a Card, so every change to a decision makes its Director's Card newer, and
/// says that something changed.
#[tokio::test]
async fn a_change_to_a_decision_makes_its_card_newer() {
    let (store, project) = store_with_project();
    let talk = director_talk(&store, project).await;
    let agent = store.create_agent_card(project, "Coupons", None, None).unwrap();
    let revision = std::cell::Cell::new(0);
    let long_ago = || {
        store.db.lock().unwrap().execute("UPDATE cards SET updated_at = 1", []).unwrap();
        revision.set(store.revision());
    };
    let newer = |what: &str| {
        let at = |card: Uuid| -> i64 { store.db.lock().unwrap().query_row("SELECT updated_at FROM cards WHERE id = ?1", [card.to_string()], |row| row.get(0)).unwrap() };
        assert!(at(talk.card) > 1 && store.revision() > revision.get(), "{what}");
        assert_eq!(at(agent), 1, "{what} is no news of another conversation");
        long_ago();
    };
    long_ago();
    let first = put_to_owner(&store, project, "Which database?");
    newer("put");
    let kept = store.put_decision(project, &NewDecision { replaces: Some(first.id), ..choice("Which one?") }).unwrap().0;
    newer("replaced");
    let (_, _, signed) = talk.decides(&kept.id, "Postgres").await;
    newer("pressed");
    store.acknowledge(signed.instruction.id).unwrap();
    newer("back again");
    let (_, _, signed) = talk.decides(&kept.id, "Postgres").await;
    long_ago();
    store.settle_press(project, signed.instruction.id, "Postgres", true, "Robin").unwrap().unwrap();
    newer("settled");
    store.decisions_heard(&store.unheard_decisions(project).unwrap()).unwrap();
    store.settle_in_words(project, &kept.id, "Stay on SQLite", "Robin").unwrap();
    newer("changed");
    let last = put_to_owner(&store, project, "Which colour?");
    long_ago();
    store.withdraw_decision(project, &last.id, "Blue.").unwrap();
    newer("taken back");
}

/// Which decision was on the screen is for the Director alone: the conversation shows the words, and is named by them.
#[tokio::test]
async fn a_message_about_a_decision_is_shown_without_its_line() {
    use unimatrix_protocol::{about_note, LISTENING_NOTE};
    let talk = Talk::new().await;
    let about = about_note(&format!("decision-{}", Uuid::new_v4()));
    assert_eq!(talk.press(InstructionKind::Message, &about).await.0, 400, "nothing was said");
    let (status, detail, signed) = talk.press(InstructionKind::Message, &format!("Postgres, I think.\n\n{about}\n\n{LISTENING_NOTE}")).await;
    assert_eq!(status, 200, "{detail}");
    assert_eq!(detail["messages"][0]["text"], format!("Postgres, I think.\n\n{LISTENING_NOTE}"));
    assert_eq!(detail["card"]["title"], "Postgres, I think.");
    assert!(signed.text.contains(&about), "what was signed is as it was");
}

/// A database from before decisions gains their table, and keeps what is in it when it is opened again.
#[test]
fn a_database_from_before_decisions_gains_them() {
    let file = StoreFile::new();
    let project = Uuid::new_v4();
    file.open().db.lock().unwrap().execute_batch("DROP TABLE decisions").unwrap();
    let kept = {
        let store = file.open();
        assert!(store.open_decisions(project).unwrap().is_empty());
        put_to_owner(&store, project, "Which database?")
    };
    assert_eq!(file.open().open_decisions(project).unwrap(), [kept]);
}
