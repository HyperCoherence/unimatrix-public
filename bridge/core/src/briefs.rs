//! Briefs for the board's cards. The user's notes on a card, spoken or typed, become a brief the
//! project's agent can carry out on its own. Opus 5.5 writes it through Claude Code on this
//! machine, read only, in the project's folder, so names come out right, and leaves no session
//! behind. A machine without Claude Code has Codex write it the same way, and one with neither,
//! Gemini: a conversation of its own, held read only as every conversation is before Proceed, in
//! a folder of the Bridge Service's, so the conversation Gemini keeps is never one of the project's.
//! A writer that fails, such as one logged out or out of usage, hands over to the next one found.

use anyhow::{anyhow, Result};
use serde_json::Value;
use std::{future::Future, process::Stdio, time::Duration};
use tokio::{io::AsyncWriteExt, process::Command as Process, sync::mpsc};
use unimatrix_cards::TaskNote;
use unimatrix_protocol::{Access, AskKind, Harness, Who};
use uuid::Uuid;

use crate::{agent, harness, run_folder::RunFolder};

/// How long a brief may take before it is given up on. Opus usually takes twenty to thirty seconds.
const WRITING: Duration = Duration::from_secs(180);

/// What the writer is asked, naming whose notes they are when that is known.
fn ask(who: &Who) -> String {
    let (asking, notes) = match who.name() {
        Some(name) => (name.to_string(), format!("the notes {name} gave for this card")),
        None => ("anyone".to_string(), "the notes for this card".to_string()),
    };
    format!("You write the brief for one card on a project's task board. The project's coding agent will carry out the brief later, on its own, without asking {asking} first, so the brief must say what to do and what is decided.

Below are {notes}, oldest first, as they were spoken or typed, and the brief so far, if there is one. Write the brief again from all of it: the newest note wins where they disagree. {LOOK}

Answer with the brief only, in Markdown, no preamble:
- a first line of up to ten words saying what will change;
- then a few short paragraphs or bullets: what to do, why, what is decided, and anything still open as a question;
- if the notes say when or how often it should run, such as a reminder, a check or a job to repeat, a last line giving the times in one of these forms: Schedule: 2026-12-10 09:00, Schedule: daily 07:30, Schedule: weekdays 07:30, Schedule: mon wed fri 18:00 or Schedule: every 3 hours.")
}

/// What the writer is given: the notes, oldest first, and the brief so far.
pub fn prompt(title: &str, notes: &[TaskNote], brief: &str, who: &Who) -> String {
    let mut text = format!("{}\n\n## Card\n\n{}\n\n## Notes\n\n", ask(who), title.trim());
    for (number, note) in notes.iter().enumerate() {
        let how = if note.spoken { "spoken" } else { "typed" };
        text.push_str(&format!("{}. ({how}) {}\n", number + 1, note.text.trim()));
    }
    if notes.is_empty() {
        text.push_str("(none: write the brief from the card's title)\n");
    }
    text.push_str("\n## Brief so far\n\n");
    text.push_str(if brief.trim().is_empty() { "(none yet)" } else { brief.trim() });
    text.push('\n');
    text
}

/// What the writer is told it may do with the project's files, and what it is told instead on a shared project.
const LOOK: &str = "You may look at the project's files to get names right, but change nothing.";
const NO_LOOK: &str = "Write it from the notes alone: you have no tools.";
/// What Claude Code is told where it starts without the project's own settings, and so without its rules.
const LOOK_FIRST: &str = "Read CLAUDE.md and AGENTS.md in the project's folder first, if they are there. You may look at the project's other files to get names right, but change nothing.";

/// Writes a brief from `prompt`, which goes to the program on its input, never on its command line.
/// Claude Code, Codex and Gemini are tried in that order, those found on this machine. On a project shared
/// with other people, whose notes could ask for files that aren't theirs, only Claude Code writes it, with
/// no tools and no MCP servers, since only it can be kept from reading anything.
async fn admit(engine: &crate::engine::Engine, writer: Harness) -> Result<(), Failure> {
    let model = (writer == Harness::Claude).then_some("opus");
    loop {
        match engine.quota(writer, model) {
            crate::usage::Admission::Pending => tokio::time::sleep(std::time::Duration::from_millis(100)).await,
            crate::usage::Admission::Low(why) => return Err(Failure::Failed(why)),
            _ => return Ok(()),
        }
    }
}

/// Whether Claude Code may write with the project's own settings: the owner trusts what they would have it run. Where they
/// don't, the next conversation there puts the question, not a brief.
fn own_settings(engine: &crate::engine::Engine, project: Uuid) -> bool {
    engine.store.project(project).ok().flatten().is_some_and(|project| engine.may_start_with_its_own(&project, None, Harness::Claude))
}

pub async fn write(project: Uuid, folder: &str, prompt: String, shared: bool, engine: crate::engine::Engine) -> Result<String> {
    if shared {
        if !harness::is_available(Harness::Claude) {
            return Err(anyhow!("on a shared project only Claude Code writes briefs, and it was not found on this machine"));
        }
        admit(&engine, Harness::Claude).await.map_err(|failure| match failure {
            Failure::Failed(why) => anyhow!("Claude Code: {why}"),
            Failure::TookTooLong => anyhow!("Claude Code: it took too long"),
        })?;
        // Attaching a file named after an @ takes Claude Code no tool, so having none doesn't keep it from that.
        let prompt = crate::mentions::broken_up(folder, &prompt.replace(LOOK, NO_LOOK));
        // Its hooks would run all the same, without tools and servers.
        let own_settings = own_settings(&engine, project);
        return first_written(&[Harness::Claude], |_| written(write_with_program(Harness::Claude, folder, prompt.clone(), true, own_settings))).await;
    }
    let found: Vec<Harness> = Harness::ALL.into_iter().filter(|writer| harness::is_available(*writer)).collect();
    first_written(&found, |writer| {
        let engine = &engine;
        let prompt = prompt.clone();
        async move {
            admit(engine, writer).await?;
            let own_settings = writer != Harness::Claude || own_settings(engine, project);
            attempt(writer, folder, prompt, own_settings, &engine.run_folder).await
        }
    }).await
}

/// Why a writer gave no brief.
#[derive(Debug)]
enum Failure {
    /// It failed or answered with nothing, so the next one tries.
    Failed(String),
    /// It ran out of time. The next one does not try, or the card would wait as long again.
    TookTooLong,
}

/// Tries the writers found, in order, until one writes the brief. A failure hands over to the next;
/// running out of time ends it. When none writes it, the error names each one tried and why.
async fn first_written<F, Fut>(found: &[Harness], mut attempt: F) -> Result<String>
where
    F: FnMut(Harness) -> Fut,
    Fut: Future<Output = Result<String, Failure>>,
{
    if found.is_empty() {
        return Err(anyhow!("none of Claude Code, Codex or Gemini was found on this machine"));
    }
    let mut reasons = Vec::new();
    for &writer in found {
        match attempt(writer).await {
            Ok(brief) => return Ok(brief),
            Err(Failure::Failed(reason)) => reasons.push(format!("{}: {reason}", name(writer))),
            Err(Failure::TookTooLong) => {
                reasons.push(format!("{}: it took too long", name(writer)));
                break;
            }
        }
    }
    Err(anyhow!(reasons.join("; ")))
}

/// The writer's name as the user knows it.
fn name(writer: Harness) -> &'static str {
    writer.name()
}

/// One writer's go at the brief. `run_folder` has the folder Gemini starts in.
async fn attempt(writer: Harness, folder: &str, prompt: String, own_settings: bool, run_folder: &RunFolder) -> Result<String, Failure> {
    match writer {
        Harness::Agy => written(write_with_gemini(folder, prompt, run_folder)).await,
        Harness::Claude | Harness::Codex => written(write_with_program(writer, folder, prompt, false, own_settings)).await,
    }
}

/// A writer's answer, which must be a brief.
async fn written(writing: impl Future<Output = Result<String, Failure>>) -> Result<String, Failure> {
    let brief = writing.await?;
    let brief = brief.trim().to_string();
    if brief.is_empty() {
        return Err(Failure::Failed("it answered with nothing".into()));
    }
    Ok(brief)
}

/// The last thing a program said on its error output, to say why it failed.
fn last_said(stderr: &[u8]) -> String {
    let said = String::from_utf8_lossy(stderr);
    let line = said.lines().map(str::trim).rfind(|line| !line.is_empty()).unwrap_or("it gave no answer");
    line.chars().take(200).collect()
}

/// Has Claude Code (Opus) or Codex write the brief in one run, read only, in the project's folder. Claude Code
/// without tools reads nothing at all, and without `own_settings` it runs nothing the project brings.
async fn write_with_program(writer: Harness, folder: &str, prompt: String, without_tools: bool, own_settings: bool) -> Result<String, Failure> {
    let look_first = writer == Harness::Claude && !own_settings && !without_tools;
    let prompt = if look_first { prompt.replace(LOOK, LOOK_FIRST) } else { prompt };
    let (program, mut args) = harness::resolve(writer).map_err(|error| Failure::Failed(format!("{error:#}")))?;
    // Codex writes its last message to a file, which goes when the brief is read.
    let answer = std::env::temp_dir().join(format!("unimatrix-brief-{}.md", uuid::Uuid::new_v4()));
    match writer {
        Harness::Claude => {
            args.extend(["-p", "--model", "opus", "--permission-mode", "plan", "--no-session-persistence", "--output-format", "json"].map(str::to_string));
            if without_tools {
                args.extend(["--tools", "", "--strict-mcp-config"].map(str::to_string));
            }
            if !own_settings {
                args.extend(agent::WITHOUT_ITS_OWN.map(str::to_string));
            }
        }
        Harness::Codex => {
            args.extend(["exec", "--ephemeral", "--skip-git-repo-check", "-s", "read-only", "-o"].map(str::to_string));
            args.push(answer.to_string_lossy().into_owned());
            args.push("-".to_string());
        }
        Harness::Agy => unreachable!("Gemini writes in a conversation of its own"),
    }
    let mut command = Process::new(program);
    command
        .args(args)
        .current_dir(folder)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .env_remove("CLAUDECODE")
        .env_remove("CLAUDE_CODE_ENTRYPOINT")
        .kill_on_drop(true);
    #[cfg(windows)]
    command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    let mut child = command.spawn().map_err(|error| Failure::Failed(format!("it could not start: {error}")))?;
    let mut stdin = child.stdin.take().expect("piped");
    stdin.write_all(prompt.as_bytes()).await.map_err(|error| Failure::Failed(format!("it could not be given the notes: {error}")))?;
    drop(stdin);
    let output = match tokio::time::timeout(WRITING, child.wait_with_output()).await {
        Ok(Ok(output)) => output,
        Ok(Err(error)) => return Err(Failure::Failed(format!("it stopped: {error}"))),
        Err(_) => {
            let _ = std::fs::remove_file(&answer);
            return Err(Failure::TookTooLong);
        }
    };
    match writer {
        Harness::Claude => {
            let answer: Value = serde_json::from_slice(&output.stdout).map_err(|_| Failure::Failed(last_said(&output.stderr)))?;
            if answer["is_error"].as_bool().unwrap_or(false) {
                let why = answer["result"].as_str().map(str::trim).filter(|why| !why.is_empty()).unwrap_or("it failed");
                return Err(Failure::Failed(why.to_string()));
            }
            Ok(answer["result"].as_str().unwrap_or_default().to_string())
        }
        Harness::Codex => {
            let written = std::fs::read_to_string(&answer).unwrap_or_default();
            let _ = std::fs::remove_file(&answer);
            if written.trim().is_empty() && !output.status.success() {
                return Err(Failure::Failed(last_said(&output.stderr)));
            }
            Ok(written)
        }
        Harness::Agy => unreachable!("Gemini writes in a conversation of its own"),
    }
}

/// Has Gemini write the brief in a conversation of its own, started in a folder of the Bridge Service's
/// and told where the project is: it reads the project's files there, and every step that could change
/// something is refused, as before any Proceed. In plan mode it may write the brief as its plan, which
/// is then the brief.
async fn write_with_gemini(folder: &str, prompt: String, run_folder: &RunFolder) -> Result<String, Failure> {
    let place = run_folder.folder("briefs").map_err(|error| Failure::Failed(format!("it had no folder to work in: {error}")))?;
    let settings = agent::Settings {
        harness: Harness::Agy,
        folder: place.to_string_lossy().into_owned(),
        access: Access::ReadOnly,
        session_id: None,
        model: None,
        effort: None,
        idle: WRITING,
        vault: None,
        board: None,
        room: None,
        directors_agent: false, director: None,
        person: Who::default(),
        // It starts in a folder of the Bridge Service's, where no project brings anything.
        own_settings: true,
    };
    let (events_tx, mut events) = mpsc::unbounded_channel();
    let commands = agent::start(settings, events_tx).map_err(|error| Failure::Failed(format!("it could not start: {error:#}")))?;
    let text = format!("{prompt}\nThe project's folder is {folder}. Read its files there by their full paths; your own folder is not the project.");
    commands.send(agent::Command::Say { text, model: None }).map_err(|_| Failure::Failed("it stopped before it answered".into()))?;
    let answered = async {
        let (mut last, mut plan_follows, mut ended) = (String::new(), false, None);
        while let Some(event) = events.recv().await {
            match event {
                agent::Event::Message(text) => last = text,
                agent::Event::PlanFollows => plan_follows = true,
                agent::Event::Asked(ask) => match ask.kind {
                    AskKind::Plan { plan } => return Ok(plan),
                    _ => return Err(Failure::Failed("it asked a question instead".into())),
                },
                agent::Event::TurnEnded { final_message } if !plan_follows => return Ok(if final_message.trim().is_empty() { last } else { final_message }),
                agent::Event::TurnEnded { final_message } => ended = Some(final_message),
                agent::Event::Failed(reason) => return Err(Failure::Failed(reason)),
                agent::Event::Interrupted | agent::Event::Closed => break,
                _ => {}
            }
        }
        ended.ok_or_else(|| Failure::Failed("it stopped before it answered".into()))
    };
    let brief = tokio::time::timeout(WRITING, answered).await.map_err(|_| Failure::TookTooLong)??;
    drop(commands);
    Ok(brief)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_writer_gets_every_note_in_order_and_the_brief_so_far() {
        let notes = [
            TaskNote { text: "say why a coupon failed".into(), spoken: true, at: 1 },
            TaskNote { text: "keep the old message for unknown codes".into(), spoken: false, at: 2 },
        ];
        let asked = prompt("Coupon errors", &notes, "", &Who::named(Some("Robin")));
        assert!(asked.contains("1. (spoken) say why a coupon failed\n2. (typed) keep the old message for unknown codes"));
        assert!(asked.contains("(none yet)") && asked.contains("## Card\n\nCoupon errors"));
        assert!(asked.contains("without asking Robin first") && asked.contains("the notes Robin gave"), "{asked}");
        assert!(prompt("Coupon errors", &notes, "Say why.", &Who::default()).ends_with("Say why.\n"));
        for who in [Who::named(Some("Robin")), Who::default()] {
            assert!(!prompt("Coupon errors", &notes, "", &who).to_lowercase().contains("the user"), "never the user");
        }
    }

    #[tokio::test]
    async fn a_low_writer_hands_over_before_invoking_a_program() {
        let dir = tempfile::tempdir().unwrap();
        let mut engine = crate::engine::Engine::open(dir.path()).unwrap();
        let at = crate::engine::now();
        engine.usage = crate::usage::Usage::offline(at);
        engine.usage.sample(Harness::Claude, 9, at);
        engine.usage.sample(Harness::Codex, 10, at);
        let answer = first_written(&[Harness::Claude, Harness::Codex], |writer| {
            let engine = &engine;
            async move { admit(engine, writer).await?; Ok(writer.as_str().to_string()) }
        }).await.unwrap();
        assert_eq!(answer, "codex");
    }

    #[tokio::test]
    async fn a_writer_that_fails_hands_over_to_the_next_one_found() {
        let mut tried = Vec::new();
        let written = first_written(&Harness::ALL, |writer| {
            tried.push(writer);
            std::future::ready(match writer {
                Harness::Claude => Err(Failure::Failed("usage limit reached".into())),
                _ => Ok(format!("written by {}", name(writer))),
            })
        })
        .await;
        assert_eq!(written.unwrap(), "written by Codex");
        assert_eq!(tried, [Harness::Claude, Harness::Codex], "Gemini was not needed");
        // Only the writers found are tried.
        let written = first_written(&[Harness::Agy], |writer| std::future::ready(Ok(format!("written by {}", name(writer))))).await;
        assert_eq!(written.unwrap(), "written by Gemini");
    }

    #[tokio::test]
    async fn a_writer_that_takes_too_long_does_not_hand_over() {
        let mut tried = Vec::new();
        let written = first_written(&Harness::ALL, |writer| {
            tried.push(writer);
            std::future::ready(Err(Failure::TookTooLong))
        })
        .await;
        assert_eq!(written.unwrap_err().to_string(), "Claude Code: it took too long");
        assert_eq!(tried, [Harness::Claude], "the card is not kept waiting again");
    }

    #[tokio::test]
    async fn when_every_writer_fails_the_card_says_why_for_each() {
        let written = first_written(&[Harness::Codex, Harness::Agy], |writer| {
            std::future::ready(Err(Failure::Failed(match writer {
                Harness::Codex => "not logged in".into(),
                _ => "no model".into(),
            })))
        })
        .await;
        assert_eq!(written.unwrap_err().to_string(), "Codex: not logged in; Gemini: no model");
        let none = first_written(&[], |_| std::future::ready(Ok(String::new()))).await;
        assert_eq!(none.unwrap_err().to_string(), "none of Claude Code, Codex or Gemini was found on this machine");
    }

    #[test]
    fn a_failure_is_told_by_the_last_thing_the_program_said() {
        assert_eq!(last_said(b"starting\nError: not logged in\n\n"), "Error: not logged in");
        assert_eq!(last_said(b""), "it gave no answer");
    }

    /// Writes a brief through the real Gemini, as a machine without Claude Code or Codex does, reading
    /// the project's files by their paths: `cargo test -p unimatrix-bridge-core -- --ignored live_gemini_brief --nocapture`
    #[tokio::test]
    #[ignore = "starts a real Gemini session"]
    async fn live_gemini_brief_is_written_from_the_project_and_changes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("cart.ts"), "export function couponError(code: string) { return 'Invalid code'; }\n").unwrap();
        let notes = vec![TaskNote { text: "the coupon error in the cart just says invalid code, it should say why, like expired".into(), spoken: true, at: 1 }];
        let data = tempfile::tempdir().unwrap();
        let brief = attempt(Harness::Agy, &dir.path().to_string_lossy(), prompt("Coupon errors", &notes, "", &Who::default()), true, &RunFolder::of(data.path())).await.unwrap();
        println!("{brief}");
        assert!(brief.to_lowercase().contains("expired"), "{brief}");
        assert!(brief.contains("couponError"), "it read the project to get names right: {brief}");
        let files: Vec<_> = std::fs::read_dir(dir.path()).unwrap().flatten().map(|entry| entry.file_name()).collect();
        assert_eq!(files.len(), 1, "nothing was written in the folder: {files:?}");
        let homes = crate::sessions::Homes::of_user();
        assert!(crate::sessions::list(&homes, Harness::Agy, &dir.path().to_string_lossy()).is_empty(), "no conversation of the project's");
    }

    /// Writes a brief with Opus 5.5 through the real Claude Code, from two notes, then improves it
    /// from a third: `cargo test -p unimatrix-bridge-core -- --ignored live_brief --nocapture`
    #[tokio::test]
    #[ignore = "starts a real Claude Code session"]
    async fn live_brief_is_written_and_improved() {
        let (dir, data) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let run_folder = RunFolder::of(data.path());
        let mut notes = vec![
            TaskNote { text: "the coupon error in the cart just says invalid code, it should say why, like expired".into(), spoken: true, at: 1 },
            TaskNote { text: "keep the old message for codes that don't exist at all".into(), spoken: false, at: 2 },
        ];
        let started = std::time::Instant::now();
        let first = attempt(Harness::Claude, &dir.path().to_string_lossy(), prompt("Coupon errors", &notes, "", &Who::default()), true, &run_folder).await.unwrap();
        println!("{first}\n--- in {:.1} s", started.elapsed().as_secs_f32());
        assert!(first.to_lowercase().contains("expired"), "{first}");
        notes.push(TaskNote { text: "and show the expiry date in the message".into(), spoken: true, at: 3 });
        let started = std::time::Instant::now();
        let second = attempt(Harness::Claude, &dir.path().to_string_lossy(), prompt("Coupon errors", &notes, &first, &Who::default()), true, &run_folder).await.unwrap();
        println!("{second}\n--- in {:.1} s", started.elapsed().as_secs_f32());
        assert!(second.to_lowercase().contains("date"), "{second}");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0, "nothing was written in the folder");
        // Nor a session that would show in the project's Sessions.
        let folder = dir.path().to_string_lossy().into_owned();
        let named: String = folder.trim_end_matches(['\\', '/']).chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
        let homes = crate::sessions::Homes::of_user();
        let kept = homes.claude.unwrap().join("projects").join(named);
        let sessions = std::fs::read_dir(&kept).map(|entries| entries.flatten().filter(|entry| entry.path().extension().is_some_and(|ext| ext == "jsonl")).count()).unwrap_or(0);
        assert_eq!(sessions, 0, "no session was kept in {}", kept.display());
    }
}
