const root = document.getElementById("root");
const state = { session: null, view: "home", tab: "home", projectId: null, cards: [], projects: [], machines: [], sessions: null, spoken: null, spokenProject: "all", files: null, activity: [], me: null, openCard: null, detail: null, panel: false, busy: false, loaded: false, loadError: "", phone: false, pushAsked: false, hubVersion: null, models: null, loadingModels: false, voices: null, loadingVoices: false, secretUses: null, secretGrants: null, scheduled: null, decisionsTab: "waiting", decided: null, historyTab: "conversations", historyProject: "all", taskHistory: null, settingsTab: null, usage: [], update: null };

// A phone, or a window as small as one, gets the phone layout: a tab bar, one
// pane at a time, and sheets from the bottom. It is the same page and the same
// controls, with the same ids.
const phoneLayout = matchMedia("(max-width: 720px), (max-height: 520px)");
state.phone = phoneLayout.matches;
/** The field being typed in, if one has the focus. */
function focusedField() {
  const node = document.activeElement;
  return node?.matches?.("textarea, input:not([type=checkbox]):not([type=radio])") || node?.isContentEditable ? node : null;
}
/**
 * Takes the layout the window asks for. A tablet's keyboard leaves the window as low as a phone's, so while one of its
 * fields has the focus the desktop's layout stays, with what is being typed; it is looked at again once the field is left.
 */
function followLayout() {
  // Under a picture on a phone the window is larger for a while, so the layout is looked at once its bars are back.
  if (phoneLayout.matches === state.phone || layoutHeld()) return;
  if (phoneLayout.matches && state.session?.mobile && innerWidth > 720 && focusedField()) return;
  state.phone = phoneLayout.matches;
  // The page is made again; an open conversation takes it whole until it is opened again.
  shell.main = shell.panel = shell.talk = null;
  state.panel = false;
  if (state.session) render();
}
phoneLayout.addEventListener("change", followLayout);
addEventListener("resize", followLayout);
// The keyboard is down by then, so the window is as tall as it was.
addEventListener("focusout", () => setTimeout(followLayout, 600));
// The phone's sections, in the order of its tab bar. The desktop sidebar has the same ones, with
// each machine's projects listed under it. Home shows every machine and its agents on both.
const TABS = [["home", "Home"], ["decisions", "Decisions"], ["board", "Board"], ["whiteboard", "Whiteboard"], ["scheduled", "Scheduled"], ["rooms", "Rooms"], ["spoken", "Spoken"], ["history", "History"], ["files", "Files"]];
const TAB_LABEL = Object.fromEntries(TABS);
// A phone's tab bar has four words, so each fits with room to spare at a large text size. The sections a phone
// opens less often are under More, which is the current tab while one of them is showing.
const PHONE_TABS = [["home", "Home"], ["board", "Board"], ["decisions", "Decisions"], ["more", "More"]];
const MORE_TABS = ["rooms", "whiteboard", "scheduled", "spoken", "history", "files"];
const isIPhone = /iPhone|iPad|iPod/.test(navigator.userAgent);

// What a conversation is doing. A dot means its agent is working right now.
const STAGE = { drafting: "New", queued: "Queued", running: "Working", your_turn: "Your turn" };
const STAGE_DOT = { running: "blue pulse" };
const IN_MOTION = ["queued", "running"];
// What an agent is doing in its folder right now. Several may work in one folder at once, as many as its machine allows.
const WORKING = ["running"];
const NAV_TIP = { home: "What needs you, and what every agent is doing", decisions: "Everything that waits for you, and what you decided", board: "Each project's cards of work, from an idea to done", whiteboard: "Draw with the agent you talk to: it sees what you send and draws back", scheduled: "Cards that run at set times, on every project", rooms: "Agents on any of your machines, talking with you and each other", spoken: "Every line agents said aloud, who said it and when", history: "Every conversation, sessions started in a terminal, and card history", files: "Images agents sent, kept on this device", more: "Rooms, Whiteboard, Scheduled, Spoken, History and Files" };
const STAGE_TIP = {
  drafting: "Nothing has reached the Project Agent yet.",
  queued: "Waiting for room: this project has as many agents at work as its machine allows.",
  running: "The Project Agent is working. What you send reaches it after its current step.",
  your_turn: "The Project Agent has finished its turn, or waits for you.",
  history: "Closed. A message carries it on.",
};
const OUTCOME = { done: "Closed", failed: "Failed", cancelled: "Cancelled" };
// What the agent waits on, as Home and the conversation say it.
const ASKING = { question: "Asks you", plan: "Wants to proceed", permission: "Asks to run something", secret: "Asks for a secret" };

// A request for a secret waits on its Card, but it is the Bridge Service asking, not the agent talking: it has its own
// badge on Home and a panel of its own, and is never among what was said.
const isSecretAsk = (card) => card?.ask?.kind === "permission" && Boolean(card.ask.secret);
/** What a Card waits on, with a secret apart from what an agent asks to run. */
const askKind = (card) => isSecretAsk(card) ? "secret" : card?.ask?.kind;
/** Who holds the plan a Card waits on in the user's place, such as "Storefront Director", which answers its own agents' plans. */
const heldBy = (card) => (card?.ask && card.ask_with) || null;
/** What a phone says in place of the holder's whole name, which would leave the plan beside it no room. */
const WITH_DIRECTOR = "With Director";
/** What a phone says of an agent at work in a room, whose name is in the word's tooltip. */
const IN_A_ROOM = "In a room";

// A Director's open decisions wait beside whatever its Card asks, and hold no turn: it works on, and talking leaves them
// open. Everything that shows or answers what waits takes a copy of the Card with one thing as its `ask`, a decision too.

// The decisions settled from this page, each with when its Card changed by that. A read from before the press does not
// bring one back, while its machine, which refused the answer after all, does.
const settledHere = new Map();
/** A Card's open decisions, oldest first. A Bridge Service from before sends none. */
const decisionsOf = (card) => (card?.decisions ?? []).filter((decision) => !(card.updated_at < settledHere.get(decision.id)));
/** A copy of a Director's Card that asks one of its decisions, as a question of one part. */
const asDecision = (card, decision) => ({
  ...card, decisions: undefined, ask_with: undefined,
  ask: { id: decision.id, kind: "question", decision, questions: [{ id: "0", header: "", question: decision.question, options: decision.options ?? [], multiple: false }] },
});
/** All that waits on a Card, each on a copy of it: what its agent asks, then its open decisions. */
const waitingOn = (card) => [...(card?.ask ? [{ ...card, decisions: undefined }] : []), ...decisionsOf(card).map((decision) => asDecision(card, decision))];

// The one turned to in each conversation, by its Card: with Next, with Talk on Decisions, from Home, or by an alert.
const turnedTo = new Map();
const turnTo = (one) => { if (one?.ask) turnedTo.set(one.id, one.ask.id); };
/** The one of them on screen for its conversation: the one turned to, else the first that is no secret, else the first, else the Card. */
function shownOn(card) {
  const waiting = waitingOn(card);
  return waiting.find((one) => one.ask.id === turnedTo.get(card.id)) ?? waiting.find((one) => !isSecretAsk(one)) ?? waiting[0] ?? card;
}
/** All that waits for the user over every project: not a plan with its Director, nor what this App may not decide. */
const waitingAsks = () => state.cards.filter((card) => card.stage !== "history").flatMap(waitingOn).filter((one) => !heldBy(one) && mayDecide(one));
const waitingCount = () => waitingAsks().length;
/** A conversation's Card as this page knows it now: the open one's own, else as listed. */
const cardNow = (id) => (state.detail?.card.id === id ? state.detail.card : state.cards.find((card) => card.id === id));
/** Whom a decision is asked for, such as an agent on another project, as it stands beside its Director's name. */
const askedFor = (one) => (one.ask?.decision?.asker ? `for ${one.ask.decision.asker}` : null);

// ---- people on one project ---------------------------------------------------------------
// A machine's owner can share single projects with this App, each with a role: plan, proceed or allow.
// The machine checks every press; the App only leaves out what the role can't do, and says whom it waits for.

/** This App's role on a project someone shared with it, or null on one of its own, as on every machine from before. */
const roleOf = (projectId) => state.projects.find((project) => project.id === projectId)?.role ?? null;
const ownsProject = (projectId) => !roleOf(projectId);
const ownedProjects = () => state.projects.filter((project) => !project.role);
/** Whom a decision this App can't make waits for: the project's owner, by name. */
const ownerOf = (projectId) => state.projects.find((project) => project.id === projectId)?.owner_name || "the owner";

/** Whether only its project's owner writes in a conversation, as its machine says: it was given one of the owner's secrets. */
const onlyOwnerWrites = (card) => Boolean(card?.owner_writes);

/** Whether a message to a conversation is refused for that, saying so. */
function mayNotWriteTo(card) {
  if (!onlyOwnerWrites(card)) return false;
  const owner = ownerOf(card.project_id);
  showError(`${agentName(card)} used one of ${owner}'s secrets in this conversation, so only ${owner} can write in it. Start a new conversation.`);
  return true;
}

/** Whether an ask is the one whether to trust a project's own start-up commands. */
const asksTrust = (ask) => Boolean(ask?.id?.startsWith("trust-"));

/** Whether this App may make the decision a card waits on. A secret, Schedule, Trust and Always stay the owner's. */
function mayDecide(card) {
  const role = roleOf(card?.project_id);
  if (!role) return true;
  if (asksTrust(card.ask)) return false;
  switch (askKind(card)) {
    case "secret": return false;
    case "plan": return role !== "plan";
    case "permission": return card.ask.id?.startsWith("board-") ? role !== "plan" : role === "allow";
    default: return !onlyOwnerWrites(card);
  }
}

/** In place of a decision this App can't make on a project shared with it: whom it waits for. `closed` where it can't write either. */
function waitsFor(projectId, tile = false, closed = false) {
  const owner = ownerOf(projectId);
  return h("span", {
    class: "waits-for", id: tile ? null : "waits-for", "data-action": "waits", "data-project-id": projectId, "data-owner": owner,
    "data-tip": `Only ${owner} can decide this.${closed ? "" : " You can still talk it over."}`,
  }, `Waits for ${owner}`);
}

/** Beside a plan its Director answers in the user's place: who has it. Proceed stays beside it. */
function heldWith(card, tile = false) {
  const holder = heldBy(card);
  return h("span", {
    class: "waits-for", id: tile ? null : "held-with", "data-action": "held", "data-card": card.id, "data-holder": holder, "aria-label": `With ${holder}`,
    "data-tip": `${holder} answers this plan. You can still proceed it yourself.`,
  }, state.phone ? WITH_DIRECTOR : `With ${holder}`);
}
/** What each count counts, for its tooltip. */
const COUNT_TIP = {
  decisions: () => `Waiting for your answer: ${[...new Set(waitingAsks().map((one) => targetOf(one).projectName))].join(", ")}`,
  files: () => `${newFileCount()} new ${newFileCount() === 1 ? "image" : "images"} since you last looked`,
  scheduled: () => `${scheduledWaiting()} waiting for Schedule`,
  rooms: () => newMessages(allNewPosts()),
  more: () => [scheduledWaiting() ? COUNT_TIP.scheduled() : null, allNewPosts() ? COUNT_TIP.rooms() : null].filter(Boolean).join(", "),
};
/** A count beside its name. One entry of a list has its own words, `says`, for what it counts. */
const countBadge = (view, count, says = null) => count
  ? h("span", { class: "badge", "data-tip": says ?? COUNT_TIP[view]?.() ?? null, "aria-label": says }, count > 99 ? "99+" : count) : null;
// Follows a message the App turned into text from speech. The machine and the agent read the same words.
const TRANSCRIBED_NOTE = "(Transcribed from speech. It may contain recognition errors.)";
// Ends a typed message sent while Answers aloud is on here and not everything is muted, so its agent answers aloud as well.
const LISTENING_NOTE = "(The user is listening.)";
/** Says which decision a message is about. Its machine reads the line and keeps the message without it. */
const aboutNote = (id) => `(About ${id}.)`;

const api = (method, path, body) => invoke("api", { method, path, body: body ?? null });
/** Once the native side has said who this App is. There is no sign-in: the App registers its own key. */
const inside = () => Boolean(state.session);
const harnessName = (project) => HARNESS[project.harness] ?? project.harness;

// Home places cards freely only on a window wide enough for its three columns, so crossing that width makes it again.
let resizeQueued = false;
addEventListener("resize", () => {
  if (resizeQueued) return;
  resizeQueued = true;
  requestAnimationFrame(() => { resizeQueued = false; if (state.view === "home" && pageShown()) paint(); });
});

async function boot() {
  state.session = await invoke("session_info");
  watchWholeScreen();
  render();
  loadVoice();
  readUpdate();
  if (inside()) {
    loadUsage();
    // What this device last knew shows at once, while the machines are asked what changed since.
    showKept(await invoke("kept").catch(() => null));
    await loadAll();
    // Agents hear who said something, so the App asks once for the name of whoever uses it.
    if (state.projects.length) askName();
  }
  loadActivity();
}

/**
 * What this device last knew of its machines, shown the moment the App opens. It is only shown: what came while the
 * App was closed chimes, lights up or is put away only as the machines' own answers bring it, and those come next.
 */
function showKept(kept) {
  if (!kept?.machines?.length || state.loaded) return;
  Object.assign(state, { cards: kept.cards ?? [], projects: kept.projects ?? [], machines: kept.machines, scheduled: kept.scheduled ?? null, loaded: true });
  paint();
}

// The conversation last open. The App opens on Home, where the user picks whom to talk to.
const LAST_CONVERSATION = "unimatrix.last-conversation";

// One reading of everything at a time. Asked again meanwhile, as by a burst of changes, it reads once more after.
const loading = { now: null, again: false };

function loadAll() {
  if (loading.now) {
    loading.again = true;
    return loading.now;
  }
  loading.now = (async () => {
    try {
      do {
        loading.again = false;
        await loadEverything();
      } while (loading.again);
    } finally {
      loading.now = null;
    }
  })();
  return loading.now;
}

/**
 * Whether a copy of a conversation is at least as new as the one this page holds. A read that set out before a
 * press can arrive after the press's own answer, and must not bring back what the press changed.
 */
const notOlder = (copy, held) => !held || (copy?.updated_at ?? 0) >= (held.updated_at ?? 0);

/** The conversations as listed, each kept as this page holds it where that is newer. */
function newerCards(listed) {
  const held = new Map(state.cards.map((card) => [card.id, card]));
  // One made here a moment ago stays, though a read that set out before it was made does not list it.
  const ids = new Set(listed.map((card) => card.id));
  const made = state.cards.filter((card) => !ids.has(card.id) && Date.now() - (justMade.get(card.id) ?? 0) < 30_000);
  return [...made, ...listed.map((card) => (notOlder(card, held.get(card.id)) ? card : held.get(card.id)))];
}

// Conversations this page made, by id: when.
const justMade = new Map();

async function loadEverything() {
  // Something changed, perhaps a line said aloud. The agents at work are read before the lists, so it is heard sooner.
  followConversations(true);
  try {
    // The machines this App paired with, and whether each is online, come from the Task Hub. Cards and projects come from the machines themselves.
    const since = Date.now();
    const mark = board.mark;
    const [listed, listedProjects, machines, scheduled] = await Promise.all([api("GET", "/v1/cards"), api("GET", "/v1/projects"), api("GET", "/v1/machines"), api("GET", "/v1/scheduled")]);
    const cards = newerCards(listed);
    const projects = withPendingNextLocks(withPendingAgents(listedProjects, since), mark);
    const boardLock = (list) => list.find((project) => project.id === board.projectId)?.next_locked;
    const lockChanged = boardLock(state.projects) !== boardLock(projects);
    // Scheduled cards read across a press are older than what the press showed, which reads them again when it settles.
    const crossed = board.mark !== mark || board.pending.size > 0;
    const openBefore = openDecisions();
    Object.assign(state, { cards, projects, machines, loaded: true, loadError: "", ...(crossed ? {} : { scheduled }) });
    const openNow = openDecisions();
    dropGoneDrafts();
    dropGrownMachines();
    startClean();
    const open = state.openCard;
    if (open && !isFresh(open)) {
      const detail = await readCard(open);
      // Only while it is still the one open, and not older than what a press brought meanwhile.
      if (state.openCard === open && notOlder(detail.card, state.detail?.card.id === open ? state.detail.card : null)) takeDetail(detail);
    }
    // Each machine reads its sessions from disk, which is slow, so they are asked for only while they are shown, and nothing waits for them.
    if (state.view === "history" && state.historyTab === "conversations" && !state.openCard) loadSessions();
    const onDecisions = state.view === "decisions" && !state.openCard ? decisionsTab() : null;
    if (onDecisions === "secrets") loadSecretUses();
    if (onDecisions === "decided" || openBefore.some((id) => !openNow.includes(id))) loadDecided();
    if (state.view === "board" && !state.openCard) {
      if (lockChanged) showBoard();
      loadBoard(lockChanged);
    }
    if (state.view === "spoken" && !state.openCard) loadSpoken();
    if (machines.length) { askForAlerts(); retryAlerts(); loadVoices(); if (state.view === "files" || Date.now() - filesReadAt > FILES_EVERY) loadFiles(); }
    // Rooms are read too: an answer to the user is heard wherever they are, and Home shows agents asking each other.
    loadRooms();
    noteCards(cards);
  } catch (error) {
    // Before anything has loaded there is nothing to show but why, so it stays where the work would be.
    if (state.loaded) toast(error); else state.loadError = sentence(error);
  }
  paint();
  // The conversations the lists have just shown at work, and those whose turn has ended. The others were read above.
  followConversations();
}

/** Shows an error where it belongs: on the open Card, where it stays until the next try, or else for a moment. */
function showError(error) {
  if (state.openCard && hosts.notice?.isConnected) {
    showNotice(hosts.notice, error);
    hosts.notice.scrollIntoView?.({ block: "nearest" });
  } else toast(error);
}

function clearCardError() {
  if (hosts.notice) hosts.notice.hidden = true;
}

function isTyping() {
  const active = document.activeElement;
  return active && (active.tagName === "TEXTAREA" || active.tagName === "INPUT");
}

// `homeIds` are the keys of the tiles Home showed last, so a card that comes out is seen to settle into its place.
const shell = { sidebar: null, main: null, talk: null, sidebarSignature: "", mainSignature: "", homeIds: null };

/**
 * Whether a machine answers, by when this App last heard from it. A machine's own answers can be
 * copies kept from before, when nothing changed since, so the times inside them may be old.
 */
function machineOnline(machineId, fallback = true) {
  const machine = state.machines.find((m) => m.id === machineId);
  return machine ? Boolean(machine.online) : Boolean(fallback);
}

const projectOnline = (project) => machineOnline(project.machine_id, project.online);

function projectState(project) {
  if (!projectOnline(project)) return { dot: "offline", label: `Last seen ${ago(project.last_seen)}` };
  // Waiting for the user comes first, and a dot only means live or offline.
  if (projectWaits(project)) {
    // On a project shared with this App, a decision only its owner can make waits for them.
    const mine = ownsProject(project.id) || waitingAsks().some((one) => one.project_id === project.id);
    return { dot: null, label: mine ? "Waiting for you" : `Waiting for ${ownerOf(project.id)}` };
  }
  const working = project.busy || liveFor(project).some((item) => item.working && !decisionHolds(item.card_id));
  // Who asked whom is said, as in a room: an agent answering another, or waiting on another's answer.
  const { waitingOn, askedBy } = asksOf(project);
  if (working) return { dot: "blue pulse", label: askedBy.length ? `Answering ${joinNames(askedBy)}` : "Working", activity: askedBy.length ? "asked" : "working" };
  if (waitingOn.length) return { dot: null, label: `Waiting on ${joinNames(waitingOn)}`, activity: "asking" };
  if (askedBy.length) return { dot: null, label: `Asked by ${joinNames(askedBy)}`, activity: "asked" };
  return { dot: null, label: "Ready" };
}

/** "A", "A and B", "A, B and C". */
const joinNames = (names) => names.length < 3 ? names.join(" and ") : `${names.slice(0, -1).join(", ")} and ${names.at(-1)}`;

function activeProjectId() {
  return state.openCard ? state.detail?.card.project_id ?? null : null;
}

/**
 * The project and machine a Card's work goes to, named as the sidebar names them.
 * These names are signed with every instruction, and the machine refuses one whose
 * names are not its own, so what is highlighted here is where the work lands.
 */
function targetOf(card) {
  const project = state.projects.find((p) => p.id === card.project_id);
  return { projectName: project?.name ?? card.project_name, machineName: project?.machine_name ?? card.machine_name };
}

/** The machine, if this App has not been paired with it. Such a machine refuses everything this App signs. */
function unpaired(machineId) {
  const machine = state.machines.find((m) => m.id === machineId);
  if (!machine) return null;
  // Both sides have to hold the other's keys: the machine lists this App, and this App kept the machine's.
  const paired = machine.linked_apps.includes(state.session?.app_id) && (state.session?.paired ?? []).includes(machineId);
  return paired ? null : machine;
}

function mayNotSendTo(machineId) {
  const machine = unpaired(machineId);
  if (machine) showError(`Pair this App with ${machine.name} first, in Settings.`);
  return Boolean(machine);
}

/** A short fingerprint of text, to notice when what is on screen has to change. */
function fingerprint(text) {
  let hash = 2166136261;
  for (let index = 0; index < text.length; index++) hash = Math.imul(hash ^ text.charCodeAt(index), 16777619);
  return hash >>> 0;
}

/** The name alone, unless the same name exists on another machine. */
function projectLabel(project) {
  const shared = state.projects.some((p) => p.id !== project.id && p.name === project.name);
  return shared ? `${project.name} (${project.machine_name})` : project.name;
}

function sidebarSignature() {
  return JSON.stringify([state.view, state.tab, activeProjectId(), state.openCard, Boolean(state.loaded),
    waitingCount(), newFileCount(), scheduledWaiting(), allNewPosts(),
    state.projects.map((p) => [p.id, p.name, p.harness, p.offered, p.machine_id, projectState(p), p.role, p.director, agentSwitches.has(p.id),
      // Its agents in the side menu, each under the one that started it, with their helpers, and one "+" is making. Their small orbs follow their steps by themselves.
      state.phone ? null : menuAgentsOf(p).map((card) => [card.id, agentLabel(card), card.spawned_by, waitsForUser(card.id), waitTip(p, card), workTip(liveOf(card), null), taskKey(card.task)]),
      // What it has at work in rooms and terminals, whose steps and orbs change in place too.
      state.phone ? null : menuWorkOf(p).map(({ key, name, lead, waits, live }) => [key, name, lead, waits, live ? liveKey(live) : null]),
      starting.has(`${FRESH}${p.id}`)]),
    state.machines.map((m) => [m.id, m.name, m.online, Boolean(unpaired(m.id))]), [...storedAway()], [...hiddenProjects()], selectedIds()]);
}

/**
 * What the page shows of a conversation and what its buttons act on, to notice when either changes. When it last changed
 * is left out, as only History shows that, by a row of its own.
 */
const conversationLook = (c) => [c.id, c.title, c.stage, c.outcome, c.project_name, waitingOn(c).map((one) => fingerprint(JSON.stringify(one.ask))).join(), shownOn(c).ask?.id, heldBy(c),
  c.plan_schedule ?? null, fingerprint(c.last_agent_message ?? ""), c.number, c.name, c.role, c.waits_for, onlyOwnerWrites(c), taskKey(c.task),
  c.harness, c.session_id, Boolean(c.terminal), c.agent_model, c.agent_effort, c.last_effort, c.spawned_by, Boolean(c.director_agent)];

/** What the page shows of a project and what its buttons act on, but how it stands. */
const projectLook = (p) => [p.id, p.name, p.harness, p.offered?.join() ?? null, p.machine_id, p.machine_name, p.access, p.director, p.shared, p.role, p.owner_name, p.agent_model, p.agent_effort];

/** What the page shows of an agent at work, but its step, which changes in place. */
const activityLook = (item) => [liveKey(item), item.working, item.waiting, item.title, item.card_id, item.effort, helpersOf(item).map((helper) => helper.id).join(), Boolean(item.waiting_for_helpers)];

function mainSignature() {
  return JSON.stringify([state.view, state.projectId, voice.devices, voice.micError, state.session?.demo, state.hubVersion, alerts.state, state.loaded, state.loadError,
    state.models, state.session?.models, state.session?.efforts, state.view === "settings" ? [settingsTab(), state.update?.on ?? null] : null,
    // Home shows nothing of a conversation in History, so one that changes there leaves it as it is.
    (state.view === "home" ? state.cards.filter((card) => card.stage !== "history") : state.cards).map(conversationLook),
    // Which agents have tiles, as conversations rest or are cleared, and which are rows in their parent's card. On a phone
    // also what is at work in rooms, by the room's name, and in terminals.
    state.projects.flatMap(state.phone ? phoneTiles : homeTiles).map((tile) => [tile.key, tile.work?.name, ...(tile.children ?? []).map((child) => child.id)]),
    state.projects.map((p) => [...projectLook(p), projectState(p)]),
    state.machines.map((m) => [m.id, m.name, m.online, m.online ? "" : ago(m.last_seen), Boolean(unpaired(m.id)), m.version, m.os]),
    state.sessions?.map((s) => [s.id, s.title, s.live, ago(s.updated_at), s.card_id, s.effort]),
    state.secretUses?.map((row) => [row.machine_id, row.at, row.name, row.what, row.count, since(row.at)]),
    state.secretGrants?.map((grant) => [grant.machine_id, grant.card_id, grant.name, grant.lasts, since(grant.at)]),
    // Which agents are at work, and which helpers each has. Their steps change in place, without repainting the page.
    state.activity.map(activityLook),
    homeWide(), [...storedAway()], [...hiddenProjects()],
    state.view === "home" && pageShown() ? homeLook() : null,
    state.view === "decisions" && !state.openCard ? decisionsLook() : null,
    state.view === "board" && !state.openCard ? boardLook() : null,
    state.view === "whiteboard" && !state.openCard ? whiteboardLook() : null,
    state.view === "scheduled" && !state.openCard ? scheduledLook() : null,
    // Who asks whom between agents, on the cards and in the sidebar.
    openAgentAsks().map((ask) => [ask.post_id, ask.asker, ask.asked, ask.asker_card ?? null, ask.asked_card ?? null]),
    state.view === "rooms" && !state.openCard ? roomsLook() : null,
    state.view === "history" && !state.openCard ? [
      workingCount(), waitingCount(), state.historyTab, state.historyProject,
      historyRows().map(({ at, card, session }) => (card ? [at, ago(at), card.id, openInTerminal(card)] : [at, ago(at), session.id])),
      state.taskHistory?.map((task) => [task.id, task.title, task.lane, task.done_at, task.archived_at, task.updated_at, task.project_id, task.project_name, task.harness, task.outcome, task.card_id, ago(task.done_at || task.archived_at || task.updated_at)]) ?? null] : null,
    state.view === "spoken" && !state.openCard ? spokenLook() : null,
    state.view === "files" && !state.openCard ? state.files?.map((file) => [file.id, file.caption, file.name, file.project_name, ago(file.created_at)]) : null,
    // A press on a card's decision shows grey until its machine answers.
    [...acting.keys()], [...stopping]]);
}

/** Refreshes on a timer without disturbing anything the user is doing. */
function paint() {
  if (!shell.main) return;
  // A reply that arrives in the conversation open is read there, and a post in the room open.
  markSeen();
  readOpenRoom();
  if (sidebarSignature() !== shell.sidebarSignature) paintSidebar();
  // A card being moved stays in the user's hand until it is dropped, and so does a stroke on the whiteboard.
  if (drag.card || board.dragging || (state.view === "whiteboard" && (wb.active || wb.editor))) return;
  if (document.querySelector(".scrim")) { refreshAskSheet(); refreshCardFacts(); refreshTaskSheet(); refreshDrawing(); return; }
  if (state.openCard && document.querySelector(".detail")) {
    paintDetail();
    // Beside the panel, Home stays live too.
    if (!state.panel) return;
  }
  // A tile's box keeps what is typed in it and where, so Home repaints around it. A box in the panel is not Home's.
  // So does an answer being typed on Decisions, whose list changes around it (patchDecisions).
  const around = state.view === "decisions" && !state.openCard;
  if (isTyping() && !around && !document.activeElement.dataset.keep && shell.main.contains(document.activeElement)) return;
  if (mainSignature() !== shell.mainSignature) paintMain(false);
}

function render(animate = false) {
  document.documentElement.classList.toggle("phone", state.phone);
  document.documentElement.classList.toggle("mobile", Boolean(state.session?.mobile));
  if (!inside()) return;
  if (!shell.main) {
    shell.main = h("section", { class: "main" });
    if (state.phone) {
      shell.sidebar = h("nav", { class: "tabbar", id: "tabbar", "aria-label": "Sections" });
      // A desktop window as narrow as a phone, such as one tiled at half a screen, keeps its own controls.
      replace(root, titleStrip(), h("div", { class: "shell" }, shell.main, shell.sidebar));
    } else {
      shell.sidebar = h("aside", { class: "sidebar", id: "sidebar" });
      // On a desktop one bar along the foot of every screen talks: the orb, whom it talks to and the box.
      shell.talk = talkBar();
      replace(root, titleStrip(), h("div", { class: "shell" }, shell.sidebar, sidebarEdge(), h("div", { class: "workspace" }, shell.main, shell.talk)));
      tellSidebarWidth();
    }
  }
  // Before the menu, which counts what is new in the rooms.
  readOpenRoom();
  paintSidebar();
  paintMain(animate);
}

/** The desktop window's own controls, and in its middle who speaks. A phone has only that, over its page. */
function titleStrip() {
  if (state.session?.mobile) return otherVoice.root;
  return h("div", { class: "titlestrip", "data-tauri-drag-region": "" }, otherVoice.root, updateHost, windowControls());
}

// Where the title strip shows that a newer version is out, before the window's controls. The strip lies over the page and
// takes its clicks, so it is in the strip, and it stays when the page is made again.
const updateHost = h("div", { id: "update-host" });
// The version this page asked a notification for. The native side sees to it that a version has only one on this computer.
let updateNotified = "";

/** Reads whether a newer version is out, shows it, and has it notified while notices are on. */
async function readUpdate() {
  state.update = await invoke("update_state").catch(() => null);
  const version = state.update?.offer?.version ?? "";
  if ((updateHost.firstChild?.dataset.version ?? "") !== version) replace(updateHost, updateButton(state.update));
  fillUpdate(state.update);
  paint();
  if (!version || version === updateNotified || !noticeOn()) return;
  updateNotified = version;
  invoke("notify_update").catch(() => {});
}

function paintMain(animate) {
  historyResize.disconnect();
  // What the conversation open says is read, so Home lets its card go once it is left.
  markSeen();
  shell.mainSignature = mainSignature();
  const wrap = (...content) => h("div", { class: `view ${animate ? `enter ${shell.direction}` : ""}` }, content.flat());
  shell.direction = "";
  // With no conversation open the bar's box is the one for the agents picked.
  paintTalk();
  // Where the orb was, for it to move from there to where it goes.
  const orbFrom = !state.phone && orbs.dock?.root.isConnected ? orbs.dock.button.getBoundingClientRect() : null;
  // The microphone is open for Settings' level only while its Voice tab is on screen.
  if (state.view !== "settings" || state.openCard || settingsTab() !== "voice") stopMeter();
  // A conversation takes the page, unless it sits in the panel beside Home.
  if (state.openCard && !state.panel) {
    const view = wrap(detailView());
    view.classList.add("card-view");
    replace(shell.main, view);
    shell.homeIds = null;
    placeOrb(orbFrom);
    // Its orb is on the page only now, so it is painted now. That also takes Home's light down.
    repaintOrb();
    takePlace();
    return;
  }
  const scrollers = () => [...shell.main.querySelectorAll(".page")];
  const offsets = scrollers().map((node) => [node.scrollTop, node.scrollLeft]);
  const active = document.activeElement;
  const historyFocus = !animate && active?.closest(".history-page") ? active : null;
  const focused = active?.dataset?.keep ? [active.dataset.keep, active.selectionStart, active.selectionEnd] : null;
  // So is every list in the page that scrolls by itself, by its name: it is made again too.
  const places = [...shell.main.querySelectorAll("[data-scroll]")].filter((node) => node.scrollTop || node.scrollLeft)
    .map((node) => [node.dataset.scroll, node.scrollTop, node.scrollLeft]);
  // The tiles Home shows now, by key: one that comes out, as its agent starts work or asks, settles into its place.
  const homeIds = state.view === "home" && !state.phone && state.loaded ? new Set(state.projects.flatMap(homeTiles).map((tile) => tile.key)) : null;
  const before = homeIds && shell.homeIds;
  // Where Home's cards are on screen, for those that make room to glide from.
  const cardsFrom = cardSpots();
  const patched = !animate && (patchDecisions() || patchHome());
  if (!patched) replace(shell.main, wrap(currentView()));
  shell.homeIds = homeIds;
  if (before && !lessMotion.matches) {
    for (const key of homeIds) if (!before.has(key)) tileElement(key)?.animate([{ opacity: 0, transform: "scale(0.96)" }, { opacity: 1, transform: "none" }], { duration: 280, easing: "cubic-bezier(0.2, 0.85, 0.25, 1)" });
  }
  for (const [name, top, left] of places) {
    const node = shell.main.querySelector(`[data-scroll="${CSS.escape(name)}"]`);
    if (node) [node.scrollTop, node.scrollLeft] = [top, left];
  }
  for (const box of shell.main.querySelectorAll("textarea[data-keep], .decision-entry .question-other-box")) if (box.value) fitBox(box);
  if (focused) {
    const box = shell.main.querySelector(`[data-keep="${focused[0]}"]`);
    box?.focus({ preventScroll: true });
    box?.setSelectionRange(focused[1], focused[2]);
  }
  if (!animate && !patched) scrollers().forEach((node, index) => { if (offsets[index]) [node.scrollTop, node.scrollLeft] = offsets[index]; });
  const page = shell.main.querySelector(".page");
  if (page?.classList.contains("history-page")) {
    if (historyFocus) {
      const key = ["data-history-id", "data-history-task", "data-session", "data-value", "id"].find((name) => historyFocus.hasAttribute(name));
      if (key) page.querySelector(`[${key}="${CSS.escape(historyFocus.getAttribute(key))}"]`)?.focus({ preventScroll: true });
    }
    page.addEventListener("scroll", updateHistoryFade, { passive: true });
    historyResize.observe(page);
    historyResize.observe(page.querySelector(".narrow"));
    updateHistoryFade();
  }
  // On a phone the large title gives way to a small one in the bar once it scrolls out of view.
  if (state.phone && page && !patched) {
    const follow = () => page.classList.toggle("scrolled", page.scrollTop > 34);
    page.addEventListener("scroll", follow, { passive: true });
    follow();
  }
  placeOrb(orbFrom);
  if (!state.phone) { spreadCards(cardsFrom); paintMoods(); }
  drawLights();
}

/**
 * On a desktop the one orb is large in the middle of Home while Home is on screen, beside the panel too, and
 * small at the start of the bar along the foot of the window everywhere else. `from` is where it was on screen:
 * it shrinks into the bar from there, or grows out of it.
 */
function placeOrb(from = null) {
  const ui = orbs.dock;
  if (state.phone || !shell.talk || !ui) return;
  const home = state.view === "home" && pageShown() ? shell.main.querySelector(".hub .presence") : null;
  const place = home ?? talk.root;
  if (ui.root.parentNode !== place) {
    if (home) home.append(ui.root); else talk.root.prepend(ui.root);
    // A step rising out of it stays where it rose.
    ui.tags.replaceChildren();
  }
  const shrinks = !home && ui.root.classList.contains("large");
  ui.root.classList.toggle("large", Boolean(home));
  countWorkers(ui);
  ui.orb.start();
  const to = ui.button.getBoundingClientRect();
  if (!from || lessMotion.matches || !to.width || (Math.abs(from.left - to.left) < 2 && Math.abs(from.top - to.top) < 2 && Math.abs(from.width - to.width) < 2)) return;
  const flight = { duration: 460, easing: "cubic-bezier(0.2, 0.85, 0.25, 1)" };
  ui.button.animate([
    { transformOrigin: "0 0", transform: `translate(${from.left - to.left}px, ${from.top - to.top}px) scale(${from.width / to.width})` },
    { transformOrigin: "0 0", transform: "none" },
  ], flight);
  // Into the bar the names beside it come in with it, all the way as clear of its edge as they stand there.
  if (shrinks) ui.root.querySelector(".orb-caption").animate([{ opacity: 0, transform: `translateX(${from.right - to.right}px)` }, { opacity: 1, transform: "none" }], flight);
}

function currentView() {
  if (state.view === "decisions") return decisionsView();
  if (state.view === "board") return boardView();
  if (state.view === "whiteboard") return whiteboardView();
  if (state.view === "scheduled") return scheduledView();
  if (state.view === "rooms") return roomsView();
  if (state.view === "spoken") return spokenView();
  if (state.view === "history") return historyView();
  if (state.view === "files") return filesView();
  if (state.view === "settings") return settingsView();
  return homeView();
}

function navigate(view, projectId = null) {
  markSeen();
  if (state.panel) closePanel(false);
  Object.assign(state, { view, projectId, openCard: null, detail: null });
  // The menu opens it on what waits, whichever of its tabs was looked at last.
  if (view === "decisions") state.decisionsTab = "waiting";
  if (TAB_LABEL[view]) {
    state.tab = view;
    leaveScreens();
  } else enterScreen();
  render(true);
  if (view === "spoken") loadSpoken();
  if (view === "board") loadBoard(true);
  if (view === "scheduled") loadScheduled(true);
  if (view === "rooms") loadRooms(true);
  if (view === "history") { loadTaskHistory(true); loadSessions(); }
  if (view === "files") { markFilesSeen(); loadFiles(); }
  if (view === "home") loadActivity();
  if (view === "settings") {
    loadHubVersion();
    // Named devices need the microphone allowed once, which Test asks for.
    if (!state.phone) loadDevices().catch(() => {});
  }
}

// ---- phone navigation ------------------------------------------------------------
// On a phone, every screen above a tab and every open sheet is an entry in the
// webview's history. Android's Back then closes it instead of the App, and the
// on-screen Back takes the same path.

const back = { entries: 0, quiet: 0, popping: false };

function enterScreen() {
  if (!state.phone) return;
  back.entries++;
  shell.direction = "forward";
  history.pushState({ entry: back.entries }, "");
}

/** Drops the screens above the tab, without anything reacting to it. */
function leaveScreens() {
  if (!back.entries) return;
  back.quiet++;
  history.go(-back.entries);
  back.entries = 0;
}

/** Drops one screen that was closed by a button rather than by Back. */
function leaveScreen() {
  if (!back.entries) return;
  back.entries--;
  back.quiet++;
  history.back();
}

addEventListener("popstate", () => {
  if (back.quiet) { back.quiet--; return; }
  // Behind the lock, Back changes nothing: the step it took is put back.
  if (isLocked()) { history.pushState({ entry: back.entries }, ""); return; }
  back.entries = Math.max(0, back.entries - 1);
  goBack();
});

/** What Back does: closes the sheet or the camera on top, else the Card, else the screen above the tab. */
function goBack() {
  if (scanner.active) { back.popping = true; stopScan(); return; }
  const sheet = document.querySelector(".scrim");
  if (sheet) { back.popping = true; sheet.remove(); return; }
  if (document.querySelector(".menu")) { back.popping = true; closeOpenMenu?.(); return; }
  if (state.openCard) { shell.direction = "back"; closeCard(true); return; }
  // On a phone a room is a screen above the list of rooms.
  if (state.view === "rooms" && state.phone && rooms.openId) { shell.direction = "back"; rooms.openId = null; render(true); return; }
  if (state.view !== state.tab) { shell.direction = "back"; navigate(state.tab); }
}

function pressBack() {
  if (back.entries) history.back(); else goBack();
}

// Sheets are opened and closed in many places. Each one is an entry while it is open.
new MutationObserver((records) => {
  if (!state.phone) return;
  const isLayer = (node) => ["scrim", "scanner", "menu"].some((name) => node.classList?.contains(name));
  let added = 0;
  let closed = 0;
  for (const record of records) {
    for (const node of record.addedNodes) if (isLayer(node)) added++;
    for (const node of record.removedNodes) {
      if (!isLayer(node)) continue;
      if (back.popping) back.popping = false; else closed++;
    }
  }
  // A layer that takes another's place at once, as a sheet opened from a menu or over another sheet, keeps its entry:
  // going back and adding one in the same moment would leave the history a step behind.
  const kept = Math.min(added, closed);
  for (let index = kept; index < added; index++) { back.entries++; history.pushState({ entry: back.entries }, ""); }
  for (let index = kept; index < closed; index++) leaveScreen();
}).observe(document.body, { childList: true });

// An iPhone has no Back button, so a swipe from the left edge goes back, following the finger.
if (isIPhone) {
  let swipe = null;
  const canGoBack = () => state.phone && !isLocked() && (state.openCard || state.view !== state.tab) && !document.querySelector(".scrim, .menu");
  document.addEventListener("touchstart", (event) => {
    const touch = event.touches[0];
    swipe = touch.clientX < 22 && canGoBack() ? { x: touch.clientX, y: touch.clientY, dx: 0, view: shell.main?.querySelector(".view") } : null;
  }, { passive: true });
  document.addEventListener("touchmove", (event) => {
    if (!swipe?.view) return;
    const touch = event.touches[0];
    swipe.dx = Math.max(0, touch.clientX - swipe.x);
    if (Math.abs(touch.clientY - swipe.y) > 70 && swipe.dx < 30) { swipe.view.style.transform = ""; swipe = null; return; }
    swipe.view.style.transition = "none";
    swipe.view.style.transform = `translateX(${swipe.dx}px)`;
  }, { passive: true });
  document.addEventListener("touchend", () => {
    if (!swipe?.view) return;
    const { view, dx } = swipe;
    swipe = null;
    view.style.transition = "transform 0.22s var(--ease)";
    if (dx > innerWidth * 0.3) { view.style.transform = `translateX(${innerWidth}px)`; setTimeout(pressBack, 180); }
    else view.style.transform = "";
  });
}

// While a box is typed in, a phone's keyboard takes the tab bar's place, as in other apps, and on Home the orb
// makes way, so the box and the cards keep the little room left. The keyboard is told apart by the screen
// shrinking while a field has focus: Android resizes the page above it, an iPhone its visual viewport.
const keyboard = { tall: 0 };
function followKeyboard(event) {
  const html = document.documentElement;
  if (!state.phone) { html.classList.remove("keyboard"); return; }
  const height = window.visualViewport?.height ?? innerHeight;
  const field = Boolean(focusedField());
  // The screen's own height is learnt only from a resize with no field focused, so a keyboard still closing
  // when focus moves on is not taken for it.
  if (!keyboard.tall || (!field && event?.type === "resize")) keyboard.tall = height;
  const up = field && height < keyboard.tall - 120;
  // Android's Back puts the keyboard away but leaves the box focused, and the next repaint, a room's every
  // few seconds, focused it again and brought the keyboard back. Putting the keyboard away ends the typing.
  if (keyboard.up && !up && field && event?.type === "resize") document.activeElement.blur();
  keyboard.up = up;
  html.classList.toggle("keyboard", up);
}
(window.visualViewport ?? window).addEventListener("resize", followKeyboard);
addEventListener("focusin", followKeyboard);
addEventListener("focusout", () => setTimeout(followKeyboard, 0));
followKeyboard();

/**
 * The bar above a phone screen: Back, the screen's name once its large title has scrolled away, and its actions. A
 * screen of its own has no Back, so its name is at the left, which leaves room for what is left of the plans.
 */
function phoneBar({ backTo, title, trailing, fixed = false } = {}) {
  if (!state.phone) return null;
  const root = backTo === undefined;
  return h("div", { class: `phone-bar ${root ? "root" : ""} ${fixed ? "fixed" : ""}` },
    root ? null : h("div", { class: "phone-bar-side" }, backButton(backTo)),
    h("div", { class: "phone-bar-title truncate" }, title ?? ""),
    h("div", { class: "phone-bar-side end" }, trailing ?? (root ? [usageRings(), muteAllButton(), settingsButton()] : null)));
}

function backButton(label) {
  return h("button", { class: "back", id: "back", "aria-label": `Back to ${label || "the previous screen"}`, onClick: pressBack },
    icon("back", 24), label ? h("span", { class: "truncate" }, label) : null);
}

function settingsButton() {
  return h("button", { class: "bar-icon", id: "open-settings", "aria-label": "Settings", "data-tip": "Settings", onClick: () => showSettings() }, icon("settings", 22));
}

/** What shows where the work would be, when there is nothing to work on yet: the next step. */
function nothingToWorkOn() {
  // Until the machines have answered, there is no telling whether any are paired.
  if (!state.loaded) {
    return state.loadError
      ? h("div", { class: "load-error", id: "load-error" }, h("div", { class: "notice" }, state.loadError),
          h("button", { class: "btn", id: "load-again", onClick: () => { state.loadError = ""; paint(); loadAll(); } }, "Try again"))
      : null;
  }
  // Before any machine is paired, pairing one is the only useful thing to do, or trying the demo.
  if (!state.machines.length) {
    return h("div", { class: "first-pairing", id: "first-pairing" },
      h("div", { class: "group" }, h("div", { class: "setting-row pairing" }, pairingControls())),
      h("button", { class: "link-btn", id: "try-demo", "data-tip": "Made-up machines and projects whose agents answer by themselves", onClick: tryDemo }, "Try the demo"));
  }
  if (!state.projects.length) return h("div", { class: "empty-state muted", id: "no-projects" }, "Add a project in the Bridge Service");
  return null;
}

// ---- sidebar -------------------------------------------------------------------

/**
 * The tab bar, with the orb in a cradle in its middle: two words on each side of it. The orb is in the same place
 * on every screen, under the thumb. In a conversation the bar keeps only the cradle, under the box, and Settings
 * has neither.
 */
function paintTabBar() {
  const badges = { decisions: waitingCount(), more: scheduledWaiting() + allNewPosts() };
  const current = (view) => view === "more" ? MORE_TABS.includes(state.tab) : state.tab === view;
  const conversation = Boolean(state.openCard);
  // Before there is an agent to talk to, as before a machine is paired, the bar has no orb and no dip.
  const bare = state.loaded && !state.projects.length;
  shell.sidebar.hidden = !conversation && state.view === "settings";
  shell.sidebar.classList.toggle("cradle-only", conversation);
  shell.sidebar.classList.toggle("bare", bare);
  const tabs = conversation ? [] : PHONE_TABS.map(([view, label]) => h("button", {
    class: `tab ${current(view) ? "active" : ""}`, id: `nav-${view}`, "data-tip": NAV_TIP[view],
    "aria-current": current(view) ? "page" : null, "aria-haspopup": view === "more" ? "dialog" : null,
    onClick: () => {
      if (view === "more") openMore();
      // Pressing the tab that is showing goes back to its top, as on an iPhone.
      else if (state.tab === view && state.view === view && !state.openCard) shell.main.querySelector(".page")?.scrollTo({ top: 0, behavior: "smooth" });
      else navigate(view);
    },
  }, h("span", { class: "tab-label" }, label, countBadge(view, badges[view]))));
  replace(shell.sidebar, tabs.slice(0, 2), bare ? null : h("div", { class: "cradle", id: "cradle" }, voiceDock()), tabs.slice(2));
  repaintOrb();
}

/** A phone's other sections, from More: a row each, with what waits on it. */
function openMore() {
  openSheet("More", h("div", { class: "group more-list", id: "more-list" }, MORE_TABS.map((view) => h("button", {
    class: `list-row more-row ${state.tab === view ? "active" : ""}`, id: `nav-${view}`, "data-tip": NAV_TIP[view],
    "aria-current": state.tab === view ? "page" : null,
    onClick: () => { closeSheet(); navigate(view); },
  }, h("span", { class: "title" }, TAB_LABEL[view]), countBadge(view, { files: newFileCount(), scheduled: scheduledWaiting(), rooms: allNewPosts() }[view] ?? 0)))));
}

function paintSidebar() {
  shell.sidebarSignature = sidebarSignature();
  if (state.phone) { paintTabBar(); return; }
  const top = (view, label, badge) =>
    h("button", { class: `nav-item ${state.view === view && pageShown() ? "active" : ""}`, id: `nav-${view}`, "data-tip": NAV_TIP[view], onClick: () => navigate(view) },
      h("span", { class: "grow" }, label),
      countBadge(view, badge));
  const away = storedAway();
  const picked = selectedIds();
  const hidden = hiddenProjects();
  const add = (event) => event.ctrlKey || event.metaKey || event.shiftKey;
  // In a conversation, whom the bar talks to is the conversation's agent: the project's conversation opens instead.
  const pressProject = (project, event) => (state.openCard ? openProject(project.id) : selectProject(project.id, add(event)));
  // A project's row: its agent's mark, its name, settings and "+". Its name picks it to talk to, from any screen.
  const projectLink = (project, agents) => {
    const status = projectState(project);
    const pick = () => selectProject(project.id);
    // Blue while whom the orb and the box talk to is one of its conversations not listed under it: a new one.
    const lit = picked.some((key) => projectOfKey(key) === project.id && !agents.some((card) => card.id === key));
    const row = h("button", {
      class: `nav-item project ${activeProjectId() === project.id && isFresh(state.openCard) ? "active" : ""} ${projectOnline(project) ? "" : "offline"} ${lit ? "picked" : ""}`,
      "data-project": project.name, "data-project-id": project.id, "data-tip": `${harnessName(project)} on ${project.machine_name}. ${status.label}`,
      "aria-pressed": lit ? "true" : "false",
      onClick: (event) => pressProject(project, event),
      // A right click opens its sheet, as a card's does.
      onContextmenu: (event) => { event.preventDefault(); openCardFacts(project); },
    }, h("span", { class: "grow truncate" }, project.name));
    const settings = h("button", {
      class: "menu-settings", "data-action": "settings", "data-project": project.name, "data-project-id": project.id,
      "aria-label": `${project.name} settings`, "data-tip": "Settings", onClick: () => openCardFacts(project),
    }, icon("settings", 16));
    const plus = h("button", {
      class: "menu-plus", "data-action": "new-agent", "data-project": project.name, "data-project-id": project.id, "aria-label": `New agent in ${project.name}`,
      "data-tip": "New agent", disabled: !projectOnline(project) || Boolean(unpaired(project.machine_id)) || null,
      onClick: () => newAgent(project, { open: Boolean(state.openCard) }),
    }, icon("plus", 16));
    // Separate buttons so opening the agent menu or settings leaves whom the orb talks to alone.
    return h("div", { class: "project-link" }, row, agentMark(project, 17, pick), settings, plus);
  };
  // One of its agents: its small orb, its name and how many helpers it has at work, as a bare number so that its name
  // keeps its own number; their tasks are in the tooltip. A click picks it to talk to, or in a conversation opens its
  // own in its place; a double click opens its conversation, and a right click its sheet. Bold while it waits for the
  // user, blue while picked. The board card it works on comes first in the tooltip, and what else it waits for is there
  // too. Spawned children nest under their same-project parent.
  const agentEntry = (project, card, depth = 0) => {
    const key = keyOf(card);
    const spawner = !depth ? spawnerLabel(card) : null;
    const live = projectOnline(project) ? liveOf(card) : null;
    const helpers = helpersOf(live).length;
    const name = agentLabel(card);
    return h("button", {
      class: `menu-agent ${picked.includes(key) ? "picked" : ""} ${waitsForUser(card.id) ? "waiting" : ""} ${state.openCard === card.id ? "active" : ""}`,
      "data-agent": key, "data-card": card.id, "data-project": project.name, "data-project-id": project.id, "data-name": name, "data-whole": name, "aria-label": name,
      "data-spawned-by": card.spawned_by ?? null, "data-depth": depth || null, "data-helpers": helpers || null,
      "data-tip": [card.task ? endedWork(card.task) : null, spawner ? `Spawned by ${spawner}` : null, waitTip(project, card), workTip(live, null)].filter(Boolean).join(". ") || null,
      style: depth ? `--depth: ${Math.min(depth, 3)}` : null,
      "aria-pressed": picked.includes(key) ? "true" : "false",
      onClick: (event) => {
        if (!state.openCard) selectProject(key, add(event));
        else if (state.openCard !== card.id) openCard(card.id);
      },
      onDblclick: () => { if (state.openCard !== card.id) openCard(card.id); },
      onContextmenu: (event) => { event.preventDefault(); openCardFacts(project, card); },
    }, agentOrb(project, card), h("span", { class: "truncate" }, name), helpers ? h("span", { class: "menu-helpers" }, String(helpers)) : null);
  };
  // The agent "+" is making, grey until its machine has made it.
  const making = (project) => starting.has(`${FRESH}${project.id}`)
    ? h("div", { class: "menu-agent making", "aria-busy": "true", "data-project": project.name }, miniOrb("ready"), h("span", { class: "truncate" }, "New agent")) : null;
  // What a project has at work in a room or a terminal (menuWorkOf), as an entry like its agents' for as long as it lasts.
  // It is none of the agents picked to talk to: a click opens the room, or for a terminal does what the project's row does.
  const workEntry = (project, { card, name, lead, waits, live }) => h("button", {
    class: `menu-agent ${waits ? "waiting" : ""}`, "data-room": card ? name : null, "data-session": card ? null : live.session_id,
    "data-live": live ? liveKey(live) : null, "data-lead": lead, "data-lines": "", "data-tip": workTip(live, stepOf(live), lead), "data-whole": name, "aria-label": name,
    onClick: (event) => (card ? openRoomPage(card.room_id) : pressProject(project, event)),
  }, card ? agentOrb(project, card) : miniOrb(stepMood(stepOf(live)), { live }), h("span", { class: "truncate" }, name));
  // Every project, under its machine's name while more than one machine has projects, with its agents under it;
  // and each machine's tile put away, which comes back with a press or a drag onto Home. Those hidden on this
  // device wait behind one row at the end.
  const groups = machineGroups().map(({ machine, projects }) => ({ machine, projects: projects.filter((project) => !hidden.has(project.id)) }));
  const named = groups.filter(({ projects }) => projects.length).length > 1;
  const projectLinks = groups.flatMap(({ machine, projects }) => [
    away.has(machineKey(machine.id)) ? machineRow(machine) : null,
    named && projects.length ? h("div", { class: "menu-machine", "data-machine": machine.name, "data-machine-id": machine.id },
      h("span", { class: "truncate" }, machine.name), machineOnline(machine.id, machine.online) ? null : h("span", { class: "dot offline", "aria-label": "Offline" })) : null,
    ...projects.flatMap((project) => {
      const agents = menuAgentsOf(project);
      return [projectLink(project, agents), ...treeAgents(agents).map(({ card, depth }) => agentEntry(project, card, depth)), making(project),
        ...menuWorkOf(project).map((work) => workEntry(project, work))];
    }),
  ]).filter(Boolean);
  const hiddenCount = state.projects.filter((project) => hidden.has(project.id)).length;
  if (hiddenCount) projectLinks.push(h("button", { class: "menu-hidden", id: "hidden-projects", onClick: openHidden }, `Hidden · ${hiddenCount}`));
  // The list is made again, so it keeps where it was scrolled to.
  const scrolled = shell.sidebar.querySelector("#project-links")?.scrollTop ?? 0;
  replace(shell.sidebar,
    h("div", { class: "wordmark" }, "UniMatrix"),
    top("home", "Home"),
    top("decisions", "Decisions", waitingCount()),
    top("board", "Board"),
    top("whiteboard", "Whiteboard"),
    top("scheduled", "Scheduled", scheduledWaiting()),
    top("rooms", "Rooms", allNewPosts()),
    top("spoken", "Spoken"),
    top("history", "History"),
    top("files", "Files", newFileCount()),
    projectLinks.length ? h("div", { class: "nav-rule" }) : null,
    h("div", { class: "project-links", id: "project-links" }, projectLinks),
    // What is left of each program's plan, the App's sound, and machines, models, voice, the Task Hub and versions, all in one place.
    h("div", { class: "account" }, usageRings(), muteAllButton(),
      h("button", {
        class: `account-gear ${state.view === "settings" && !state.openCard ? "active" : ""}`, id: "open-settings", "aria-label": "Settings", "data-tip": "Settings",
        onClick: () => showSettings(),
      }, icon("settings", 18))));
  const links = shell.sidebar.querySelector("#project-links");
  if (links) links.scrollTop = scrolled;
  // The agent of the conversation open is where its work goes, so it is in view.
  shell.sidebar.querySelector(".menu-agent.active, .nav-item.project.active")?.scrollIntoView({ block: "nearest" });
  repaintOrb();
}

/** Whether a conversation can go to History now: done, nothing running in it or waiting on the user, and not open in a terminal. */
const clearableNow = (card) => ["your_turn", "drafting"].includes(card.stage) && !isDirector(card) && !card.ask && !turnWaits(card.id) && !openInTerminal(card)
  && !liveOf(card)?.working && !clearing.has(card.id) && !unpaired(card.machine_id) && machineOnline(card.machine_id, state.projects.find((project) => project.id === card.project_id)?.online);

/** A project's agents in the side menu, by number: its open conversations, resting ones too, but not those being cleared. */
const menuAgentsOf = (project) => openOf(project.id).filter((card) => !clearing.has(card.id)).sort(byNumber);

/**
 * What is at work in a project and is none of its agents in the side menu: its conversations in rooms, while queued, at
 * work or waiting for the user (`card`), and its sessions at work in a terminal that are in no conversation listed there.
 * Each has its name, what its tooltip leads with (`lead`) and the run or session it follows (`live`). A phone, which has
 * no side menu, has them as rows on Home (`phoneTiles`).
 */
function menuWorkOf(project) {
  if (!projectOnline(project) || unpaired(project.machine_id)) return [];
  const seated = state.cards.filter((card) => card.project_id === project.id && card.room_id && card.stage !== "history"
    && ["thinking", "working", "yours"].includes(agentMood(project, card))).sort(byNumber);
  const listed = [...menuAgentsOf(project), ...seated];
  const terminals = liveFor(project).filter((item) => item.source === "terminal" && item.working && !listed.some((card) => holdsSession(card, item)));
  return [
    ...seated.map((card) => ({
      key: card.id, card, name: roomTitleOf(card.room_id) ?? card.title, lead: "In a room", waits: waitsForUser(card.id), live: liveOf(card),
    })),
    ...terminals.map((item) => ({ key: liveKey(item), card: null, name: "Terminal", lead: item.title, waits: false, live: item })),
  ];
}

/**
 * Orders a project's agents as a parent-before-children tree via `spawned_by`.
 * Closed or cross-project parents leave children at depth 0; cycles fall back safely to roots.
 */
function treeAgents(cards) {
  const byId = new Map(cards.map((card) => [card.id, card]));
  const children = new Map();
  const roots = [];
  for (const card of cards) {
    const parent = card.spawned_by && card.spawned_by !== card.id ? byId.get(card.spawned_by) : null;
    if (parent) {
      const list = children.get(parent.id) ?? [];
      list.push(card);
      children.set(parent.id, list);
    } else {
      roots.push(card);
    }
  }
  const ordered = [];
  const seen = new Set();
  const walk = (card, depth) => {
    if (seen.has(card.id)) return;
    seen.add(card.id);
    ordered.push({ card, depth });
    for (const child of children.get(card.id) ?? []) walk(child, depth + 1);
  };
  for (const root of roots) walk(root, 0);
  for (const card of cards) walk(card, 0);
  return ordered;
}

/** Readable name of the agent that spawned `card`, if another agent did. */
function spawnerLabel(card) {
  if (!card?.spawned_by) return null;
  const parent = state.cards.find((candidate) => candidate.id === card.spawned_by);
  return parent ? agentLabel(parent) : null;
}

/**
 * "+": another agent in the project at once, picked to talk to, from any screen. Its entry is grey until its
 * machine has made it; a refusal says why.
 */
async function newAgent(project, { open = false } = {}) {
  if (!projectOnline(project) || mayNotSendTo(project.machine_id)) return;
  const making = startedCard(`${FRESH}${project.id}`);
  paintSidebar();
  try {
    const id = await making;
    // From a conversation, the new one opens in its place.
    if (open) openCard(id); else selectProject(id);
  } catch (error) {
    showError(error);
  } finally {
    paint();
  }
}

// Projects hidden on this device, by id: from the side menu, and on a phone from Home. The demo's are kept only while it runs.
const HIDDEN_PROJECTS = "unimatrix.hidden-projects";
let hiddenInDemo = null;

function hiddenProjects() {
  if (state.session?.demo) return new Set(hiddenInDemo ?? []);
  try { return new Set(JSON.parse(localStorage.getItem(HIDDEN_PROJECTS) || "[]")); } catch { return new Set(); }
}

/** Hides a project on this device, from the side menu or on a phone from Home, or shows it again. Its agents at work or waiting stay on Home. */
function hideProject(projectId, hide = true) {
  const all = hiddenProjects();
  if (hide) all.add(projectId); else all.delete(projectId);
  if (state.session?.demo) hiddenInDemo = [...all];
  else try { if (all.size) localStorage.setItem(HIDDEN_PROJECTS, JSON.stringify([...all])); else localStorage.removeItem(HIDDEN_PROJECTS); } catch {}
  paintSidebar();
  // The Hidden sheet may still be open over Home, and `paint` leaves the page alone under a sheet.
  if (state.phone && state.view === "home" && !state.openCard) paintMain(false);
}

/** The projects hidden on this device, each with Show. */
function openHidden() {
  const hidden = hiddenProjects();
  const projects = state.projects.filter((project) => hidden.has(project.id));
  if (!projects.length) { closeSheet(); return; }
  openSheet("Hidden", h("div", { class: "group hidden-list", id: "hidden-list" }, projects.map((project) => h("div", { class: "list-row hidden-row", "data-project": project.name, "data-project-id": project.id },
    harnessMark(project.harness, 16),
    h("span", { class: "title grow truncate" }, project.name),
    h("span", { class: "muted truncate" }, project.machine_name),
    h("button", { class: "row-act quiet", "data-action": "show", "data-project": project.name, onClick: () => { hideProject(project.id, false); openHidden(); } }, "Show")))),
    h("div", { class: "sheet-actions" }, h("button", { class: "btn", id: "hidden-close", onClick: closeSheet }, "Close")));
}

/**
 * A machine whose tile was put away, in the sidebar: its name, green with a badge while it answers, or grey with
 * the offline dot while it is off. A press, or a drag onto Home, brings the tile back.
 */
function machineRow(machine) {
  const status = machineState(machine);
  // One this App is not paired with refuses its work, so it is not shown as answering.
  const look = status.waiting ? "unpaired" : machine.online ? "online" : "offline";
  const key = machineKey(machine.id);
  return h("button", {
    class: "nav-machine away", "data-machine": machine.name, "data-machine-id": machine.id, "data-state": look,
    "data-tip": status.label, "data-action": "bring-back", "aria-label": machine.name,
    onClick: () => {
      if (Date.now() - drag.endedAt < 300) return;
      bringBackFromSidebar(key);
    },
    onPointerdown: (event) => pullOut(event, key, machine.name),
  },
    h("span", { class: "nav-machine-name truncate" }, machine.name),
    look === "online" ? h("span", { class: "state-badge online", "data-state": "online", "aria-label": "Online" }, "Online")
      : look === "offline" ? h("span", { class: "dot offline", "data-state": "offline", "aria-label": "Offline" }) : null);
}

/** The demo: made-up machines and projects whose agents answer by themselves, for store reviewers and anyone without a machine yet. */
async function tryDemo() {
  if (live.on) invoke("watch_activity", { on: false }).catch(() => {});
  await invoke("try_demo");
  await enterOrLeaveDemo();
}

async function leaveDemo() {
  cancelRecording();
  stopSpeaking();
  stopMeter();
  await invoke("leave_demo");
  await enterOrLeaveDemo();
}

async function enterOrLeaveDemo() {
  leaveScreens();
  live.machines.clear();
  live.pushing.clear();
  live.pending = null;
  live.asking = live.seeded = live.on = live.again = false;
  live.at = 0;
  state.activity = [];
  Object.assign(state, {
    session: await invoke("session_info"), openCard: null, detail: null, view: "home", tab: "home", projectId: null,
    loaded: false, loadError: "", cards: [], projects: [], machines: [], sessions: null, spoken: null, spokenProject: "all", models: null, hubVersion: null, panel: false, usage: [],
  });
  shell.main = shell.sidebar = shell.panel = shell.talk = null;
  // Which agents rest off Home, which were read and which projects are hidden are the demo's own while it runs.
  resting = agentsSeen = homeSeen = hiddenInDemo = null;
  // So are its rooms, which are read again before anything is counted in them.
  Object.assign(rooms, { list: null, details: {} });
  render(true);
  loadUsage();
  readUpdate();
  await loadAll();
}

// ---- the side menu's width -------------------------------------------------------
// Dragging the side menu's right edge sets its width, which is kept on this device. `--sidebar-w` holds the width chosen
// and app.css limits what is shown, so a smaller window leaves the choice as it was. The edge is beside the side menu, not
// in it, so a repaint in the middle of a drag leaves it in the user's hand.

const SIDEBAR_WIDTH = "unimatrix.sidebar-width";
// The least and the most it can be and what the page always keeps, as .shell in app.css has them, and an arrow key's step.
const SIDEBAR = { min: 188, max: 440, page: 800, step: 16 };

/** The widest the side menu can be in this window. */
const sidebarMost = () => Math.max(SIDEBAR.min, Math.min(SIDEBAR.max, innerWidth - SIDEBAR.page));
const sidebarWithin = (width) => Math.max(SIDEBAR.min, Math.min(sidebarMost(), Math.round(width)));
/** How wide the side menu is now, which a small window can make less than was chosen. */
const sidebarShown = () => sidebarWithin(shell.sidebar.getBoundingClientRect().width);

/** The width chosen on this device, or null for the usual one. */
function keptSidebarWidth() {
  try {
    const width = Number(localStorage.getItem(SIDEBAR_WIDTH));
    return width >= SIDEBAR.min && width <= SIDEBAR.max ? width : null;
  } catch { return null; }
}

/** Tells a screen reader how wide the side menu is, and how wide it can be in this window. */
function tellSidebarWidth() {
  const edge = document.getElementById("sidebar-edge");
  if (!edge) return;
  edge.setAttribute("aria-valuemax", sidebarMost());
  edge.setAttribute("aria-valuenow", sidebarShown());
}

/** Shows the side menu at a width, or at the usual one for null, without keeping it. */
function sizeSidebar(width) {
  const { style } = document.documentElement;
  if (width === null) style.removeProperty("--sidebar-w"); else style.setProperty("--sidebar-w", `${width}px`);
  tellSidebarWidth();
  // Home gets or loses its three columns at once, also in mid-drag: the cards the user placed would lie over its two.
  const hub = document.querySelector(".hub");
  if (hub && Boolean(hub.querySelector(".free-cards")) !== homeWide()) paint();
}

/** Keeps a width on this device and shows it. Null forgets it, so that the usual width follows the window again. */
function keepSidebarWidth(width) {
  try {
    if (width === null) localStorage.removeItem(SIDEBAR_WIDTH); else localStorage.setItem(SIDEBAR_WIDTH, String(width));
  } catch { /* for this run of the App */ }
  sizeSidebar(width);
  leaveTightPanel();
}

/** A press on the edge: the side menu follows the pointer, and its width is kept once let go. */
function dragSidebar(event) {
  if (event.button !== 0) return;
  const html = document.documentElement;
  const start = { x: event.clientX, width: sidebarShown() };
  let width = start.width;
  const move = (next) => {
    const now = sidebarWithin(start.width + next.clientX - start.x);
    if (now === width) return;
    width = now;
    sizeSidebar(width);
  };
  const letGo = (up) => {
    removeEventListener("pointermove", move);
    removeEventListener("pointerup", letGo);
    removeEventListener("pointercancel", letGo);
    html.classList.remove("sizing");
    if (up.type === "pointerup" && width !== start.width) keepSidebarWidth(width);
    // Not moved, moved back or taken away: the width chosen before holds, also one wider than this window shows.
    else sizeSidebar(keptSidebarWidth());
  };
  event.currentTarget.setPointerCapture(event.pointerId);
  html.classList.add("sizing");
  addEventListener("pointermove", move);
  addEventListener("pointerup", letGo);
  addEventListener("pointercancel", letGo);
}

/** The arrow keys move the edge a step, and Enter or Home bring the usual width back. */
function sidebarKey(event) {
  if (event.ctrlKey || event.metaKey || event.altKey) return;
  const step = { ArrowLeft: -SIDEBAR.step, ArrowRight: SIDEBAR.step }[event.key];
  if (!step && event.key !== "Enter" && event.key !== "Home") return;
  event.preventDefault();
  if (!step) { keepSidebarWidth(null); return; }
  const shown = sidebarShown();
  const width = sidebarWithin(shown + step);
  if (width !== shown) keepSidebarWidth(width);
}

/** The side menu's right edge. It has no tooltip, which would show at the top of the window, away from the pointer. */
function sidebarEdge() {
  return h("div", {
    class: "sidebar-edge", id: "sidebar-edge", role: "separator", tabindex: "0", "aria-orientation": "vertical", "aria-controls": "sidebar",
    "aria-label": "Side menu width", "aria-description": "Double-click or press Enter for the usual width", "aria-valuemin": SIDEBAR.min,
    onPointerdown: dragSidebar,
    // The message box keeps its caret, and no words are selected.
    onMousedown: (event) => event.preventDefault(),
    onDblclick: () => keepSidebarWidth(null),
    onKeydown: sidebarKey,
  });
}

// Before the page is first drawn, so the App opens at the width kept.
sizeSidebar(keptSidebarWidth());
addEventListener("resize", tellSidebarWidth);

// ---- home and lists ------------------------------------------------------------
// Home is the whole setup on one page: what needs the user, then each machine with its
// agents and what each is doing, then the drafts the user is still writing. A phone shows
// the same page in one column.

function stateLabel(card) {
  const history = card.stage === "history";
  const dot = !history && STAGE_DOT[card.stage];
  return h("div", { class: `state-label ${card.outcome === "failed" ? "failed" : ""}` },
    dot ? h("span", { class: `dot ${dot}` }) : null,
    h("span", { class: "truncate" }, stageWord(card)));
}

/** How long ago, as a length of time: "12 min" beside "Running" reads as how long it has run. */
const since = (unixSeconds) => ago(unixSeconds).replace(/ ago$/, "");

/** Every machine with the projects on it, in the order the Task Hub lists them, those without a project included. */
function machineGroups() {
  const groups = state.machines.map((machine) => ({ machine, projects: state.projects.filter((p) => p.machine_id === machine.id) }));
  // Without the Task Hub a machine is known only through its projects.
  for (const project of state.projects) {
    if (groups.some((group) => group.machine.id === project.machine_id)) continue;
    groups.push({
      machine: { id: project.machine_id, name: project.machine_name, online: project.online, last_seen: project.last_seen },
      projects: state.projects.filter((p) => p.machine_id === project.machine_id),
    });
  }
  return groups;
}

/** Whether a machine answers. One this App is not paired with refuses its work, which matters more. */
function machineState(machine) {
  if (unpaired(machine.id)) return { dot: null, label: "Not paired with this App", waiting: true };
  if (machine.online) return { dot: "green", label: "Online" };
  return { dot: "offline", label: machine.last_seen ? `Last seen ${ago(machine.last_seen)}` : "Offline" };
}

/** What the agent asks, or else its last words, as one plain line. */
function lastWords(card) {
  if (card.ask?.kind === "question") return card.ask.questions.map((question) => question.question).join(" ");
  if (isSecretAsk(card)) return `Waiting for ${card.ask.secret}`;
  if (card.ask?.kind === "permission") return card.ask.action;
  if (card.ask?.kind === "plan") return planGist(card.ask.plan).join(" ");
  const paragraphs = (card.last_agent_message ?? "").split(/\n\s*\n/)
    .map((block) => block.replace(/^#+\s*/gm, "").replace(/^\s*[-*]\s+/gm, "").replace(/\*\*|`/g, "").replace(/\s+/g, " ").trim())
    .filter(Boolean);
  return paragraphs.at(-1) ?? "";
}

/** The start of a plan: its first lines before any heading, up to five, which the agent is asked to make what will change. */
function planGist(plan) {
  const kept = [];
  for (const raw of plan.split(/\r?\n/)) {
    const line = raw.trim();
    if (line.startsWith("#")) { if (kept.length) break; continue; }
    if (line) kept.push(line.replace(/^[-*]\s+/, "").replace(/\*\*|`/g, ""));
    if (kept.length === 5) break;
  }
  return kept;
}

/** A conversation's stage as a word, with what its agent waits on. A Director at work says so, also with a decision open. */
function stageWord(card) {
  if (card.stage === "history") return OUTCOME[card.outcome] || "Closed";
  const asks = card.ask || !IN_MOTION.includes(card.stage) ? shownOn(card) : card;
  return asks.ask ? ASKING[askKind(asks)] : STAGE[card.stage];
}

/** An open conversation. Which agent it is with comes first, and what the agent last said or asks stays in view. */
function taskRow(card) {
  return h("button", { class: "list-row inbox-row", "data-card": card.title, "data-stage": card.stage, onClick: () => openCard(card.id) },
    h("div", { class: "inbox-agent truncate" }, targetOf(card).projectName),
    h("div", { class: "title truncate" }, card.title),
    h("div", { class: "words muted truncate" }, lastWords(card)),
    stateLabel(card),
    h("div", { class: "muted truncate when" }, ago(card.updated_at)));
}

// ---- the command center ----------------------------------------------------------
// Home is where the user talks to every agent at once, as from a desk with a terminal for each:
// the orb in the middle with the box at the foot of the page under it, and around them a card for
// each project, with what its agent is doing in plain words, its last reply, and badges for what
// waits on the user. A click on a card picks whom the orb and the box talk to, and Ctrl or ⌘ adds
// more, so one message goes to all of them.

/** What an agent is doing, in plain words: the verb, without the file or the command. */
const STEP_GIST = [
  [/^Thinking/, "Thinking"],
  [/^Planning/, "Planning"],
  [/^Finishing its plan/, "Writing its plan"],
  // Gemini's plan is a file it writes, which its machine names so.
  [/^Writing its plan/, "Writing its plan"],
  [/^Looking at the whiteboard/, "Looking at the whiteboard"],
  [/^Looking at the board/, "Looking at the board"],
  [/^Reading a board card/, "Reading a board card"],
  [/^Reading card history/, "Reading card history"],
  [/^(Looking in|Looking at the folder|Listing)/, "Looking through files"],
  [/^Building/, "Building the project"],
  [/^Asking/, "Asking another agent"],
  [/^Reading (?:https?:|a web page)/, "Reading a web page"],
  [/^Reading/, "Reading a file"],
  [/^Editing/, "Editing a file"],
  [/^Writing/, "Writing a file"],
  [/^Deleting/, "Deleting a file"],
  [/^Searching the web/, "Searching the web"],
  [/^(Searching|Looking for)/, "Searching the project"],
  [/^Looking at/, "Looking at an image"],
  [/^Running .*\btests?\b/, "Running tests"],
  [/^Running/, "Running a command"],
  [/^Using/, "Using a tool"],
];

const hasFile = (text) => /[\\/]|\.[\p{L}\p{N}_-]+|\b(?:Dockerfile|Makefile|README|LICENSE)\b/u.test(text);

const STEP_WORDS = {
  reading: ["Reading a file", "Reading files"],
  searching: ["Searching the project"],
  listing: ["Looking through files"],
  editing: ["Editing a file", "Editing files"],
  writing: ["Writing a file", "Writing files"],
  deleting: ["Deleting a file", "Deleting files"],
  viewing: ["Looking at an image", "Looking at images"],
  testing: ["Running tests"],
  building: ["Building the project"],
  command: ["Running a command", "Running commands"],
};
const stepPlurals = new Map(Object.values(STEP_WORDS).filter(([, many]) => many));

function onceWords({ kind, text }) {
  if (Object.hasOwn(STEP_WORDS, kind)) return STEP_WORDS[kind][0];
  switch (kind) {
    case "tool": return text.startsWith("Using") ? "Using a tool" : hasFile(text) ? "Working" : text;
    case "browsing": return text.startsWith("Reading") ? "Reading a web page" : "Searching the web";
    case "thinking": return "Thinking";
    case "planning": return /^(Finishing|Writing) its plan/.test(text) ? "Writing its plan" : "Planning";
    case "asking": return "Asking another agent";
    case "image": return "Making an image";
    case "command_failed": return "Command failed";
    case "debugging": return "Debugging";
    case "working": if (hasFile(text)) return "Working";
  }
  return stepGist(text);
}

function stepGist(text) {
  const plain = String(text ?? "").trim();
  const found = STEP_GIST.find(([pattern]) => pattern.test(plain));
  if (found) return found[1];
  // Its own words for what it is doing, such as "Fixing the cart", kept short.
  if (hasFile(plain)) return "Working";
  return plain.length > 40 ? `${plain.slice(0, 39).trimEnd()}…` : plain || "Working";
}

/**
 * Whether a conversation's turn is held for the user, such as on its plan: its card asks, or its run says so. A plan
 * keeps the agent's turn open, so its run is still listed with the step that finished the plan. The run is
 * read every two seconds and the cards when a machine says they changed, so either may say it first.
 */
function turnWaits(cardId) {
  if (!cardId) return false;
  return state.cards.some((card) => card.id === cardId && card.ask && !heldBy(card) && card.stage !== "history")
    || state.activity.some((item) => item.source === "run" && item.card_id === cardId && item.waiting);
}

/** Whether anything in a conversation waits for the user: what holds its turn, or a Director's open decision, which holds none. */
const waitsForUser = (cardId) => turnWaits(cardId) || state.cards.some((card) => card.id === cardId && card.stage !== "history" && decisionsOf(card).length > 0);

/** Whether a conversation's turn stays open on a decision, the user's or its Director's: it is not at work meanwhile. */
const decisionHolds = (cardId) => turnWaits(cardId) || state.cards.some((card) => card.id === cardId && heldBy(card) && card.stage !== "history");

/** The step a run or terminal session is on, while it works. None while it waits on a decision: it is not doing it. */
const stepOf = (item) => (item?.working && !(item.source === "run" && decisionHolds(item.card_id)) ? lastAction(item)?.text ?? "Thinking" : null);

const lastAction = (item) => item.steps?.findLast((step) => step.text !== "Command finished");
const currentAction = (item) => lastAction(item) ?? { text: "Thinking", kind: "thinking", at: item.started_at };
const progressByAgent = new Map();

function stepGroups(item) {
  const groups = [];
  for (const step of item.steps ?? []) {
    if (step.text === "Command finished") continue;
    const once = onceWords(step);
    if (groups.at(-1)?.once !== once) groups.push({ once, steps: [] });
    const group = groups.at(-1);
    group.steps.push(step);
    group.last = step;
    group.count = once === "Thinking" ? 1 : (Object.hasOwn(STEP_WORDS, step.kind) ? step.count : null) ?? group.steps.length;
  }
  if (!groups.length && item.working) groups.push({ once: "Thinking", steps: [], last: currentAction(item), count: 1 });
  // A terminal's history window can shrink mid-action. A different intervening action starts a new count.
  const group = groups.at(-1);
  const seen = progressByAgent.get(liveKey(item));
  if (group && seen && seen.started === item.started_at && seen.once === group.once) {
    const before = groups.at(-2)?.last;
    if (!before || before.seq == null || before.seq <= seen.seq) group.count = Math.max(group.count, seen.count);
  }
  return groups;
}

const currentGroup = (item) => stepGroups(item).at(-1);

function groupWords({ once, count }, current = true) {
  const words = count > 1 ? (stepPlurals.get(once) ?? once) + " ×" + count : once;
  return current && once !== "Command failed" && !words.endsWith("…") ? words + "…" : words;
}

const groupTip = (group) => group.steps.slice(-4).reverse().map((step) => step.text).join("\n");

/** The helpers (subagents) an agent has at work in its turn, each with its task in a few words. */
const helpersOf = (item) => (item?.working && Array.isArray(item.helpers) ? item.helpers : []);

/** "1 helper", "2 helpers". */
const helperWords = (count) => `${count} helper${count === 1 ? "" : "s"}`;

/**
 * What an agent at work is doing, as its card and its row on a phone say it: its step and how many helpers it has at
 * work, or, once its turn has ended and only its helpers run, that it waits for them.
 */
function workWords(item, step, more = "") {
  const count = helpersOf(item).length;
  if (count && item.waiting_for_helpers) return `Waiting for ${helperWords(count)}${more}`;
  return `${step ? groupWords(currentGroup(item)) : "Thinking…"}${count ? ` · ${helperWords(count)}` : ""}${more}`;
}

const helperTip = (helper) => helper.effort ? `${helper.task} (${effortLabel(helper.effort)})` : helper.task;
const reasoningTip = (level) => level ? `${effortLabel(level)} reasoning` : null;

/** Who the agent answers, its exact step and reasoning, and what each helper is doing at its own level. */
function workTip(item, step, lead = null) {
  const helpers = helpersOf(item);
  const tasks = helpers.length ? `${helpers.length === 1 ? "Helper" : "Helpers"}: ${helpers.map(helperTip).join(". ")}` : null;
  return [lead, item && step ? groupTip(currentGroup(item)) : step, reasoningTip(item?.effort), tasks].filter(Boolean).join(". ") || null;
}

/** Whether the turn of any of a project's conversations is held for the user, by its card or by its run. */
const projectHolds = (project) => state.cards.some((card) => card.project_id === project.id && card.stage !== "history" && card.ask && !heldBy(card))
  || state.activity.some((item) => item.source === "run" && item.project_id === project.id && item.machine_id === project.machine_id && turnWaits(item.card_id));

/** Whether anything in a project waits for the user, its Director's open decisions too. */
const projectWaits = (project) => projectHolds(project)
  || state.cards.some((card) => card.project_id === project.id && card.stage !== "history" && decisionsOf(card).length > 0);

// ---- living orbs: each agent's own, small, on a desktop -----------------------------------------

/**
 * How an agent stands, as its small orb shows it, in the order of its card's status: offline, its turn held for the
 * user ("yours"), queued or held, at work, with a decision `open` for the user ("yours"), waiting for something else
 * ("waiting-on", see waitWords), or ready. Its voice is laid over it while it plays (paintMoods).
 */
const moodOf = ({ offline = false, waits = false, queued = false, working = false, step = null, open = false, waitingOn = false }) =>
  offline ? "offline" : waits ? "yours" : queued ? "thinking" : working ? stepMood(step) : open ? "yours" : waitingOn ? "waiting-on" : "ready";

/** An agent at work thinks until its machine names something it does. */
const stepMood = (step) => (step && step !== "Thinking" ? "working" : "thinking");

// What keeps a Director's agent whose card is done from History, as its machine says it in `waits_for`.
const WAITS_FOR = { check: "Waits for the check", director: "Waits for the Director", merge: "Waits to be merged" };

/**
 * What an agent that is not at work waits for, other than the user, in a few words: the answer of an agent it asked, a
 * conversation by the asks made from it and a project (`first`) by all of its own; or what its card, done, still needs.
 */
function waitWords(project, card, first = !card) {
  const { waitingOn } = asksOf(project, card, first);
  return waitingOn.length ? `Waiting on ${joinNames(waitingOn)}` : WAITS_FOR[card?.waits_for] ?? null;
}

/** How a conversation's agent stands, or with no conversation its project's. */
function agentMood(project, card = null) {
  if (!project || !projectOnline(project) || unpaired(project.machine_id)) return "offline";
  const live = card ? liveOf(card) : liveFor(project).find((item) => item.working) ?? null;
  return moodOf({
    waits: card ? turnWaits(card.id) : projectHolds(project),
    open: card ? waitsForUser(card.id) : projectWaits(project),
    // Waiting its turn, or its Director deciding on its plan.
    queued: (card?.stage === "queued" && !live) || Boolean(heldBy(card)),
    working: Boolean(live?.working) || Boolean(card && IN_MOTION.includes(card.stage)) || (!card && Boolean(project.busy)),
    step: stepOf(live),
    waitingOn: Boolean(waitWords(project, card)),
  });
}

/** What an agent waits for, for its tooltips, while its small orb shows that it waits. */
const waitTip = (project, card) => (agentMood(project, card) === "waiting-on" ? waitWords(project, card) : null);

/**
 * An agent's small orb in the colour and motion of `mood`, one of moodOf's, such as "waiting-on" while it waits on
 * another agent's answer, or "speaking". It follows its agent's steps and voice in place: `live` is the run or session
 * it follows, `cardId` and `projectId` whose voice makes it speak. `tip` is what it waits for, its tooltip.
 */
function miniOrb(mood, { projectId = null, cardId = null, live = null, tip = null } = {}) {
  return h("span", {
    class: "mini-orb", "data-mood": mood, "data-base": mood, "data-orb-project": projectId, "data-orb-card": cardId,
    "data-live": live ? liveKey(live) : null, "data-tip": tip, "aria-hidden": "true",
  });
}

/** A conversation's agent's small orb, or with no conversation its project's, which follows its agent by itself. */
function agentOrb(project, card = null) {
  const orb = miniOrb(agentMood(project, card), { projectId: project?.id ?? card?.project_id, cardId: card?.id, tip: waitTip(project, card) });
  orb.dataset.follow = "";
  return orb;
}

/** The small orbs follow their agents' steps and voices without a repaint. */
function paintMoods() {
  const said = speaking() ? speech.said : null;
  const small = [...document.querySelectorAll(".mini-orb[data-base]")];
  for (const orb of small) {
    // One that follows its agent by itself reads how it stands now; the others were made with what they show.
    if (orb.dataset.follow !== undefined) {
      const id = orb.dataset.orbCard;
      const card = id ? (state.detail?.card.id === id ? state.detail.card : state.cards.find((candidate) => candidate.id === id)) : null;
      const follows = [state.projects.find((project) => project.id === orb.dataset.orbProject), card ?? (id ? { id, stage: "new" } : null)];
      orb.dataset.base = agentMood(...follows);
      const tip = orb.dataset.base === "waiting-on" ? waitWords(...follows) : null;
      if (!tip) delete orb.dataset.tip; else if (orb.dataset.tip !== tip) orb.dataset.tip = tip;
    }
    let mood = orb.dataset.base;
    if ((mood === "thinking" || mood === "working") && orb.dataset.live) {
      const step = stepOf(state.activity.find((item) => liveKey(item) === orb.dataset.live));
      if (step) mood = stepMood(step);
    }
    if (said && mood !== "offline" && (said.cardId ? orb.dataset.orbCard === said.cardId : orb.dataset.orbProject === said.projectId)) mood = "speaking";
    if (orb.dataset.mood !== mood) orb.dataset.mood = mood;
  }
}

// What waits on the user, as its badge and its sheet name it.
const BADGE = { plan: "Brief", permission: "Confirm", question: "Question", secret: "Secret" };

// The agents the orb and the box talk to, each by its key: its conversation's id, or for a conversation not made
// yet its project's id after `FRESH`. The first is the one an agent's name is shown for.
const VOICE_PROJECTS = "unimatrix.voice-projects";

/** An agent's conversation by its key, while it is open. */
const openCardOf = (key) => state.cards.find((card) => card.id === key && card.stage !== "history") ?? null;

/** The project a key belongs to, by id. */
const projectOfKey = (key) => openCardOf(key)?.project_id ?? (isFresh(key) ? key.slice(FRESH.length) : key);

/** A key as it is kept: a project's own id stands for the conversation a tap on the project opens. Null once it is gone. */
function settledKey(key) {
  if (openCardOf(key)) return key;
  const project = state.projects.find((candidate) => candidate.id === projectOfKey(key));
  if (!project) return null;
  return isFresh(key) ? key : keyOf(cardFor(project));
}

/** The keys picked on this device, as they are kept, or null while nobody ever was. */
function keptPicks() {
  try { return JSON.parse(localStorage.getItem(VOICE_PROJECTS)); } catch { return null; }
}

/**
 * What a pick becomes once its conversation is in History, where a Director's agents go by themselves: a new
 * conversation in its project, or with another agent open there null, as that one was never picked. A Director moved
 * to History is talked to in its newer conversation. The conversation on screen, and one a message is on its way to, stay.
 */
function pickNow(key) {
  const card = state.cards.find((candidate) => candidate.id === key);
  if (card?.stage !== "history" || key === state.openCard || outbox.has(key)) return key;
  const open = openOf(card.project_id);
  if (!open.length) return `${FRESH}${card.project_id}`;
  return (card.replaced && open.find(isDirector)?.id) || null;
}

/**
 * Whom the orb and the box talk to, by key. Only a press changes that, so no other agent takes the place of one that is
 * gone, and there may be nobody. What a pick became is kept, so what happens in its project later doesn't change it again.
 */
function selectedIds() {
  const kept = keptPicks();
  if (!kept) {
    const first = voiceProject();
    return first ? [keyOf(cardFor(first))] : [];
  }
  const now = kept.map(pickNow);
  if (now.some((key, index) => key !== kept[index])) try { localStorage.setItem(VOICE_PROJECTS, JSON.stringify(now.filter(Boolean))); } catch {}
  return [...new Set(now.map((key) => key && settledKey(key)).filter(Boolean))];
}

/** A conversation made from a new one keeps its place among whom the orb and the box talk to. */
function reselect(from, to) {
  try {
    const ids = keptPicks() ?? [];
    if (ids.includes(from)) localStorage.setItem(VOICE_PROJECTS, JSON.stringify(ids.map((id) => (id === from ? to : id))));
  } catch {}
}

/** Picks whom the orb and the box talk to, by key. `add` keeps the others, or drops this one if it was picked. */
function selectProject(key, add = false) {
  key = settledKey(key) ?? key;
  // Whether the side menu shows everything but this pick, which it then shows in place.
  const current = !state.phone && Boolean(shell.sidebar) && shell.sidebarSignature === sidebarSignature();
  let ids = selectedIds();
  if (!add) ids = [key];
  else if (!ids.includes(key)) ids = [...ids, key];
  else if (ids.length > 1) ids = ids.filter((id) => id !== key);
  try { localStorage.setItem(VOICE_PROJECTS, JSON.stringify(ids)); } catch {}
  for (const card of document.querySelectorAll(".agent[data-agent], .child-row[data-agent]")) card.classList.toggle("picked", ids.includes(card.dataset.agent));
  // The side menu shows it at once, blue, as the cards do: the agent's entry, or for a new conversation its project's row.
  const listed = new Set([...document.querySelectorAll(".menu-agent[data-agent]")].map((entry) => entry.dataset.agent));
  for (const entry of document.querySelectorAll(".menu-agent[data-agent]")) {
    entry.classList.toggle("picked", ids.includes(entry.dataset.agent));
    entry.setAttribute("aria-pressed", ids.includes(entry.dataset.agent) ? "true" : "false");
  }
  for (const row of document.querySelectorAll(".nav-item.project[data-project-id]")) {
    const lit = ids.some((id) => projectOfKey(id) === row.dataset.projectId && !listed.has(id));
    row.classList.toggle("picked", lit);
    row.setAttribute("aria-pressed", lit ? "true" : "false");
  }
  // Shown in place, so the side menu is not made again under a double click.
  if (current) shell.sidebarSignature = sidebarSignature();
  paintTalkBox();
  repaintOrb();
  // The whiteboard on screen is the board of whom the bar talks to.
  if (state.view === "whiteboard" && !state.openCard && wb.root?.isConnected) {
    followWhiteboard();
    paintWhiteboardHead(whiteboardTarget());
  }
}

/** A conversation with a project's agent that nothing has been said in yet. */
const freshCard = (project) => ({
  id: `${FRESH}${project.id}`, project_id: project.id, project_name: project.name, machine_id: project.machine_id,
  machine_name: project.machine_name, title: "New conversation", stage: "new", ask: null, terminal: false, session_id: null,
});

/** A project's current conversation, or a new one there, as the orb and the box send to it. */
function cardFor(project) {
  return conversationFor(project) ?? freshCard(project);
}

/** The conversation a picked key talks to: an agent's own, a new one, or the one a tap on its project opens. */
function targetFor(key) {
  if (openCardOf(key)) return openCardOf(key);
  const project = state.projects.find((candidate) => candidate.id === projectOfKey(key));
  if (!project) return null;
  return isFresh(key) ? freshCard(project) : cardFor(project);
}

/** The conversations the orb and the box talk to: the open one, else each picked agent's. */
function voiceTargets() {
  if (state.openCard && state.detail) return [state.detail.card];
  return selectedIds().map(targetFor).filter(Boolean);
}

/** "Storefront", "Storefront and Mobile App", "Storefront, Mobile App and Billing API". */
function namesOf(cards) {
  const names = cards.map(agentName).filter(Boolean);
  return names.length < 3 ? names.join(" and ") : `${names.slice(0, -1).join(", ")} and ${names.at(-1)}`;
}

/** A tile on Home by its key, or the row at the foot of its parent's card for an agent another one started. */
const tileElement = (key) => document.querySelector(`.agent[data-agent="${CSS.escape(key)}"], .child-row[data-agent="${CSS.escape(key)}"]`);

/** An agent's tile on Home: its conversation's own card or row, else its project's first, which no row of a room or a terminal is. */
const cardElement = (projectId, cardId = null) => (cardId && document.querySelector(`.agent[data-card="${CSS.escape(cardId)}"], .child-row[data-card="${CSS.escape(cardId)}"]`))
  || document.querySelector(`.agent[data-project-id="${projectId}"]:not([data-room], [data-session])`);

/** Sends one message, with its pictures, to each conversation at once, and shows it travelling from `from` to their cards as it leaves. */
async function sendToAll(targets, text, from, pictures = []) {
  const going = targets.filter((card) => {
    if (mayNotWriteTo(card)) return false;
    if (!inTerminal(card)) return true;
    showError(`${agentName(card)} is open in a terminal on ${targetOf(card).machineName}. Talk to it there, or close it there first.`);
    return false;
  });
  // Sent first, so an agent in the sidebar's list has its card on Home for the light to reach.
  const sending = going.map((card) => sendMessage(card.id, text, pictures));
  // To its card on Home, else its entry in the side menu.
  for (const card of going) if (!unpaired(card.machine_id)) flyPacket(from, (isFresh(card.id) ? cardElement(card.project_id) : tileElement(keyOf(card))) ?? sidebarEntry(keyOf(card)), "out");
  const sent = await Promise.all(sending);
  return sent.some(Boolean);
}

// ---- information travelling --------------------------------------------------------
// What the user says travels as a blue light from the orb to each card it goes to; what an agent
// answers travels in the agent's green from its card to the orb. Only a fade where motion is reduced.

const lessMotion = matchMedia("(prefers-reduced-motion: reduce)");

function flyPacket(from, to, kind) {
  if (!from?.isConnected || !to?.isConnected) return;
  // On Home it travels as light along the card's line.
  const card = (kind === "out" ? to : from).closest(".hub .project-card");
  if (card && homeOrb()?.button.isConnected) { flyLight(card, kind); return; }
  const landed = () => {
    to.classList.remove("received");
    void to.offsetWidth;
    to.classList.add("received");
    if (to.classList.contains("orb-button")) currentOrb()?.orb.ping();
  };
  if (lessMotion.matches) { landed(); return; }
  const a = from.getBoundingClientRect();
  const b = to.getBoundingClientRect();
  const start = [a.left + a.width / 2, a.top + a.height / 2];
  const end = [b.left + b.width / 2, b.top + Math.min(b.height / 2, 30)];
  const control = [(start[0] + end[0]) / 2, Math.min(start[1], end[1]) - Math.max(50, Math.abs(end[0] - start[0]) * 0.22)];
  const frames = [];
  for (let step = 0; step <= 18; step++) {
    const t = step / 18;
    const u = 1 - t;
    const x = u * u * start[0] + 2 * u * t * control[0] + t * t * end[0];
    const y = u * u * start[1] + 2 * u * t * control[1] + t * t * end[1];
    frames.push({ transform: `translate(${x}px, ${y}px) scale(${0.55 + Math.sin(Math.PI * t) * 0.65})`, opacity: Math.min(1, t * 8, (1 - t) * 8 + 0.15) });
  }
  const light = h("div", { class: `packet ${kind}`, "aria-hidden": "true" });
  document.body.append(light);
  light.animate(frames, { duration: 780, easing: "cubic-bezier(0.45, 0, 0.25, 1)" }).finished
    .then(() => { light.remove(); landed(); }, () => light.remove());
}

// ---- what comes back from the agents --------------------------------------------------
// What an agent says aloud, a turn it starts, and what it waits on the user for travel once each from
// its card to the orb, as green light. The words are on its card and in its conversation.

const arrivals = { keys: new Set(), seeded: false };
const ARRIVALS_KEPT = 400;

/** Light from a card to the orb, once for each thing that came back. `quietly` only remembers it. */
function arrive(key, card, quietly = false) {
  if (arrivals.keys.has(key)) return;
  arrivals.keys.add(key);
  if (arrivals.keys.size > ARRIVALS_KEPT) arrivals.keys.delete(arrivals.keys.values().next().value);
  if (!quietly && lightsFrame()) flyPacket(cardElement(card.project_id, card.id), homeOrb().button, "in");
}

/** What a conversation's agent waits on the user for, each with a chime once, and light to the orb unless it is a secret. */
function noteCard(card, quietly = false) {
  if (!card || isFresh(card.id) || card.stage === "history") return;
  for (const one of waitingOn(card)) noteAsk(one, quietly);
}

function noteAsk(card, quietly) {
  // A plan with its Director is heard of once it comes to the user, if it does.
  if (heldBy(card)) return;
  const key = `${card.id}\nask\n${card.ask.id}`;
  if (arrivals.keys.has(key)) return;
  // A decision this App can't make is its owner's to hear of.
  const mine = mayDecide(card);
  if (!quietly && mine) {
    playNotice();
    const ask = card.ask;
    notifyAway(card, askKind(card), ask.kind === "question" ? ask.questions.map((question) => question.question).join(" ") : ask.kind === "plan" ? planGist(ask.plan)
      : asksTrust(ask) ? "Trust this project's own start-up commands?" : ask.action ?? "");
  }
  arrive(key, card, quietly || isSecretAsk(card) || !mine);
}

/**
 * What reaches a phone also shows as a desktop notification while the App's window is not in front,
 * worded as the phone words it: a board task done or not finished, and a plan, question, permission
 * or secret waiting. The notice switch in Settings turns these off with the sounds.
 */
function notifyAway(card, asking, text, title = card.title) {
  if (state.session?.mobile || document.hasFocus() || !noticeOn()) return;
  const alert = { card_id: card.id, title, project: targetOf(card).projectName, stage: card.stage, outcome: card.outcome ?? null, text: text ?? "", asking };
  invoke("notify", { alert }).catch(() => {});
}

function noteCards(cards) {
  for (const card of cards) {
    noteCard(card, !arrivals.seeded);
    noteTaskEnd(card, !arrivals.seeded);
  }
  arrivals.seeded = true;
}

// Snapshots keep the last outcome long after its animation has left the arrival cache.
const latestEndings = new Map();
const ENDINGS = ["done", "unfinished", "open"];

/**
 * How a conversation's board work ended, once each, if it ended since the App was opened: light to
 * the orb, the done sound or the chime, and the announcer saying so.
 */
function noteTaskEnd(card, quietly = false) {
  const end = card?.task_end;
  if (!end || !ENDINGS.includes(end.how) || isFresh(card.id)) return;
  const { at, how } = end;
  if (!Number.isSafeInteger(at) || at <= 0) return;
  let latest = latestEndings.get(card.id);
  if (!latest || at > latest.at) {
    latest = { at, outcomes: new Set() };
    latestEndings.set(card.id, latest);
  }
  if (at < latest.at || latest.outcomes.has(how)) return;
  latest.outcomes.add(how);

  if (quietly || card.stage === "history" || at < openedAt - 10 || Date.now() / 1000 - at > STALE_LINE_SECONDS + 30) return;
  arrive(`${card.id}\nended\n${at}\n${how}`, card);
  if (end.how === "done") playDone(); else playNotice();
  // Work left open is the user's turn, which a phone hears of like any turn's end, so the desktop shows only these two.
  // Named as its board card is, as the phone names it, rather than by the conversation.
  if (end.how !== "open") notifyAway(card, end.how, end.how === "done" ? card.last_agent_message ?? endingLine(end) : end.problem ?? endingLine(end), endedWork(end));
  // The Director reports on its agents. Their own messages addressed to the owner still play.
  if (card.director_agent) return;
  // Heard with Answers aloud on here, on a machine that speaks, from an agent not muted.
  if (state.voice?.ready && speaksOn[card.machine_id] !== false && !isMuted(card.project_id, card.id)) {
    // The announcer says who finished, without the card's title; the agent's voice says only why its work could not finish.
    const name = agentLabel(card, true);
    const line = { cardId: card.id, projectId: card.project_id, name, queuedAt: Date.now() };
    speech.queue.push({ ...line, text: endingSaid(end, name), voice: "announcer" });
    if (end.how === "unfinished" && end.problem) speech.queue.push({ ...line, text: spokenText(end.problem) });
    nextLine();
  }
}

/** What the announcer says when an agent's board work ends: who, and how, without the card's title. */
function endingSaid(end, name) {
  const tasks = end.more > 0 ? `${end.more + 1} tasks` : "its task";
  if (end.how === "done") return `${name} finished ${tasks}.`;
  if (end.how === "unfinished") return `${name} couldn't finish ${tasks}.`;
  return `${name} stopped with ${tasks} still open.`;
}

// The most characters read out of why a task failed.
const SPOKEN_MOST = 300;

/** Why a task failed, as it is said: plain words, up to the end of a sentence, or of a word and "…" where none ends in time. */
function spokenText(text) {
  const plain = text.replace(/[*`#_>|]/g, " ").replace(/\]\(/g, " (").replace(/[[\]]/g, "").replace(/\s+/g, " ").trim();
  if (plain.length <= SPOKEN_MOST) return plain;
  // A list whose items end without a stop leaves its next number at the end of a sentence, so none is cut after a number.
  const sentence = breaksIn(plain).filter(({ end, kind }) => kind === 3 && end <= SPOKEN_MOST && !/(?:^| )\d{1,3}\.$/.test(plain.slice(0, end))).pop();
  if (sentence) return plain.slice(0, sentence.end);
  const space = plain.lastIndexOf(" ", SPOKEN_MOST);
  return `${plain.slice(0, space > 0 ? space : SPOKEN_MOST)}…`;
}

/** A title in its first few words, as it is said. */
function fewWords(text, count = 6) {
  const words = String(text ?? "").replace(/[*`#_>|]/g, " ").trim().split(/\s+/).filter(Boolean);
  return words.slice(0, count).join(" ");
}

/** Board work, ended or still under way, by its card's title. */
const endedWork = (end) => `${end.title}${end.more > 0 ? ` and ${end.more} more` : ""}`;

/** What a board card's title on screen is drawn from, to notice when it has to change. */
const taskKey = (task) => (task ? [task.id, task.title, task.more] : null);

/**
 * The board card an agent works on, as its machine says: its card in In progress, and for an agent a Director started
 * its card in any column. Null when there is none. `tasks` are the open conversation's board cards, which it also goes
 * by: the one in In progress, else the one finished last, so a conversation keeps the title of what it carried out.
 */
function boardCardOf(card, tasks = []) {
  if (card?.task) return card.task;
  const working = tasks.filter((task) => task.lane === "in_progress" && !task.archived_at);
  const task = working[0] ?? [...tasks].sort((a, b) => (b.done_at ?? 0) - (a.done_at ?? 0) || b.updated_at - a.updated_at)[0];
  return task ? { id: task.id, title: task.title, lane: task.lane, more: Math.max(0, working.length - 1) } : null;
}

/** How an agent's board work ended, by its card's title, written in an alert. */
function endingLine(end) {
  const what = `${fewWords(end.title)}${end.more > 0 ? ` and ${end.more} more` : ""}`;
  if (end.how === "done") return `Finished: ${what}.`;
  if (end.how === "unfinished") return `Couldn't finish: ${what}.${end.problem ? ` ${spokenText(end.problem)}` : ""}`;
  return `Stopped with ${what} still open.`;
}

/** A turn an agent has started, once. */
function noteActivity(quietly = false) {
  for (const item of state.activity) {
    if (!item.working) continue;
    arrive(`${liveKey(item)}:${item.started_at ?? ""}`, { id: item.card_id, project_id: item.project_id }, quietly);
  }
}

/** The lines a conversation's agent said aloud since the App was opened, and what its machine noted. */
function noteSaid(detail) {
  const card = detail?.card;
  if (!card || isFresh(card.id) || detail.shown) return;
  for (const message of detail.messages ?? []) {
    if (!["said", "note"].includes(message.role) || message.created_at < openedAt - 10) continue;
    arrive(`${card.id}\n${message.role}\n${message.created_at}\n${fingerprint(message.text)}`, card);
  }
  // A conversation can be read before the first lists are back. What it waits for since before the App opened stays quiet.
  noteCard(card, !arrivals.seeded);
  noteTaskEnd(card, !arrivals.seeded);
}

/**
 * An open sheet of what an agent asks is drawn again when that changes, and closes once it is gone, as when it was
 * answered on another device. Something else asked meanwhile leaves it as it is.
 */
function refreshAskSheet() {
  const sheet = document.getElementById("ask-sheet");
  const card = sheet && cardNow(sheet.dataset.card);
  if (!card) return;
  const one = waitingOn(card).find((candidate) => candidate.ask.id === sheet.dataset.ask);
  if (!one) closeSheet();
  else if (sheet.dataset.signature !== askSignature(one)) openAsk(one);
}

const askSignature = (one) => JSON.stringify([one.ask?.id, one.ask?.plan ?? null]);

/** What waits on the user, with its options, over the page. */
function openAsk(card) {
  const one = shownOn(card);
  openSheet(`${[agentName(one), askedFor(one)].filter(Boolean).join(" ")} · ${BADGE[askKind(one)]}`,
    h("div", { class: "ask-sheet", id: "ask-sheet", "data-card": one.id, "data-ask": one.ask?.id, "data-press": pressKey(one), "data-signature": askSignature(one) },
      h("div", { class: "ask-sheet-title muted truncate" }, one.title),
      askPanel(one, true, true)));
}

// ---- the presence and the cards -------------------------------------------------------

// ---- the talk bar --------------------------------------------------------------------
// On a desktop one bar along the foot of every screen talks: the orb with whom it talks to, and the box. On Home the
// orb is in the middle of the page, and its names with it. With no conversation open the box goes to the agents picked;
// in a conversation it is that conversation's own box, and in a room the room's. It is made once and kept, so what is
// typed in it survives every repaint.
const talk = { root: null, slot: null, box: null, pictures: null, bar: null, send: null, shown: null, roomKey: null };

function talkBar() {
  if (!talk.root) {
    talk.box = h("textarea", {
      id: "message", rows: "1", "data-keep": "talk",
      onInput: () => { fitBox(talk.box); paintWbSend(); },
      onKeydown: (event) => { if (event.key === "Enter" && !event.shiftKey && !event.isComposing) { event.preventDefault(); sendPresence(); } },
      onPaste: (event) => pastePictures(event, TALK_BOX, voiceTargets),
    });
    talk.send = h("button", { class: "send", id: "send", onClick: () => sendPresence() }, "Send");
    talk.pictures = picturesRow(TALK_BOX);
    talk.bar = takesDrops(h("div", { class: "chatbar", id: "message-bar" }, talk.pictures, attachButton(TALK_BOX, voiceTargets), talk.box, repliesButton(talk.box, "replies"), talk.send),
      TALK_BOX, voiceTargets);
    talk.slot = h("div", { class: "talk-slot" });
    talk.root = h("section", { class: "talk-bar", id: "talk-bar", "aria-label": "Message" }, voiceDock(), talk.slot);
  }
  orbs.dock.orb.start();
  return talk.root;
}

/** Puts a box in the bar: the picked agents', a conversation's or a room's. */
function mountTalk(node) {
  if (!talk.slot || talk.shown === node) return;
  talk.shown = node;
  replace(talk.slot, node);
}

/** The bar's box when no conversation is open: the picked agents', or the open room's. A conversation puts its own in. */
function paintTalk() {
  if (!shell.talk || state.phone || state.openCard) return;
  const room = inRoom() ? openRoom() : null;
  if (room) {
    // The room's box is made again only when what it shows changes, keeping the words typed and the caret.
    const key = JSON.stringify([room.id, Boolean(rooms.dictated[room.id]), dictation.room === room.id, rooms.sending.has(room.id), roomPicks(room.id),
      roomMembers(room).map((member) => [member.key, member.handle, machineOnline(member.machine_id, member.project?.online)])]);
    if (talk.roomKey !== key || !talk.shown?.isConnected) {
      const was = document.getElementById("room-message");
      const caret = was && document.activeElement === was ? [was.selectionStart, was.selectionEnd] : null;
      talk.roomKey = key;
      mountTalk(roomComposer(room));
      const box = document.getElementById("room-message");
      if (box?.value) fitBox(box);
      if (box && caret && !box.readOnly) { box.focus({ preventScroll: true }); box.setSelectionRange(...caret); }
    }
  } else {
    talk.roomKey = null;
    mountTalk(talk.bar);
  }
  paintTalkBox();
  paintTargets();
}

/** The open conversation's box on the screen: in the bar on a desktop, under the conversation on a phone. */
const conversationBox = () => (state.phone ? hosts.composer : talk.slot)?.querySelector("#message") ?? null;

/**
 * Who gets the next words, at the orb wherever it is, a badge each. A badge drops its agent when there is more than one.
 * In a conversation it is that conversation's agent alone. From the start of a recording until its words go out it is
 * whom that recording is for, solid, whatever is opened or picked meanwhile. In a room the room's own badges say it on a
 * desktop. A phone's chip has room for one, with all the names.
 */
function paintTargets() {
  const row = orbs.dock?.targets;
  if (!row) return;
  const words = wordsTo();
  const room = orbInRoom() ? openRoom() : null;
  row.hidden = Boolean(room) && !state.phone;
  row.classList.toggle("recording", Boolean(words));
  const badge = (name, key = null, card = null) => ({ name, key, card });
  let fixed = true;
  let badges;
  if (room) badges = [badge(roomPickNames(room) || room.name)];
  else if (words) {
    const [only, more] = words.cards;
    badges = [badge(words.names || namesOf(voiceTargets()), more ? null : only ?? null, only && !more ? targetFor(only) : null)];
  } else if (state.openCard && state.detail) badges = [badge(agentName(state.detail.card), keyOf(state.detail.card), state.detail.card)];
  else {
    fixed = state.phone;
    badges = selectedIds().map((key) => [key, targetFor(key)]).filter(([, card]) => card).map(([key, card]) => badge(agentName(card), key, card));
    if (state.phone && badges.length > 1) badges = [badge(namesOf(voiceTargets()))];
  }
  const signature = JSON.stringify(badges.map(({ name, key }) => [name, key]));
  if (row.dataset.signature !== signature) {
    row.dataset.signature = signature;
    replace(row, badges.length
      ? [h("span", { class: "to" }, "To"), ...badges.map(({ name, key, card }) => h("button", {
          class: "target truncate", "data-project": card && targetOf(card).projectName, "data-project-id": card?.project_id, "data-agent": key,
          "data-whole": name, "data-tip": badges.length > 1 ? `Stop talking to ${name}` : null,
          onClick: () => { if (badges.length > 1) selectProject(key, true); },
        }, name))]
      : [h("span", { class: "to none" }, "No agent picked")]);
    // An agent gone to History is no longer whom the box talks to either.
    paintTalkBox();
  }
  for (const each of row.querySelectorAll(".target")) each.disabled = fixed;
}

/** The box says whom it goes to. */
function paintTalkBox() {
  if (!talk.box) return;
  const names = namesOf(voiceTargets());
  talk.box.placeholder = names ? `Message ${names}` : "Message";
  talk.box.setAttribute("aria-label", talk.box.placeholder);
  talk.send.setAttribute("aria-label", names ? `Send to ${names}` : "Send");
}

let presenceSending = false;
/** The bar's box empties at once, as a conversation's does, and what was in it comes back when nothing could be sent. */
async function sendPresence() {
  const text = talk.box.value.trim();
  const targets = voiceTargets();
  if (!targets.length) { toast("Pick an agent"); return; }
  // Send with nothing typed sends the pictures and files waiting, or the whiteboard on screen, when it changed.
  if (presenceSending || (!hasToSend(TALK_BOX, text) && !targets.some((card) => whiteboardGoesWith(card.id)))) return;
  if (picturesRefused(TALK_BOX, targets)) return;
  presenceSending = true;
  talk.box.value = "";
  talk.box.style.height = "";
  const pictures = takePictures(TALK_BOX);
  talk.bar.classList.remove("ready");
  talk.send.disabled = true;
  talk.send.setAttribute("aria-busy", "true");
  repaintOrb();
  try {
    if (!(await sendToAll(targets, text || pictureWords(pictures) || WB_LOOK, talk.send, pictures))) {
      putPicturesBack(TALK_BOX, pictures);
      if (!talk.box.value.trim()) {
        talk.box.value = text;
        fitBox(talk.box);
      }
    }
  } finally {
    presenceSending = false;
    talk.send.disabled = false;
    talk.send.removeAttribute("aria-busy");
    paintWbSend();
    repaintOrb();
  }
}

/** Send is blue when it has something to send: words, pictures or files in the box, or the whiteboard on screen changed since it went. */
function paintWbSend() {
  if (talk.bar) talk.bar.classList.toggle("ready", hasToSend(TALK_BOX, talk.box.value) || (Boolean(wb.cardId) && whiteboardGoesWith(wb.cardId)));
  if (wb.sendRow) wb.sendRow.classList.toggle("ready", Boolean(wb.message.value.trim()) || (Boolean(wb.cardId) && whiteboardGoesWith(wb.cardId)));
}

/** Whether a run or terminal session is a conversation's own. */
const runsIn = (item, card) => item.card_id === card.id || (item.source !== "run" && Boolean(card.session_id) && item.session_id === card.session_id);

/**
 * What one agent's tile answers for: its own conversation and what runs in it. A project's first tile also answers for
 * what has no tile of its own: its rooms' conversations, those not on Home, and a session in a terminal its machine
 * has not made a conversation of, as one from before does not. A row in a card answers for itself, as a card does, and
 * so does a phone's row for what is at work in a room or a terminal (`work`).
 */
function tileScope(tile, tiles) {
  const { project, card } = tile;
  // A Director's tile stands in for the project's others only when it is the project's one agent's.
  const first = (tiles.find((other) => !other.work && !isDirector(other.card)) ?? tiles[0]) === tile;
  const tiled = tiles.flatMap((other) => [other.card, ...(other.children ?? [])]).filter(Boolean);
  const terminals = tiles.filter((other) => other.work && !other.card).map((other) => other.key);
  const cards = state.cards.filter((candidate) => candidate.project_id === project.id && candidate.stage !== "history"
    && (candidate.id === card?.id || (first && !tiled.some((other) => other.id === candidate.id))));
  const theirs = (item) => (terminals.includes(liveKey(item)) ? liveKey(item) === tile.key
    : (card && runsIn(item, card)) || (first && !tiled.some((other) => runsIn(item, other))));
  const items = liveFor(project).filter(theirs);
  // A turn held for the user, by a card that asks or by a run that says it waits before its card does.
  const holds = cards.some((candidate) => candidate.ask && !heldBy(candidate)) || state.activity.some((item) => item.source === "run" && item.project_id === project.id
    && item.machine_id === project.machine_id && theirs(item) && turnWaits(item.card_id));
  // A Director's open decisions wait for the user too, whatever it does meanwhile.
  return { first, cards, items, holds, waits: holds || cards.some((candidate) => decisionsOf(candidate).length > 0) };
}

/** Of these conversations, the latest that asks something decided on a card. A secret is answered under Decisions. */
const latestAsk = (cards) => cards.map(shownOn).filter((one) => one.ask && !isSecretAsk(one)).sort((a, b) => b.updated_at - a.updated_at)[0] ?? null;

/**
 * One agent, as it is now: its name, how it stands, the board card it works on or what it said last, and the decision it
 * waits on in words. Details opens the conversation. Its voice switches on the card, blue while muted, and its settings
 * button opens its project's sheet. A click anywhere else on the card picks it to talk to; a click on its name renames
 * it. `tiles` are its project's tiles on Home, of which the first also shows what runs in the project outside them.
 */
function projectCard(tile, tiles = [tile]) {
  const { project, card, key } = tile;
  const scope = tileScope(tile, tiles);
  const offline = !projectOnline(project);
  const items = offline ? [] : scope.items;
  const live = (card && liveOf(card)) ?? items.find((item) => item.working) ?? null;
  const working = !offline && (Boolean(live?.working) || scope.cards.some((candidate) => IN_MOTION.includes(candidate.stage)) || (!card && Boolean(project.busy)));
  const asking = scope.cards.flatMap(waitingOn);
  const waits = !offline && scope.waits;
  // A plan its Director answers in the user's place, who may still proceed it themselves.
  const held = offline ? null : asking.find(heldBy) ?? null;
  // Asks between this agent (or, for room-only sessions, the project's first tile) and other agents.
  const asks = offline ? { waitingOn: [], askedBy: [] } : asksOf(project, card, scope.first);
  const waitsFor = offline ? null : waitWords(project, card, scope.first);
  const step = stepOf(live);
  // A secret it waits for comes first: the agent is at work, but held until the user answers.
  const secret = asking.find(isSecretAsk);
  const paired = !unpaired(project.machine_id);
  // What runs on this tile, leaving out one whose turn stays open only while it waits for the user, such
  // as on its plan; so nothing of the project runs out of sight of its first tile.
  const busy = offline ? [] : items.filter((item) => item.working && !decisionHolds(item.card_id));
  const others = busy.filter((item) => item !== live).length;
  const more = others ? ` · ${others} more at work` : "";
  // What waits for the user comes before what the agent is doing: a plan waiting for Proceed keeps
  // the agent's turn open, and its last step would say it is still writing it.
  const status = !paired ? "Not paired"
    : offline ? "Offline"
    : secret ? `Waiting for ${secret.ask.secret}`
    : waits ? `Waiting for you${busy.length ? ` · ${busy.length} at work` : ""}`
    : held ? `With ${heldBy(held)}${busy.length ? ` · ${busy.length} at work` : ""}`
    // Its Proceed waits for room while the project has as many agents at work as its machine allows.
    : card?.stage === "queued" && !liveOf(card) ? `Queued${more}`
    : working ? workWords(live, step, more)
    // Its agent asked another, as in a room, and waits on the answer.
    : asks.waitingOn.length ? `Waiting on ${joinNames(asks.waitingOn)}`
    : live?.source === "terminal" ? "In a terminal"
    : others ? `Ready${more}`
    : "Ready";
  // Only a status that shows a step follows the steps as they change.
  const followsSteps = paired && !offline && !secret && !waits && !held && !(card?.stage === "queued" && !liveOf(card)) && working && live;
  const words = card ? lastWords({ ...card, ask: null }) : live?.title ?? "";
  // The decision it waits on, made right on the card: the one shown of its latest conversation.
  const asked = offline ? null : latestAsk(scope.cards);
  // A Director's tile offers no decision of another conversation's: a Proceed there would read as its own.
  const decision = asked && !(isDirector(card) && asked.id !== card.id) ? cardDecision(asked, project) : null;
  // Its line says what the decision is about, so nothing is decided blind, and Details opens the conversation that asks.
  // Else the title of the board card it works on takes the place of its last words, which go to the tooltip.
  const opens = asked ?? card;
  const task = asked ? null : boardCardOf(card);
  const line = asked ? lastWords(asked) : task ? endedWork(task) : words;
  // Done, with its conversation still here: Clear moves it to History and the tile leaves Home, the project's last to the sidebar's list.
  // Not while anything still runs in it or waits on it, nor while its session is open in a terminal.
  const clearable = Boolean(card) && !isDirector(card) && paired && !offline && !working && !waits && !secret
    && ["your_turn", "drafting"].includes(card.stage) && !card.ask && !openInTerminal(card) && live?.source !== "terminal"
    && !asks.waitingOn.length && !asks.askedBy.length;
  const clear = clearable && !decision ? h("button", {
    class: "row-act quiet", "data-action": "clear", "data-project": project.name, "data-card": card.id, "data-tip": "Moves this conversation to History",
    onClick: (event) => { event.stopPropagation(); clearCard(card); },
  }, "Clear") : null;
  // Two buttons at most: this agent's voice on this device, blue while muted, and settings, which opens its sheet as a right click does.
  const mute = h("button", {
    class: "card-mute", "data-action": "mute", "data-project": project.name, "data-project-id": project.id, "data-card": card?.id ?? null,
    onClick: (event) => {
      event.stopPropagation();
      muteAgent(tile, !agentMuted(project.id, card?.id));
      paintMute(event.currentTarget, project.id, card?.id);
    },
  });
  paintMute(mute, project.id, card?.id);
  const label = card ? agentLabel(card) : project.name;
  const settings = h("button", {
    class: "card-settings", "aria-label": `${label} settings`, "data-tip": "Settings", "data-action": "settings", "data-project": project.name,
    onClick: (event) => { event.stopPropagation(); openCardFacts(project, card); },
  }, icon("settings", 17));
  // Its text is no button, so that a press on it picks the agent and a pull moves the card, as anywhere else on it.
  const details = line || opens ? h("button", {
    class: "row-act quiet card-details", "data-action": "open", "data-project": project.name, "aria-label": `${label} details`, "data-tip": opens ? opens.title : null,
    onClick: (event) => {
      event.stopPropagation();
      turnTo(asked);
      return opens ? openCard(opens.id) : continueSession({ id: live.session_id, project_id: live.project_id, card_id: live.card_id });
    },
  }, "Details") : null;
  const answers = decision ? decision.buttons : clear;
  const facts = nameFacts(project, card);
  const mood = moodOf({ offline: !paired || offline, waits: (!offline && scope.holds) || Boolean(secret), open: waits, queued: (card?.stage === "queued" && !liveOf(card)) || Boolean(held), working, step,
    waitingOn: Boolean(waitsFor) });
  // The agents it started, each a row at its foot. While one of them works, its one line pulses for it.
  const children = tile.children ?? [];
  const rowsWork = !offline && children.some((child) => childFacts(project, child).state === "working");
  // A conversation's agent can be named: a click on its name edits it in place. A Director goes by its project's name.
  const name = card && !isDirector(card)
    ? h("button", { class: "agent-name truncate", "data-action": "rename", "data-project": project.name, "data-card": card.id, "aria-label": `Rename ${label}`, "data-tip": facts, "data-whole": label,
        onClick: (event) => { event.stopPropagation(); renameAgent(event.currentTarget, card); } }, label)
    : h("span", { class: "agent-name truncate", "aria-label": label, "data-tip": facts, "data-whole": label }, label);
  return h("section", {
    class: `agent project-card ${offline ? "offline" : ""} ${selectedIds().includes(key) ? "picked" : ""}`,
    "data-project": project.name, "data-project-id": project.id, "data-agent": key, "data-card": card?.id ?? null, "data-number": card?.number ?? null,
    "data-spawned-by": card?.spawned_by ?? null, "data-depth": tile.depth || null,
    style: tile.depth ? `--depth: ${Math.min(tile.depth, 3)}` : null,
    "data-name": label, "data-harness": cardHarness(card, project), "data-machine": project.machine_name,
    "data-helpers": (!offline && helpersOf(live).length) || null,
    "data-state": offline ? "offline" : waits ? "asking" : held ? "waiting-on" : working ? "working" : waitsFor ? "waiting-on" : "ready",
    "data-held-by": held ? heldBy(held) : null,
    // Something runs on it, also while it waits on a decision, or in one of its rows: a light runs along its top, and its line pulses.
    "data-busy": (waits || held ? busy.length > 0 : working) || rowsWork ? "" : null,
    onClick: (event) => {
      if (event.target.closest("button, input, label, a") || Date.now() - drag.endedAt < 300) return;
      selectProject(key, event.ctrlKey || event.metaKey || event.shiftKey);
    },
    onPointerdown: (event) => holdCard(event, key),
    // A right click opens the project's sheet, as its settings button does: its facts, this agent's voice, auto-approve, Replay and its Board.
    onContextmenu: (event) => {
      event.preventDefault();
      openCardFacts(project, card);
    },
  },
    // Whom it talks to, its name, its voice and settings, with how it stands on a line under them. What it leaves out is in the name's tooltip.
    h("div", { class: "card-head" },
      // How it stands, as its own small orb, before whom it talks to.
      miniOrb(mood, { projectId: project.id, cardId: card?.id, live: working ? live : null, tip: mood === "waiting-on" ? waitsFor : null }),
      agentMark(project, 17, null, card),
      name,
      h("div", { class: "card-status", "data-live": followsSteps ? liveKey(live) : null, "data-more": more || null,
        // Whom it answers comes before its step, and stays as the step changes.
        "data-lead": paired && working && asks.askedBy.length ? `Answering ${joinNames(asks.askedBy)}` : null,
        "data-lines": "", "data-tip": !paired ? PAIR_TIP : workTip(followsSteps ? live : null, step, working && asks.askedBy.length ? `Answering ${joinNames(asks.askedBy)}` : null) },
        h("span", { class: "status-text truncate" }, status)),
      mute, settings),
    line || opens ? h("div", {
      class: "card-words", "data-task": task?.id ?? null, "data-whole": task ? line : null, "data-tip": task ? words || null : opens ? opens.title : null,
    }, line || opens.title) : null,
    // The way to its conversation at the left, and what can be decided at the right.
    details || answers ? h("div", { class: `card-acts ${decision?.options ? "options" : ""}` }, details, answers ? h("div", { class: "card-answers" }, answers) : null) : null,
    children.length ? h("div", { class: "child-rows", role: "group", "aria-label": `Spawned by ${label}` }, children.map((child) => childRow(project, child))) : null);
}

// What each card on Home was drawn from, to notice when it has to be made again.
const tileLooks = new WeakMap();

/** A tile's card on a desktop's Home, which remembers what it was drawn from. */
function homeCard(tile, look = tileLook(tile)) {
  const card = projectCard(tile, tile.siblings);
  tileLooks.set(card, look);
  return card;
}

/**
 * Everything a tile's card shows and its buttons act on, but what changes in place: its agent's step, its small orbs,
 * whether it is picked to talk to, and its voice's switch. Its facts are read here too, so the models they name are asked
 * for again every minute (loadModels) while Home stays as it is.
 */
function tileLook(tile) {
  const { project, card, children } = tile;
  const scope = tileScope(tile, tile.siblings);
  const agents = [card, ...children];
  const conversations = new Set([...agents, ...scope.cards].filter(Boolean));
  const items = new Set([...scope.items, ...agents.map((agent) => agent && liveOf(agent))].filter(Boolean));
  return JSON.stringify([tile.depth, scope.first, scope.holds, scope.waits, latestAsk(scope.cards)?.id,
    projectLook(project), projectOnline(project), Boolean(unpaired(project.machine_id)), agentSwitches.has(project.id), card ? null : Boolean(project.busy),
    // Each agent on it by name, with whom it asks and answers. A name can change because another agent came or went.
    agents.map((agent) => [agent ? agentLabel(agent) : project.name, cardHarness(agent, project), nameFacts(project, agent), asksOf(project, agent, agent === card && scope.first)]),
    [...conversations].map((one) => [conversationLook(one), waitingOn(one).map(isPressed)]),
    [...items].map((item) => [activityLook(item), item.session_id, decisionHolds(item.card_id)])]);
}

/** What the tooltip on an agent's name says it leaves out: its facts, then who started it. */
function nameFacts(project, card) {
  const spawner = spawnerLabel(card);
  return [...cardFacts(project, card).map(([, value]) => value), spawner ? `Spawned by ${spawner}` : null].filter(Boolean).join(" · ");
}

/**
 * How an agent another one started stands, as its row in that one's card says it, in the order of a card's status. It
 * never waits for the user there: one that does has a card of its own.
 */
function childFacts(project, child) {
  const paired = !unpaired(project.machine_id);
  const offline = !projectOnline(project);
  const live = offline ? null : liveOf(child);
  // A plan its Director decides on, which the user may still proceed in its conversation.
  const held = offline ? null : heldBy(child);
  const queued = child.stage === "queued" && !live;
  const working = !offline && (Boolean(live?.working) || IN_MOTION.includes(child.stage));
  const asks = offline ? { waitingOn: [], askedBy: [] } : asksOf(project, child, false);
  const step = stepOf(live);
  // Whom it answers comes before its step, and stays as the step changes.
  const lead = paired && working && asks.askedBy.length ? `Answering ${joinNames(asks.askedBy)}` : null;
  const status = !paired ? "Not paired"
    : offline ? "Offline"
    : held ? `With ${held}`
    : queued ? "Queued"
    : working ? workWords(live, step)
    : asks.waitingOn.length ? `Waiting on ${joinNames(asks.waitingOn)}`
    : live?.source === "terminal" ? "In a terminal"
    : "Ready";
  // Only a status that shows a step follows the steps as they change.
  const follows = paired && !offline && !held && !queued && working && Boolean(live);
  return {
    paired, offline, live, held, step, lead, status, follows,
    state: offline ? "offline" : held ? "waiting-on" : working ? "working" : waitWords(project, child) ? "waiting-on" : "ready",
  };
}

/**
 * An agent another one started, as a row at the foot of the card it is drawn in: its small orb, its agent's mark, its
 * name and how it stands, and under them the title of the board card it works on, if it has one. A click opens its
 * conversation beside Home, Ctrl or ⌘ adds it to whom the bar talks to, and a right click opens its own sheet. It has no
 * line to the orb of its own: light to and from it runs along its card's.
 */
function childRow(project, child) {
  const facts = childFacts(project, child);
  const key = keyOf(child);
  const label = agentLabel(child);
  const task = boardCardOf(child);
  return h("button", {
    type: "button", class: `child-row ${selectedIds().includes(key) ? "picked" : ""}`,
    "data-project": project.name, "data-project-id": project.id, "data-agent": key, "data-card": child.id, "data-number": child.number ?? null,
    "data-spawned-by": child.spawned_by ?? null, "data-harness": cardHarness(child, project), "data-held-by": facts.held,
    "data-helpers": (facts.live && helpersOf(facts.live).length) || null,
    "data-name": label, "data-whole": label, "aria-label": label, "data-state": facts.state, "data-tip": nameFacts(project, child),
    onClick: (event) => {
      if (event.ctrlKey || event.metaKey || event.shiftKey) selectProject(key, true);
      else openCard(child.id);
    },
    onContextmenu: (event) => {
      event.preventDefault();
      event.stopPropagation();
      openCardFacts(project, child);
    },
  },
    agentOrb(project, child),
    harnessMark(cardHarness(child, project), 15),
    h("span", { class: "child-name truncate" }, label),
    h("div", { class: "card-status", "data-live": facts.follows ? liveKey(facts.live) : null, "data-lead": facts.lead,
      "data-lines": "", "data-tip": !facts.paired ? PAIR_TIP : workTip(facts.follows ? facts.live : null, facts.step, facts.lead) },
      h("span", { class: "status-text truncate" }, facts.status)),
    task ? h("span", { class: "child-task truncate", "data-task": task.id, "data-whole": endedWork(task), "data-tip": nameFacts(project, child) }, endedWork(task)) : null);
}

/**
 * What a card on a desktop's Home lets the user decide there: the phone row's decision, and Later beside a plan's
 * Proceed, which puts the plan on the board. `options` when the buttons are a question's answers.
 */
function cardDecision(card, project) {
  const decision = rowDecision(card, project);
  if (Array.isArray(decision)) return { buttons: decision, options: true };
  if (askKind(card) !== "plan") return { buttons: [decision], options: false };
  const tags = { "data-project": project.name, "data-card": card.id, ...decidingLook(card) };
  const later = h("button", {
    class: "row-act quiet", "data-action": "later", ...tags, "data-tip": "Puts this plan on the board, in To do, for later",
    onClick: (event) => { event.stopPropagation(); laterPlan(card, card.ask.plan); },
  }, "Later");
  // Schedule is the owner's: on a project shared with this App, a plan has Later and its decision alone.
  if (!ownsProject(card.project_id)) return { buttons: [later, decision], options: false };
  // The phone row's one decision is Schedule when the plan proposes its times, else Proceed; here both are.
  const other = card.plan_schedule
    ? h("button", { class: "row-act quiet", "data-action": "proceed", ...tags, "data-tip": "Lets it carry out this plan now", onClick: (event) => { event.stopPropagation(); proceedPlan(card, card.ask.plan); } }, "Proceed")
    : h("button", { class: "row-act quiet", "data-action": "schedule", ...tags, "data-tip": "Sets when it runs", onClick: (event) => { event.stopPropagation(); schedulePlan(card, card.ask.plan); } }, "Schedule");
  return { buttons: [later, other, decision], options: false };
}

/**
 * Mutes an agent on this device, or lets it be heard. A project with one agent is muted as a whole, as it was before it
 * had more, so its next conversation stays muted; one of several agents is muted alone. Unmuting lets the project be heard.
 */
function muteAgent({ project, card }, muted) {
  const alone = !card || agentsOf(project).every((other) => other.id === card.id);
  if (muted) { muteProject(alone ? project.id : card.id, true); return; }
  if (card) muteProject(card.id, false);
  muteProject(project.id, false);
}

/**
 * Names an agent on every App: the name shows at once, and goes back if its machine refuses it. An empty name gives it
 * back its project's name and number.
 */
async function nameAgent(card, typed) {
  const name = typed.trim().slice(0, 40) || null;
  const before = state.cards.find((candidate) => candidate.id === card.id)?.name ?? null;
  if (name === before) return;
  const named = (value) => {
    state.cards = state.cards.map((candidate) => candidate.id === card.id ? { ...candidate, ...value } : candidate);
    if (state.detail?.card.id === card.id) state.detail = { ...state.detail, card: { ...state.detail.card, ...value } };
    paint();
    repaintOrb();
  };
  presses++;
  named({ name });
  try {
    named(await api("POST", `/v1/cards/${card.id}/name`, { name: name ?? "" }));
  } catch (error) {
    named({ name: before });
    toast(error);
  }
}

/** A click on an agent's name on its tile edits it in place: Enter or leaving the box keeps it, Escape does not. */
function renameAgent(button, card) {
  const input = h("input", {
    class: "agent-name rename", id: "agent-rename", "data-card": card.id, value: card.name ?? "", maxlength: "40",
    placeholder: agentLabel({ ...card, name: null }), "aria-label": `Name for ${agentLabel(card)}`,
  });
  let done = false;
  const finish = (keep) => {
    if (done) return;
    done = true;
    const typed = input.value;
    input.blur();
    // The name comes back as a button, with what was typed once it is kept.
    paintMain(false);
    if (keep) nameAgent(card, typed);
  };
  input.addEventListener("keydown", (event) => {
    event.stopPropagation();
    if (event.key === "Enter") { event.preventDefault(); finish(true); }
    if (event.key === "Escape") { event.preventDefault(); finish(false); }
  });
  input.addEventListener("blur", () => finish(true));
  input.addEventListener("click", (event) => event.stopPropagation());
  button.replaceWith(input);
  input.focus();
  input.select();
}

/** Renaming from a conversation's list, on a phone as on a desktop: a sheet with its name. */
function nameSheet(card) {
  const input = h("input", {
    id: "agent-name-input", value: card.name ?? "", maxlength: "40", placeholder: agentLabel({ ...card, name: null }), "aria-label": "Name",
    onKeydown: (event) => { if (event.key === "Enter") { event.preventDefault(); save(); } },
  });
  const save = () => { closeSheet(); nameAgent(card, input.value); };
  openSheet("Rename", h("div", { class: "reply-form" }, input),
    h("div", { class: "sheet-actions" },
      h("button", { class: "btn", id: "agent-name-cancel", onClick: closeSheet }, "Cancel"),
      h("button", { class: "btn primary", id: "agent-name-save", onClick: save }, "Save")));
}

/** A card's voice button as its agent stands: a grey speaker while it is heard, a blue crossed one while it is muted here. */
function paintMute(button, projectId, cardId = null) {
  const muted = agentMuted(projectId, cardId);
  paintSpeaker(button, muted, 17);
  button.setAttribute("aria-label", "Mute");
  button.dataset.tip = muted ? "Unmute this agent's voice" : "Mute this agent's voice";
}

function paintSpeaker(button, muted, size) {
  button.classList.toggle("on", muted);
  button.setAttribute("aria-pressed", muted ? "true" : "false");
  replace(button, icon(muted ? "volumeOff" : "speaker", size));
}

/** Beside the usage rings: silences the whole App on this device. It looks as a card's voice button does. */
function muteAllButton() {
  const button = h("button", { class: "mute-all", id: "mute-all", "aria-label": "Mute everything", onClick: () => { muteAll(!allMuted()); show(); paint(); } });
  const show = () => {
    paintSpeaker(button, allMuted(), state.phone ? 22 : 18);
    button.dataset.tip = allMuted() ? "Unmute" : "Mute everything";
  };
  show();
  return button;
}

const PAIR_TIP = "Type the code this App shows, in Settings, into that machine's Bridge Service to send it work from here";

// Agents picked for projects whose machines have not said so yet, by project: the agent, and when the machine took it.
// A read of the projects that set out before the machine took it would bring back the agent before, so the pick
// holds until the machine lists it, or until a read that set out after says otherwise.
const pendingAgents = new Map();
// Switches on their way, by project. A message to the project waits for its switch, so it reaches the agent picked.
const agentSwitches = new Map();

/** The projects as a machine listed them, with the agents picked here that it has not listed yet. `since` is when the read set out. */
function withPendingAgents(projects, since) {
  return projects.map((project) => {
    const pending = pendingAgents.get(project.id);
    if (!pending) return project;
    if (project.harness === pending.harness || (pending.settled && since > pending.settled)) {
      pendingAgents.delete(project.id);
      return project;
    }
    return { ...project, harness: pending.harness };
  });
}

/** The agents a project's machine lets it switch between. None from a machine from before. */
const offeredFor = (project) => (project.offered ?? []).filter((harness) => HARNESS[harness]);

/**
 * The agent program a conversation talks to: its pinned or session harness once known, else its project's.
 * During an optimistic project-default switch, an unpinned draft matching the previous default follows the switch.
 */
function cardHarness(card, project) {
  if (!card) return project?.harness ?? null;
  // A Director's is its own, whatever its project's agents are switched to.
  if (card.session_id || isDirector(card)) return card.harness || project?.harness || null;
  const pending = project && pendingAgents.get(project.id);
  if (pending && card.harness === pending.before) return project.harness;
  return card.harness || project?.harness || null;
}

/**
 * Whom a project's new conversations talk to, as its agent's maker's mark. Where its machine offers another
 * agent it is a button, which lists them with their marks and switches to the one picked.
 */
function agentMark(project, size = 17, pick, card = null) {
  // A conversation its agent has begun with (or pinned to a specific harness) keeps that agent; picking another starts a new agent beside it.
  const shown = cardHarness(card, project);
  const begun = Boolean(card?.session_id || (card?.harness && shown && shown !== project.harness));
  const name = HARNESS[shown] ?? shown;
  const mark = harnessMark(shown, size);
  const offered = offeredFor(project);
  // The agent on a project shared with this App is its owner's to pick, and a Director keeps the one it began on.
  if (!offered.some((harness) => harness !== shown) || !ownsProject(project.id) || isDirector(card)) return mark;
  for (const attribute of ["role", "aria-label", "data-tip"]) mark.removeAttribute(attribute);
  const switching = agentSwitches.has(project.id);
  return h("button", {
    class: "agent-mark", "data-action": "harness", "data-project": project.name, "data-project-id": project.id, "data-harness": shown,
    "aria-label": `Agent: ${name}`, "aria-haspopup": "menu", "data-tip": name, ...pressedLook(switching),
    onClick: (event) => {
      event.stopPropagation();
      openMenu(event.currentTarget, offered.map((harness) => ({
        id: `agent-${harness}`, selected: harness === shown, attributes: { "data-harness": harness },
        label: h("span", { class: "agent-choice" }, harnessMark(harness, 16), h("span", {}, HARNESS[harness])),
        onSelect: () => {
          if (begun && harness === shown) return;
          switchAgent(project, harness);
          if (begun) openFresh({ ...project, harness });
          pick?.();
        },
      })), { label: `Agent for ${project.name}` });
    },
  }, mark);
}

/**
 * Gives a project another agent on its machine. Its mark changes at once; a refusal puts the agent before
 * back. The conversation its card shows is then a new one, since Home talks to the project's agent.
 */
async function switchAgent(project, harness) {
  const before = state.projects.find((candidate) => candidate.id === project.id) ?? project;
  if (harness === before.harness || agentSwitches.has(project.id) || mayNotSendTo(project.machine_id)) return;
  const repaint = () => {
    if (!state.phone && projectEntry(project.id)) paintSidebar();
    if (pageShown()) paintMain(false);
  };
  const show = (agent) => {
    state.projects = state.projects.map((candidate) => candidate.id === project.id ? { ...candidate, harness: agent } : candidate);
    repaint();
  };
  pendingAgents.set(project.id, { harness, before: before.harness, settled: 0 });
  const switching = invoke("set_harness", {
    projectId: project.id, machineId: project.machine_id, projectName: project.name, machineName: project.machine_name, harness,
  });
  agentSwitches.set(project.id, switching);
  show(harness);
  try {
    await switching;
    const pending = pendingAgents.get(project.id);
    if (pending?.harness === harness) pending.settled = Date.now();
  } catch (error) {
    pendingAgents.delete(project.id);
    show(before.harness);
    toast(error);
  } finally {
    agentSwitches.delete(project.id);
    repaint();
    loadAll();
  }
}

const ACCESS_WORD = { read_only: "Read only", edit_folder: "Edit this folder", full_access: "Full access" };

/**
 * A project's sheet shows the pick for its next agent. An agent's sheet follows its own program and the level
 * it ran on, including a level the program chose for itself.
 */
function cardFacts(project, card = null) {
  loadModels();
  const machine = state.machines.find((known) => known.id === project.machine_id)
    ?? { id: project.machine_id, name: project.machine_name, online: project.online, last_seen: project.last_seen };
  const harness = cardHarness(card, project);
  const own = harness === project.harness;
  const model = card?.agent_model ?? (own ? project.agent_model : null) ?? chosenModel(harness, project.machine_id);
  const modelName = modelsFor(harness).find((offered) => offered.id === model)?.label ?? model;
  // The reasoning its next message runs with: the one picked in this App, else its machine's default. None is the agent program's own.
  const picked = card?.agent_effort ?? (own ? project.agent_effort : null) ?? chosenEffort(harness, project.machine_id, model);
  const live = card && liveOf(card);
  const working = live?.working ?? (card?.stage === "running");
  const last = working ? null : card?.last_effort;
  const effort = live?.effort ?? last ?? (working || !card?.session_id ? picked : null);
  const next = picked && picked !== effort ? `${effortLabel(picked)} reasoning picked for the next message` : null;
  // A Director changes no file itself: what its agents may do is the project's, on the project's own sheet.
  const access = isDirector(card) ? null : project.access;
  return [["Machine", machine.name], ["Status", machineState(machine).label], ["Agent", HARNESS[harness] ?? harness], modelName ? ["Model", modelName] : null,
    harness === "claude" || harness === "codex" ? ["Reasoning", effortLabel(effort) || "Default", next] : null,
    ACCESS_WORD[access] ? ["Access", ACCESS_WORD[access]] : null].filter(Boolean);
}

function factsList(project, card) {
  const facts = cardFacts(project, card);
  return h("div", { class: "facts", id: "card-facts", "data-facts": JSON.stringify(facts) },
    facts.map(([label, value, tip]) => h("div", { class: "fact", "data-tip": tip }, h("span", { class: "fact-label" }, label), h("span", { class: "fact-value selectable" }, value))));
}

// Whose facts the open sheet shows, to show them again once the machines have said what their agents run with.
let factsShown = null;

function refreshCardFacts() {
  const shown = document.getElementById("card-facts");
  const project = shown && factsShown && state.projects.find((known) => known.id === factsShown.project);
  if (!project) return;
  const card = factsShown.card && (state.cards.find((known) => known.id === factsShown.card.id) ?? factsShown.card);
  const now = factsList(project, card);
  if (now.dataset.facts !== shown.dataset.facts) shown.replaceWith(now);
  refreshVoicePicker(project);
}

/**
 * A project's sheet, from its card's settings button or a right click, or About in its conversation's menu: its facts, whether its agent
 * is heard, auto-approve, Hide, Replay while its last line can be heard again, and on a desktop its Board. Opened from an agent's
 * tile, `card` is that agent's conversation, whose voice its Voice switch is.
 */
function openCardFacts(project, card = null) {
  const facts = factsList(project, card);
  factsShown = { project: project.id, card };
  // Its machine is asked again what its agents run with and which voices it offers, which may have changed there since the App last read them.
  loadModels(true);
  loadVoices(true);
  const offline = !projectOnline(project);
  openSheet(card ? agentLabel(card) : project.name, h("div", { class: "facts-sheet" }, facts, cardControls(project, card), projectPeople(project, projectAccess(project))),
    h("div", { class: "sheet-actions" },
      // An agent's own: its conversation, and on a desktop Move to History once it is done, as its card's Clear.
      card && !isFresh(card.id) && !state.phone ? h("button", { class: "btn", id: "card-open", onClick: () => { closeSheet(); openCard(card.id); } }, "Open") : null,
      card && !state.phone && clearableNow(card) && state.openCard !== card.id ? h("button", { class: "btn", id: "card-clear", onClick: () => { closeSheet(); clearCard(card); } }, "Move to History") : null,
      // Another agent in the project, beside those it has, in the side menu at once and picked to talk to.
      h("button", { class: "btn", id: "card-new-agent", disabled: offline || Boolean(unpaired(project.machine_id)), onClick: () => { closeSheet(); if (state.phone) openFresh(project); else newAgent(project); } }, "New agent"),
      // A project's own: off the side menu on this device, or on a phone off Home, and back from the Hidden row. On a phone an
      // agent that goes by its project's name has the one sheet for both.
      !card || (state.phone && agentLabel(card) === project.name) ? h("button", { class: "btn", id: "card-hide", onClick: () => { closeSheet(); hideProject(project.id, !hiddenProjects().has(project.id)); } }, hiddenProjects().has(project.id) ? "Show" : "Hide") : null,
      state.phone ? null : h("button", { class: "btn", id: "card-board", disabled: offline, onClick: () => { closeSheet(); chooseBoardProjectQuietly(project.id); navigate("board"); } }, "Board"),
      replayable(project.id) ? h("button", { class: "btn", id: "card-replay", onClick: () => againLine(project.id) }, "Replay") : null,
      h("button", { class: "btn", id: "card-facts-close", onClick: closeSheet }, "Close")));
}

/** A project's switches in its sheet: whether its agent is heard, and whether it runs what it asks to without asking. Each follows what was saved. */
function cardControls(project, card = null) {
  const flip = (id, label, tip, isOn, set, ...before) => {
    const button = h("button", {
      class: `toggle ${isOn() ? "on" : ""}`, role: "switch", id, "aria-label": label, "aria-checked": String(isOn()), "data-tip": tip,
      onClick: async () => {
        await set(!isOn(), button);
        button.classList.toggle("on", isOn());
        button.setAttribute("aria-checked", String(isOn()));
      },
    });
    return settingRow(label, ...before.flat(), button);
  };
  const autoOn = () => state.projects.find((candidate) => candidate.id === project.id)?.access === "full_access";
  // A project's Director is switched in the Bridge window on its machine, with the agent program it runs on.
  return h("div", { class: "group facts-controls", id: "card-controls" },
    flip("card-voice", "Voice", "This agent's voice, on this device", () => !agentMuted(project.id, card?.id), (on) => {
      muteAgent({ project, card }, !on);
      for (const button of document.querySelectorAll(`.card-mute[data-project-id="${project.id}"]`)) paintMute(button, project.id, button.dataset.card);
    }, voicePick(project)),
    "access" in project && ownsProject(project.id) && !isDirector(card) ? flip("card-auto", "Auto-approve", "After Proceed it runs what it asks to without asking", autoOn, (on, button) => setAutoApprove(project, on, button)) : null);
}

/** Switches whether a project's agent runs what it asks to without asking, on its machine. */
async function setAutoApprove(project, on, button) {
  if (mayNotSendTo(project.machine_id)) return;
  button.disabled = true;
  button.classList.toggle("on", on);
  button.setAttribute("aria-pressed", on ? "true" : "false");
  try {
    await invoke("set_access", {
      projectId: project.id, machineId: project.machine_id, projectName: project.name, machineName: project.machine_name,
      access: on ? "full_access" : "edit_folder",
    });
    // The machine checks it before it answers, so what it lists now is what it did.
    await loadAll();
    const now = state.projects.find((candidate) => candidate.id === project.id);
    if (now && (now.access === "full_access") !== on) toast(`${project.machine_name} did not switch auto-approve for ${project.name}.`);
  } catch (error) {
    button.classList.toggle("on", !on);
    button.setAttribute("aria-pressed", on ? "false" : "true");
    toast(error);
  } finally {
    button.disabled = false;
  }
}

/** Owner changes go to the project's Bridge, including the phone's usual confirmation. */
function projectAccess(project) {
  if (!ownsProject(project.id) || unpaired(project.machine_id)) return null;
  const ask = { machineId: project.machine_id, machineName: project.machine_name };
  return {
    machine: project.machine_name,
    list: () => invoke("people", { ...ask, pairing: false }),
    pairing: () => invoke("people", { ...ask, pairing: true }),
    invite: (invite) => invoke("invite_person", { ...ask, projectName: project.name, ...invite }),
    change: (person, projects) => invoke("set_person", { ...ask, appId: person.app_id, shownAs: personName(person), name: null, projects }),
  };
}

// A chat box sizes itself to its text (`field-sizing: content` in app.css), without the two layouts
// of the whole page that measuring it on every key costs. A browser without it is measured as before.
const SIZES_ITSELF = CSS.supports?.("field-sizing", "content") ?? false;
// The voice is warmed once when the App has loaded, so names can be made ahead of their first line.

function fitBox(box) {
  if (SIZES_ITSELF) return;
  box.style.height = "auto";
  box.style.height = `${box.scrollHeight + 2}px`;
}

// ---- what the agents are doing now -----------------------------------------------
// Each machine tells what its agents are doing, a step at a time ("Running npm test"), when it is
// asked. The App asks every two seconds while it is on screen, and an open conversation whose agent
// is idle every few. Nothing is asked while the App is hidden, and nothing of it is kept. The steps change in place, so a press on a
// tile is never lost to a repaint.

const LIVE_EVERY = 2000;
const IDLE_LIVE_EVERY = 6000;
const live = { asking: false, machines: new Map(), pushing: new Set() };

/** One run or terminal session, the same on every look. */
const liveKey = (item) => item.source === "run" ? `run-${item.card_id}` : `terminal-${item.session_id}`;

/** What a project's agent is doing. A run whose task has already moved on is over. */
function liveFor(project) {
  return state.activity.filter((item) => item.project_id === project.id && item.machine_id === project.machine_id && !(item.source === "run"
    && state.cards.some((card) => card.id === item.card_id && !IN_MOTION.includes(card.stage))));
}

/** Whether a session open in a terminal is a conversation's. */
const holdsSession = (card, item) => item.card_id === card.id || Boolean(card.session_id && item.session_id === card.session_id);

/** What a conversation's agent is doing: its run here, or its session open in a terminal on the machine. */
function liveOf(card) {
  return state.activity.find((item) => (item.source === "run" ? item.card_id === card.id : holdsSession(card, item))) ?? null;
}

/**
 * Whether the conversation's session is open in a terminal on its machine: one the Bridge Service
 * opened, or one written to there in the last two minutes. Two programs must not work in one
 * session, so it is answered there until it closes.
 */
/** Whether the conversation is in use in a terminal: opened there by the App, or its agent at work there. An idle terminal can be talked to. */
const inTerminal = (card) => Boolean(card.terminal) || (liveOf(card)?.source === "terminal" && Boolean(liveOf(card)?.working));

/** Whether the conversation's agent is on its turn, here or in a terminal. */
const agentWorking = (card) => IN_MOTION.includes(card.stage) || Boolean(liveOf(card)?.working);

/**
 * Whatever is on screen, what every agent is doing is followed, as a row of terminals would show it. A
 * minimised desktop App goes on following, so what agents say is still heard; a phone in the background rests.
 */
function watchesLive() {
  return inside() && (document.visibilityState === "visible" || !state.session?.mobile);
}

function watchLive() {
  const on = watchesLive();
  if (on || live.on) invoke("watch_activity", { on }).catch(() => {});
  live.on = on;
  return on;
}

function takeActivity({ machine_id, items }) {
  live.pending?.add(machine_id);
  if (items == null) {
    live.pushing.delete(machine_id);
    live.at = 0;
    if (live.asking) live.again = true;
    loadActivity();
    return;
  }
  const received = Date.now() / 1000;
  live.machines.set(machine_id, items.map(item => ({ ...item, received })));
  live.pushing.add(machine_id);
  showActivity(false);
}

async function loadActivity() {
  if (!watchLive() || live.asking) return;
  // An open conversation whose agent is idle looks every few seconds, in case it starts in a terminal.
  const idle = state.openCard && state.detail && !agentWorking(state.detail.card) && !isFresh(state.openCard);
  if (idle && Date.now() - (live.at ?? 0) < IDLE_LIVE_EVERY) return;
  live.at = Date.now();
  live.asking = true;
  // A push (even one that ends) takes precedence over this poll.
  const pending = live.pending = new Set(live.pushing);
  try {
    const received = Date.now() / 1000;
    const groups = new Map();
    const items = await api("GET", "/v1/activity");
    if (live.pending !== pending) return;
    for (const item of items) {
      const id = item.machine_id;
      if (live.pending.has(id)) continue;
      if (!groups.has(id)) groups.set(id, []);
      groups.get(id).push({ ...item, received });
    }
    for (const id of live.machines.keys()) {
      if (!groups.has(id) && !live.pending.has(id)) live.machines.delete(id);
    }
    for (const [id, items] of groups) live.machines.set(id, items);
  } catch {
    if (live.pending !== pending) return;
    // A machine that does not answer shows nothing live, and the next look tries again.
  } finally {
    if (live.pending === pending) {
      live.asking = false;
      live.pending = null;
    }
  }
  showActivity(true);
  if (live.again) {
    live.again = false;
    loadActivity();
  }
}

function showActivity(polled) {
  state.activity = [...live.machines.values()].flat();
  // The turns under way when the App opens are only remembered.
  const arrivals = observeSteps();
  noteActivity(!live.seeded);
  if (polled) live.seeded = true;
  paint();
  paintLive(arrivals);
  followConversations();
}

// While an agent works, its conversation is read every few seconds, open or not, as a row of
// terminals would show it: the open one's lines arrive as the agent writes them, and what any agent
// says aloud is heard wherever the user is. The machine reads a terminal's session in when asked.
const FOLLOW_EVERY = 3000;
const following = new Map();

/** `now` reads every working conversation at once, such as when a machine says one has changed. */
function followConversations(now = false) {
  if (now) for (const entry of following.values()) if (entry.working) entry.at = 0;
  const cards = state.cards.filter((card) => card.stage !== "history");
  const open = state.detail?.card;
  if (open && !isFresh(open.id) && !cards.some((card) => card.id === open.id)) cards.push(open);
  for (const listed of cards) {
    const card = open?.id === listed.id ? open : listed;
    const entry = following.get(card.id) ?? { at: 0, working: false, asking: false };
    following.set(card.id, entry);
    const working = agentWorking(card);
    // Once more after the turn ends, for its last words.
    const due = working ? Date.now() - entry.at >= FOLLOW_EVERY : entry.working;
    // A read already under way may have missed those, so the turn counts as going on until a call finds no read under
    // way. That call reads once more and ends it here, before its own read sets out, so no other follows.
    entry.working = working || (entry.asking && entry.working);
    if (!due || entry.asking) continue;
    entry.asking = true;
    entry.at = Date.now();
    readCard(card.id).then((detail) => {
      hearSaid(detail);
      noteSaid(detail);
      rememberDetail(detail);
      if (state.openCard === card.id && document.querySelector(".detail") && notOlder(detail.card, state.detail?.card.id === card.id ? state.detail.card : null)) {
        takeDetail(detail);
        paintDetail();
      }
    }).catch(() => {
      // The next look tries again.
    }).finally(() => { entry.asking = false; });
  }
}

/** How long a step has been going, by the machine's clock, which may not agree with this one. */
const elapsed = (item, at) => Math.max(0, Math.round(item.now - at + Date.now() / 1000 - item.received));

function duration(seconds) {
  if (seconds < 60) return `${seconds} s`;
  if (seconds < 3600) return `${Math.floor(seconds / 60)} min`;
  return `${Math.floor(seconds / 3600)} h`;
}

const stepsSignature = (item) => JSON.stringify([item.working, item.steps ?? [], helpersOf(item), item.started_at]);

/** The step under way, and the two before it. Filled in place as the agent works. */
function stepsView(item) {
  return h("div", { class: "agent-steps", "data-live": liveKey(item), "data-signature": stepsSignature(item) }, stepLines(item));
}

/**
 * What it did and is doing, in plain words, the same thing twice in a row once. The exact step is in the tooltip.
 * Under the steps, set in, a line for each helper at work with its task, from when it starts until it finishes.
 */
function stepLines(item) {
  const groups = stepGroups(item).slice(-3);
  const lines = groups.map((group, index) => {
    const current = item.working && index === groups.length - 1;
    const step = group.last;
    return h("div", { class: `step ${current ? "current" : ""}`, "data-tip": groupTip(group), "data-lines": "",
      "data-kind": step.kind ?? "working", "data-count": group.count, "data-seq": step.seq ?? "" },
      h("span", { class: "step-text truncate" }, groupWords(group, current)),
      current && step.at != null ? h("span", { class: "elapsed", "data-at": step.at, "data-key": liveKey(item) }, duration(elapsed(item, step.at))) : null);
  });
  const helpers = helpersOf(item).map((helper) => h("div", { class: "step helper", "data-helper": helper.id, "data-tip": `Helper: ${helperTip(helper)}` },
    h("span", { class: "step-text truncate" }, hasFile(helper.task) ? "Working" : helper.task),
    helper.effort ? h("span", { class: "helper-effort truncate" }, effortLabel(helper.effort)) : null));
  return [...lines, ...helpers];
}

// Observe each poll once, before painting any of the places that show the same agent.
function observeSteps(now = performance.now()) {
  const arrivals = new Map();
  const active = new Set();
  const reduced = orbStill.matches;
  for (const item of state.activity) {
    if (!item.working) continue;
    const key = liveKey(item);
    active.add(key);
    const previous = progressByAgent.get(key);
    const seen = previous && previous.started === item.started_at ? previous : { started: item.started_at };
    const { last, once, count } = currentGroup(item);
    const stamp = JSON.stringify([last.at, last.text]);
    const fresh = last.seq == null ? stamp !== seen.stamp : seen.seq == null || last.seq > seen.seq;
    if (seen.once && fresh && !reduced) {
      const changed = once !== seen.once;
      const again = !changed && now - (seen.fadeAt ?? -Infinity) >= 1500;
      const repeatTag = !changed && now - (seen.tagAt ?? -Infinity) >= 4000;
      if (again) seen.fadeAt = now;
      if (repeatTag) seen.tagAt = now;
      arrivals.set(key, { motion: changed ? "arrived" : again ? "again" : null, repeatTag });
    }
    if (last.seq != null && fresh) seen.seq = last.seq;
    Object.assign(seen, { once, count, stamp });
    progressByAgent.set(key, seen);
  }
  for (const key of progressByAgent.keys()) if (!active.has(key)) progressByAgent.delete(key);
  return arrivals;
}

function paintLive(arrivals = observeSteps()) {
  repaintOrb(arrivals);
  for (const host of document.querySelectorAll(".task-status[data-live]")) {
    const item = state.activity.find((candidate) => liveKey(candidate) === host.dataset.live);
    if (!stepOf(item)) continue;
    const tip = workTip(item, stepOf(item), host.getAttribute("aria-label")) ?? "";
    host.dataset.tip = tip;
    host.setAttribute("aria-description", tip);
  }
  // So does the tooltip of what the side menu lists at work in a room or a terminal.
  for (const entry of document.querySelectorAll(".menu-agent[data-live]")) {
    const item = state.activity.find((candidate) => liveKey(candidate) === entry.dataset.live);
    entry.dataset.tip = workTip(item, stepOf(item), entry.dataset.lead) ?? "";
    entry.setAttribute("aria-description", entry.dataset.tip);
  }
  // What each card's agent is doing changes in place, sliding in.
  for (const host of document.querySelectorAll(".card-status[data-live]")) {
    const item = state.activity.find((candidate) => liveKey(candidate) === host.dataset.live);
    const step = stepOf(item);
    if (!step) continue;
    const text = workWords(item, step, host.dataset.more ?? "");
    const words = host.querySelector(".status-text");
    host.dataset.tip = workTip(item, step, host.dataset.lead) ?? "";
    // How many helpers it has at work is on its card or row, for tests and agents to read. A row in its parent's card keeps its own.
    const tile = host.closest(".child-row, .project-card");
    const helpers = helpersOf(item).length;
    if (tile && helpers) tile.dataset.helpers = helpers;
    else if (tile) delete tile.dataset.helpers;
    host.setAttribute("aria-description", host.dataset.tip);
    if (words.textContent !== text) words.textContent = text;
    const motion = arrivals.get(host.dataset.live)?.motion;
    if (!motion) continue;
    words.classList.remove("slid", "again");
    void words.offsetWidth;
    words.classList.add(motion === "again" ? "again" : "slid");
  }
  for (const host of document.querySelectorAll(".agent-steps[data-live]")) {
    const item = state.activity.find((candidate) => liveKey(candidate) === host.dataset.live);
    if (!item || host.dataset.signature === stepsSignature(item)) continue;
    const [, , helpersBefore = []] = JSON.parse(host.dataset.signature || "[false, []]");
    host.dataset.signature = stepsSignature(item);
    // At the end of an open task's conversation, a reader at the bottom stays there.
    const list = host.closest(".messages");
    const stick = list && list.scrollTop + list.clientHeight >= list.scrollHeight - 60;
    replace(host, stepLines(item));
    if (stick) list.scrollTop = list.scrollHeight;
    // A new step slides in, so the work can be seen moving, and so does a helper that starts.
    const motion = arrivals.get(host.dataset.live)?.motion;
    if (motion) host.querySelector(".step.current")?.classList.add(motion);
    for (const line of host.querySelectorAll(".step.helper")) if (!helpersBefore.some((helper) => helper.id === line.dataset.helper)) line.classList.add("arrived");
  }
  tickLive();
}

function tickLive() {
  for (const span of document.querySelectorAll(".elapsed[data-at]")) {
    const item = state.activity.find((candidate) => liveKey(candidate) === span.dataset.key);
    if (item) span.textContent = duration(elapsed(item, Number(span.dataset.at)));
  }
}

// ---- a phone's Home: what needs you first ----------------------------------------------
// On a phone Home is one list, in the order of what needs the user: what waits for a decision, with the decision
// on its row, then the agents at work, the ready ones, and last each machine that is offline or not paired. The orb
// is in the tab bar under it. A tap opens a row's conversation and makes its agent the one the orb talks to; a long
// press adds or drops it without opening, as Ctrl does with a mouse. A row keeps a card's classes and data, so
// the light, the picking and the tests find it as they find a card. What a project has at work in a room or a terminal
// is a row of its own, which a tap opens and nobody can pick.

/** A question answered right on Home: one question, with up to three short options. */
function quickQuestion(card) {
  const questions = card.ask?.kind === "question" ? card.ask.questions : [];
  const [question] = questions;
  if (questions.length !== 1 || question.multiple || !question.options.length || question.options.length > 3) return null;
  return question.options.every((option) => option.label.length <= 24) ? question : null;
}

// A step of more characters than this, or of more than one line, is allowed only where all of it is on screen.
const LONG_ACTION = 120;
const isLongAction = (ask) => ask.action.length > LONG_ACTION || /[\n\r\u2028\u2029]/.test(ask.action);

/**
 * What a waiting row lets the user decide there: Proceed on a plan, Allow on a step the row shows whole, an answer's
 * options, or Answer, which opens the question or the longer step. Start-up commands are never trusted from a row.
 */
function rowDecision(card, project) {
  const tags = { "data-project": project.name, "data-card": card.id, ...decidingLook(card) };
  const press = (run) => (event) => { event.stopPropagation(); run(); };
  const kind = askKind(card);
  if (!mayDecide(card)) return waitsFor(card.project_id, true, onlyOwnerWrites(card));
  if (kind === "plan" && card.plan_schedule && ownsProject(card.project_id)) {
    return h("button", { class: "row-act primary", "data-action": "schedule", ...tags, "data-tip": scheduleWords(card.plan_schedule), onClick: press(() => schedulePlan(card, card.ask.plan)) }, "Schedule");
  }
  if (kind === "plan") {
    return h("button", { class: "row-act primary", "data-action": "proceed", ...tags, "data-tip": "Lets it carry out this plan now", onClick: press(() => proceedPlan(card, card.ask.plan)) }, "Proceed");
  }
  if (kind === "permission" && !isLongAction(card.ask) && !asksTrust(card.ask)) {
    return h("button", { class: "row-act primary", "data-action": "allow", ...tags, onClick: press(() => act("permit", JSON.stringify({ ask: card.ask.id, allow: true }), card)) }, "Allow");
  }
  const question = quickQuestion(card);
  if (!question) return h("button", { class: "row-act primary", "data-action": "answer", ...tags, onClick: press(() => openAsk(card)) }, "Answer");
  // The first of a Director's options is the one it recommends.
  return question.options.map((option, number) => h("button", {
    class: `row-act ${card.ask.decision && !number ? "primary" : ""}`, "data-action": "option", ...tags, "data-tip": option.description || null,
    onClick: press(() => act("answer", JSON.stringify({ ask: card.ask.id, answers: [{ question: question.id, answer: option.label }] }), card)),
  }, option.label));
}

/**
 * What a project's row on a phone's Home says: its group, its state in a word, its line, and whether its agent is
 * at work, which a waiting agent can be too, on another conversation. The orb's dial counts the agents at work.
 */
function rowFacts(tile, tiles = [tile]) {
  const { project, card, work } = tile;
  const scope = tileScope(tile, tiles);
  const paired = !unpaired(project.machine_id);
  const offline = !projectOnline(project);
  const reachable = paired && !offline;
  const open = reachable ? scope.cards : [];
  // The decision it waits on, as its card on a desktop shows it. A secret is answered under Decisions.
  const asked = latestAsk(open);
  const secret = open.flatMap(waitingOn).find(isSecretAsk) ?? null;
  const items = reachable ? scope.items : [];
  const live = (card && liveOf(card)) ?? items.find((item) => item.working) ?? null;
  const queued = card?.stage === "queued" && !liveOf(card);
  // A busy project with no conversation is at work itself, unless what it is busy with has a row of its own.
  const working = reachable && (Boolean(live?.working) || scope.cards.some((candidate) => IN_MOTION.includes(candidate.stage))
    || (!card && Boolean(project.busy) && !tiles.some((other) => other.work)));
  // A decision on a project shared with this App that only its owner can make shows on its row, but doesn't wait for this App.
  const theirs = reachable && Boolean(asked) && !mayDecide(asked);
  // A plan its Director answers in the user's place, who may still proceed it themselves.
  const held = reachable && heldBy(asked) ? asked : null;
  const waits = reachable && !theirs && ((Boolean(asked) && !held) || (!secret && scope.waits));
  const group = !reachable ? "machine" : waits ? "waiting" : working || secret || held ? "working" : "ready";
  const busy = items.some((item) => item.working && !decisionHolds(item.card_id));
  const atWork = !secret && (group === "waiting" || held ? busy : group === "working");
  const step = stepOf(live);
  // It is at rest, and waits for something other than the user: its line says so, in place of the board card it still has.
  const waitsFor = group === "ready" && !theirs ? waitWords(project, card, scope.first) : null;
  // The board card it works on, in place of its last words and of its step, which a phone shows in the conversation.
  const task = group === "waiting" || theirs || held || secret || waitsFor ? null : boardCardOf(card);
  const followsSteps = !task && group === "working" && !secret && !queued && !held && Boolean(live?.working);
  const word = !paired ? "Not paired" : offline ? "Offline"
    : group === "waiting" || theirs ? (asked ? BADGE[askKind(asked)] : "Waiting")
    : held ? WITH_DIRECTOR
    : secret ? BADGE.secret : queued ? "Queued"
    : group === "working" ? (!work ? "Working" : card ? IN_A_ROOM : "In a terminal")
    : waitsFor ? "Waiting" : "Ready";
  // The row's label and the word's tooltip say whose Director, and which room.
  const whose = word === WITH_DIRECTOR ? `With ${heldBy(held)}` : word;
  const wholeWord = !work || !card ? whose : word === IN_A_ROOM ? `In the room ${work.name}` : `${whose}, in the room ${work.name}`;
  const line = group === "waiting" || theirs || held ? (asked ? lastWords(asked) : "Waiting for you")
    : secret ? `Waiting for ${secret.ask.secret}`
    : task ? endedWork(task)
    : followsSteps ? workWords(live, step)
    : group === "working" ? card?.title ?? ""
    : waitsFor ? waitsFor
    // A conversation nothing has been said in yet has nothing to show.
    : card && card.stage !== "drafting" ? lastWords({ ...card, ask: null }) || card.title : live?.title ?? "";
  return { paired, offline, reachable, asked, held, waits, working, waitsFor, group, atWork, step, live, followsSteps, word, wholeWord, task, line };
}

// A long press may end in a click on some phones. A click in the same press as a long press is not a tap.
let heldRow = null;

/**
 * One agent as a row of a phone's Home, and the group it belongs in. A project without one has a row of its own, and so
 * has what is at work in a room or a terminal, by its project's name.
 */
function homeRow(tile, tiles = [tile]) {
  const { project, card, key, work } = tile;
  const facts = rowFacts(tile, tiles);
  const { asked, group, word, wholeWord, task, line, step, live, followsSteps, reachable } = facts;
  const decision = asked && !(isDirector(card) && asked.id !== card.id) ? rowDecision(asked, project) : null;
  const label = card && !work ? agentLabel(card) : project.name;
  // A session in a terminal may run another agent program than its project's.
  const harness = work?.live?.harness ?? cardHarness(card, project);
  // What a tap opens: the conversation that asks, else the agent's own, the room or the terminal's session.
  const open = () => {
    if (asked) openCard(asked.id);
    else if (work && card) openRoomPage(card.room_id);
    else if (work) continueSession({ id: work.live.session_id, project_id: work.live.project_id, card_id: work.live.card_id });
    else if (card) openCard(card.id);
    else openProject(project.id);
  };
  const spawner = !tile.depth ? spawnerLabel(card) : null;
  const node = h("div", {
    class: `agent project-card home-row ${reachable ? "" : "offline"} ${selectedIds().includes(key) ? "picked" : ""}`,
    role: "button", tabindex: "0", "aria-label": `${label}, ${wholeWord}`,
    "data-project": project.name, "data-project-id": project.id, "data-agent": key, "data-card": card?.id ?? null, "data-number": card?.number ?? null,
    "data-spawned-by": card?.spawned_by ?? null, "data-depth": tile.depth || null,
    "data-room": work && card ? work.name : null, "data-session": work && !card ? work.live.session_id : null,
    style: tile.depth ? `--depth: ${Math.min(tile.depth, 3)}` : null,
    "data-name": label, "data-whole": label, "data-harness": harness, "data-machine": project.machine_name,
    "data-helpers": (reachable && helpersOf(live).length) || null,
    "data-state": !reachable ? "offline" : facts.waits ? "asking" : facts.held ? "waiting-on" : facts.working ? "working" : facts.waitsFor ? "waiting-on" : "ready",
    "data-held-by": facts.held ? heldBy(facts.held) : null,
    "data-tip": !facts.paired ? PAIR_TIP : spawner ? `Spawned by ${spawner}` : null,
    onPointerdown: () => { heldRow = null; },
    onClick: (event) => {
      if (heldRow === key) { heldRow = null; return; }
      if (event.target.closest("button")) return;
      if (!work) selectProject(key);
      turnTo(asked);
      open();
    },
    onKeydown: (event) => { if ((event.key === "Enter" || event.key === " ") && event.target === event.currentTarget) { event.preventDefault(); heldRow = null; event.currentTarget.click(); } },
    // A long press adds it to whom the orb talks to, or drops it, without opening it. A room or a terminal is nobody the
    // orb can talk to, so there it does nothing.
    onContextmenu: (event) => { event.preventDefault(); heldRow = key; if (!work) selectProject(key, true); },
  },
    h("div", { class: "row-name" },
      facts.atWork ? h("span", { class: "dot blue pulse" }) : !reachable ? h("span", { class: "dot offline" })
        : facts.waitsFor ? miniOrb("waiting-on", { projectId: project.id, cardId: card?.id }) : null,
      // Which agent its project's conversations talk to is picked on their own rows.
      work ? harnessMark(harness, 16) : agentMark(project, 16, null, card),
      h("span", { class: "agent-name truncate" }, label)),
    h("span", { class: `row-state ${group === "waiting" ? "asks" : ""}`, "data-tip": wholeWord === word ? null : wholeWord }, word),
    line ? h("div", { class: `row-line ${followsSteps ? "card-status" : ""}`, "data-task": task?.id ?? null, "data-live": followsSteps ? liveKey(live) : null,
      "data-lines": "", "data-tip": task ? lastWords({ ...card, ask: null }) || null : workTip(followsSteps ? live : null, step) },
      h("span", { class: "status-text" }, line)) : null,
    decision ? h("div", { class: `row-acts ${Array.isArray(decision) ? "options" : ""}` }, decision) : null);
  return { group, node };
}

/** A machine without a project, or one whose projects can't be reached, as the row its group starts with. */
function machineHomeRow(machine) {
  const status = machineState(machine);
  const offline = !status.waiting && !machine.online;
  return h("div", {
    class: "home-row machine-row", "data-machine": machine.name, "data-machine-id": machine.id,
    "data-state": status.waiting ? "unpaired" : offline ? "offline" : "empty",
    "data-tip": (machine.version ? `Bridge Service ${machine.version}. ` : "") + (status.waiting ? PAIR_TIP : "Add a project in its Bridge Service"),
  },
    h("div", { class: "row-name" }, h("span", { class: "agent-name truncate" }, "No projects")),
    h("span", { class: "row-state" }, status.waiting ? "Not paired" : offline ? "Offline" : "Online"));
}

/**
 * A phone's Home: what waits for the user, what is at work, what is ready, then each machine out of reach. A project
 * hidden on this device is there only while it waits or works; the row at the end lists those hidden.
 */
function homeList() {
  const groups = { waiting: [], working: [], ready: [] };
  const away = [];
  const hidden = hiddenProjects();
  for (const { machine, projects } of machineGroups()) {
    const rows = [];
    for (const project of projects) {
      const tiles = phoneTiles(project);
      for (const tile of tiles) {
        const { group, node } = homeRow(tile, tiles);
        if (hidden.has(project.id) && (group === "ready" || group === "machine")) continue;
        (group === "machine" ? rows : groups[group]).push(node);
      }
    }
    if (!projects.length) rows.push(machineHomeRow(machine));
    if (rows.length) away.push([machine, rows]);
  }
  const section = (key, title, rows) => rows.length
    ? h("section", { class: "home-group", "data-group": key, "aria-label": title }, h("h2", { class: "section-head" }, title), h("div", { class: "home-rows" }, rows))
    : null;
  return h("div", { class: "home-list", id: "projects", "aria-label": "Projects" },
    section("waiting", "Waiting for you", groups.waiting),
    section("working", "Working", groups.working),
    section("ready", "Ready", groups.ready),
    away.map(([machine, rows]) => section(`machine:${machine.id}`, machine.name, rows)),
    hiddenRow(state.projects.filter((project) => hidden.has(project.id)).length));
}

/** The way to the projects hidden on this device, on a phone: one row on its own, with how many they are. */
function hiddenRow(count) {
  if (!count) return null;
  return h("section", { class: "home-group", "data-group": "hidden" }, h("div", { class: "home-rows" },
    h("button", { class: "home-row machine-row", id: "hidden-projects", "aria-label": `Hidden, ${count}`, onClick: openHidden },
      h("div", { class: "row-name" }, h("span", { class: "agent-name truncate" }, "Hidden")),
      h("span", { class: "row-state" }, String(count)))));
}

/** How many agents are at work, as the rows show them, for the orb's dial. */
function workingCount() {
  return state.projects.flatMap((project) => {
    const tiles = phoneTiles(project);
    return tiles.filter((tile) => rowFacts(tile, tiles).atWork);
  }).length;
}

/** The machines' cards, without headings: a project's card names its machine in its facts. Cards moved freely are left out. */
function homeCards(groups, places = {}) {
  return groups.flatMap(({ machine, tiles }) => tiles.length
    ? tiles.filter((tile) => !places[tile.key]).map((tile) => homeCard(tile))
    : [machineCard(machine)]);
}

const OS_WORDS = { windows: "Windows", macos: "macOS", linux: "Linux" };

/** A machine without a project yet: a slim tile on one line, with its name, its system and its state. */
function machineCard(machine) {
  const status = machineState(machine);
  const offline = !status.waiting && !machine.online;
  const tip = (machine.version ? `Bridge Service ${machine.version}. ` : "") + (status.waiting ? PAIR_TIP : "Add a project in its Bridge Service");
  return h("section", {
    class: "agent machine-card", "data-machine": machine.name, "data-machine-id": machine.id,
    "data-state": status.waiting ? "unpaired" : offline ? "offline" : "empty", "data-tip": tip,
  },
    icon("monitor", 18),
    h("span", { class: "machine-name truncate" }, machine.name),
    OS_WORDS[machine.os] ? h("span", { class: "machine-os" }, OS_WORDS[machine.os]) : null,
    h("span", { class: "machine-state" }, offline ? h("span", { class: "dot offline" }) : null, status.waiting ? "Not paired" : offline ? "Offline" : "No projects"),
    // Put away into the sidebar as a project's card is. A phone keeps its row of cards.
    state.phone ? null : h("button", {
      class: "card-minimise", "aria-label": "Minimise", "data-tip": "Minimise", "data-action": "minimise", "data-machine": machine.name,
      onClick: (event) => putAway(machineKey(machine.id), event.currentTarget.closest(".machine-card")),
    }, icon("minimize", 17)));
}

// ---- moving the cards ------------------------------------------------------------
// On a window wide enough for the three columns, a card can be moved anywhere around the orb. Its place
// is kept on this device as a share of Home's area, so it holds when the window changes size, and a card
// not moved keeps its place in its machine's column. While a card moves, a faint grid shows and the card
// snaps to it. It cannot be dropped on the orb, and the box at the foot of Home is outside the area.
// Cards make room for each other (spread.js): those nobody placed give way first, and of the placed ones, kept
// in the order they were dropped, the newest holds longest. One with no room shows in its machine's column until
// there is. Only a drop writes a place.

const CARD_PLACES = "unimatrix.card-places";
const GRID = 24;
const drag = { card: null, endedAt: 0 };

function cardPlaces() {
  try { return JSON.parse(localStorage.getItem(CARD_PLACES) || "{}") ?? {}; } catch { return {}; }
}

function saveCardPlaces(places) {
  try {
    if (Object.keys(places).length) localStorage.setItem(CARD_PLACES, JSON.stringify(places));
    else localStorage.removeItem(CARD_PLACES);
  } catch { /* kept until the App closes */ }
}

/** Whether Home has its three columns, around which cards can be placed freely. */
function homeWide() {
  return !state.phone && (shell.main?.clientWidth ?? 0) > 1056;
}

/**
 * A moved card, where it was put: `x` and `y` are shares of the room the area leaves around it. `side` is its
 * machine's column, where it shows while there is no room for it.
 */
function placedCard(card, place, side = card.dataset.side) {
  card.style.setProperty("--x", place.x);
  card.style.setProperty("--y", place.y);
  card.style.setProperty("--h", `${place.h ?? 160}px`);
  card.dataset.side = side ?? "left";
  return card;
}

/** Where a tile was moved to, if it was: by its key, or a project's first tile where its project's card was before it had more. */
const placeOf = (places, tile) => places[tile.key] ?? (tile.siblings?.[0] === tile ? places[tile.project.id] : undefined);

/**
 * A press on a card picks it, unless it moves: then the card follows the pointer. It lifts only after a clear pull, as
 * a hand is rarely still while it clicks. `key` is whose place it keeps.
 */
function holdCard(event, key) {
  if (event.button !== 0 || !homeWide() || event.target.closest("button, input, label, a, textarea")) return;
  const card = event.currentTarget;
  const start = { x: event.clientX, y: event.clientY };
  let moving = null;
  const move = (next) => {
    if (!moving) {
      if (Math.hypot(next.clientX - start.x, next.clientY - start.y) < 10) return;
      moving = liftCard(card, start);
      if (!moving) return letGo();
    }
    next.preventDefault();
    moveCard(moving, next.clientX, next.clientY);
  };
  const letGo = (up) => {
    removeEventListener("pointermove", move);
    removeEventListener("pointerup", letGo);
    removeEventListener("pointercancel", letGo);
    if (moving) dropCard(moving, key, up?.type === "pointerup");
  };
  addEventListener("pointermove", move);
  addEventListener("pointerup", letGo);
  addEventListener("pointercancel", letGo);
}

function liftCard(card, start) {
  const layer = document.getElementById("free-cards");
  if (!layer) return null;
  const box = card.getBoundingClientRect();
  // In the user's hand it is where the pointer is, not nudged. It keeps its machine's column for when it is dropped.
  card.dataset.side ??= card.closest("[data-column]")?.dataset.column ?? "left";
  card.style.translate = "";
  delete card.dataset.guest;
  card.classList.add("lifted");
  layer.append(card);
  layer.classList.add("dragging");
  drag.card = card;
  const width = card.offsetWidth;
  return { card, layer, grab: { x: (start.x - box.left) * (width / box.width), y: start.y - box.top } };
}

function moveCard(moving, x, y) {
  const { card, layer, grab } = moving;
  const area = layer.getBoundingClientRect();
  const [width, height] = [card.offsetWidth, card.offsetHeight];
  const snap = (value) => Math.round(value / GRID) * GRID;
  const left = Math.max(0, Math.min(area.width - width, snap(x - grab.x - area.left)));
  const top = Math.max(0, Math.min(area.height - height, snap(y - grab.y - area.top)));
  card.style.left = `${left}px`;
  card.style.top = `${top}px`;
  moving.place = { left, top, width, height, area };
  card.classList.toggle("refused", onOrb(card));
  drawLights();
}

/** Whether a card would cover the orb, large in Home's middle, or the line under it. */
function onOrb(card) {
  const layer = document.getElementById("free-cards");
  if (!layer || !orbs.dock?.root.classList.contains("large")) return false;
  return overlapping(layerBox(layer, card), orbZone(layer));
}

function dropCard(moving, key, dropped) {
  const { card, layer, place } = moving;
  const hub = layer.closest(".hub");
  layer.classList.remove("dragging");
  card.classList.remove("lifted");
  drag.card = null;
  drag.endedAt = Date.now();
  const refused = onOrb(card);
  card.classList.remove("refused");
  if (dropped && place && !refused) {
    const share = (offset, room) => (room > 0 ? Math.round((offset / room) * 10000) / 10000 : 0);
    const kept = { x: share(place.left, place.area.width - place.width), y: share(place.top, place.area.height - place.height), h: Math.round(place.height) };
    // Last in what is kept, as the newest placed.
    const { [key]: _before, ...others } = cardPlaces();
    // It is where it belongs now, so Home stays as it is, unless something else in its layout changed meanwhile.
    const settled = hub.dataset.frame === homeNow()?.frame;
    saveCardPlaces({ ...others, [key]: kept });
    if (settled) hub.dataset.frame = homeNow()?.frame ?? "";
    card.style.left = card.style.top = "";
    placedCard(card, kept);
    drawLights();
    return;
  }
  // Dropped on the orb, or let go of: the card goes back where it was, from where it was let go. It was taken out of
  // its column, so Home is made again whole.
  delete hub.dataset.frame;
  paintMain(false);
}

/** Settings: the cards moved on Home go back to their columns. */
function homeGroup() {
  if (state.phone) return null;
  const moved = Object.keys(cardPlaces()).length > 0 || storedAway().size > 0;
  return h("div", { class: "group", id: "home-settings" },
    settingRow("Card positions", h("button", {
      class: "btn", id: "reset-card-places", disabled: !moved, "data-tip": "Puts every card you moved back in its column beside the orb, and every machine you minimised back on Home",
      onClick: () => { saveCardPlaces({}); saveAway(new Set()); paintSidebar(); paintMain(false); },
    }, "Reset")));
}

// ---- what is on Home ---------------------------------------------------------------
// On a desktop an agent's card is on Home while its agent has a conversation, or is anything but Ready:
// at work, waiting for the user, queued, asking or asked by another agent, or open in a terminal. It is
// there too while an agent it started is. Every other agent is listed in the sidebar, where a press picks
// it to talk to, and its card comes out once something is said to it. Clear, on the card of an agent that
// is done, moves its conversation to History and the card goes back to the list. A machine's tile, for a
// machine without projects, is put away with its Minimise, into a row of its own in the sidebar; which
// are is kept on this device, each by `machine:` and its id.

const HOME_AWAY = "unimatrix.home-away";

/** The machines' tiles put away on this device. Projects an App from before kept here are left out: Home follows the work. */
function storedAway() {
  try { return new Set(JSON.parse(localStorage.getItem(HOME_AWAY) || "[]").filter((key) => String(key).startsWith("machine:"))); } catch { return new Set(); }
}

function saveAway(ids) {
  const machines = [...ids].filter((key) => machineOf(key));
  try {
    if (machines.length) localStorage.setItem(HOME_AWAY, JSON.stringify(machines));
    else localStorage.removeItem(HOME_AWAY);
  } catch { /* kept until the App closes */ }
}

// ---- agents ----------------------------------------------------------------------
// Each open conversation of a project is an agent, as a terminal open in its folder would be, and has a tile of its own.
// Its machine numbers it among its project's agents, so a project with more than one shows "#1", "#2", unless the user
// named it. A conversation left idle before this App knew of agents waits in the conversations' list until something
// happens in it; the tile a project had before stays.

/** Whether a card only asks about its project's own start-up commands: no agent works in it, and nothing is written to it. */
const isStartup = (card) => card?.role === "startup";

/** A project's open conversations, a room's left out. */
const openOf = (projectId) => state.cards.filter((card) => card.project_id === projectId && card.stage !== "history" && !card.room_id && !isStartup(card));

/** A project's Director: its one agent that leads it, keeps its notes, answers for it and hands its work to agents of its own. */
const isDirector = (card) => card?.role === "director";

/** Agents by their number, a Director first. A Bridge from before numbers none, so its agents keep one order, by id, whatever happens in them. */
const byNumber = (a, b) => (isDirector(a) !== isDirector(b) ? (isDirector(a) ? -1 : 1) : a.number != null && b.number != null ? a.number - b.number
  : a.number != null ? -1 : b.number != null ? 1 : a.id < b.id ? -1 : a.id > b.id ? 1 : 0);

// Conversations off Home, each until it changes, by id: when it last changed then. The demo's are kept only while it runs.
const HOME_RESTING = "unimatrix.home-resting";
let resting = null;

function restingAgents() {
  if (!resting) try { resting = state.session?.demo ? {} : JSON.parse(localStorage.getItem(HOME_RESTING) || "{}") ?? {}; } catch { resting = {}; }
  return resting;
}

function keepResting(all) {
  resting = all;
  if (state.session?.demo) return;
  try { localStorage.setItem(HOME_RESTING, JSON.stringify(all)); } catch { /* for this run of the App */ }
}

/** Leaves these conversations off Home until something happens in them. Those gone to History are let go. */
function rest(cards) {
  const all = { ...restingAgents() };
  for (const card of cards) all[card.id] = card.updated_at;
  for (const card of state.cards) if (card.stage === "history") delete all[card.id];
  keepResting(all);
}

/** A conversation resting off Home is back on it. */
function wake(card) {
  if (!(card.id in restingAgents())) return;
  const { [card.id]: _woken, ...all } = restingAgents();
  keepResting(all);
}

// Conversations whose Clear is on its way to their machine: their tiles leave at once, and come back if it is refused.
const clearing = new Set();

/** Whether a conversation's session is open in a terminal on its machine, at work there or not. */
const openInTerminal = (card) => Boolean(card.terminal) || liveOf(card)?.source === "terminal";

/**
 * A project's agents on Home, by number: its open conversations, but those being cleared and those resting, unless
 * their session is open in a terminal, as one beside the project's others is.
 */
function agentsOf(project) {
  const off = restingAgents();
  // A Director never rests: a phone has no side menu to find it in.
  const rests = (card) => !isDirector(card) && card.id in off && card.updated_at <= off[card.id] && !openInTerminal(card);
  return openOf(project.id).filter((card) => !clearing.has(card.id) && !rests(card)).sort(byNumber);
}

/**
 * The name an agent goes by: the one the user gave it, else its project's ("Storefront Agent" for one a Director
 * started), with its number while the project has more than one agent. `spoken` says the number without "#", as the
 * announcer says it.
 */
function agentLabel(card, spoken = false) {
  // A Director goes by its project's name, and is never one of its numbered agents.
  if (isDirector(card)) return `${targetOf(card).projectName} Director`;
  if (card.name) return card.name;
  const { projectName } = targetOf(card);
  if (isStartup(card)) return projectName;
  // Its machine says which agents a Director started: someone a project is shared with never sees the Director.
  const base = card.director_agent && !/(^|\s)agent$/i.test(projectName.trim()) ? `${projectName} Agent` : projectName;
  if (card.room_id || isFresh(card.id)) return base;
  const project = state.projects.find((candidate) => candidate.id === card.project_id);
  // Among all its open conversations, resting ones too, so an agent has the same name on a phone as on a desktop.
  const agents = (project ? menuAgentsOf(project) : []).filter((other) => !isDirector(other));
  // A machine on a Bridge from before numbers no agents, so they go by their place among the project's.
  const number = card.number ?? agents.findIndex((other) => other.id === card.id) + 1;
  return number && agents.some((other) => other.id !== card.id) ? `${base}${spoken ? " " : " #"}${number}` : base;
}

/** How a conversation is picked to talk to: by its own id, a new one's included, or a room's by its project's. */
const keyOf = (card) => (card.room_id ? card.project_id : card.id);

/** Tiles for agents, each knowing its project's others, ordered parent-before-children via `spawned_by`. None makes one for the project itself, which starts a conversation. */
function tilesOf(project, cards) {
  const tiles = cards.length
    ? treeAgents(cards).map(({ card, depth }) => ({ project, card, key: card.id, depth }))
    : [{ project, card: null, key: `${FRESH}${project.id}`, depth: 0 }];
  for (const tile of tiles) tile.siblings = tiles;
  return tiles;
}

/**
 * A phone lists every project: a row for each of its agents, or one for the project, then one for each thing it has at
 * work in a room or a terminal (`work`, see menuWorkOf).
 */
const phoneTiles = (project) => [...tilesOf(project, agentsOf(project)),
  ...menuWorkOf(project).map((work) => ({ project, card: work.card, key: work.key, depth: 0, work }))];

/** A project's agents on a desktop's Home: those there for themselves, and the one that started each of them, at rest or not. */
function homeAgents(project) {
  const agents = menuAgentsOf(project);
  const byId = new Map(agents.map((card) => [card.id, card]));
  const shown = new Set(agents.filter(onHomeNow).map((card) => card.id));
  // The set grows as it is read, so a parent brings its own parent too, and a cycle ends.
  for (const id of shown) {
    const parent = byId.get(id).spawned_by;
    if (parent && byId.has(parent)) shown.add(parent);
  }
  return agents.filter((card) => shown.has(card.id));
}

/**
 * A desktop's Home shows the agents at work or waiting for the user, those with a reply not read yet, and whichever
 * started one of them; every agent is in the side menu. With none of those, the project itself while something is said
 * to it or it is anything but Ready, such as at work in a terminal or in a room.
 */
function homeTiles(project) {
  const agents = homeAgents(project);
  if (agents.length) return nestedTiles(project, agents);
  // Something said to it a moment ago brings it out before its machine has made the conversation.
  const shows = outbox.has(`${FRESH}${project.id}`)
    || (projectOnline(project) && !clearingIn(project) && (projectState(project).label !== "Ready" || liveFor(project).length > 0));
  return shows ? tilesOf(project, []).map((tile) => Object.assign(tile, { children: [] })) : [];
}

/**
 * A desktop Home's agents as cards, each with the agents it started as rows at its foot (`children`), in tree order. An
 * agent started by one with a card here is a row in that card, and so is one started by a row, flat in the same card.
 * One that waits for the user's own decision keeps a card of its own, and so does one whose parent is not among them,
 * such as in another project.
 */
function nestedTiles(project, agents) {
  const byId = new Map(agents.map((card) => [card.id, card]));
  // Whose card each agent is drawn in, by id: its own, or its host's. Set in tree order, so a parent is settled first.
  const host = new Map();
  const rows = new Map();
  const cards = [];
  for (const { card } of treeAgents(agents)) {
    const parent = card.spawned_by && card.spawned_by !== card.id && byId.has(card.spawned_by) ? host.get(card.spawned_by) : undefined;
    // A parent not settled yet is one of a cycle, whose first agent is a card.
    if (parent && !waitsForUser(card.id)) {
      host.set(card.id, parent);
      rows.get(parent).push(card);
    } else {
      host.set(card.id, card.id);
      rows.set(card.id, []);
      cards.push(card);
    }
  }
  return tilesOf(project, cards).map((tile) => Object.assign(tile, { children: rows.get(tile.card.id) ?? [] }));
}

/** Whether an agent is on a desktop's Home for itself. One that is brings the agent that started it too, see homeAgents. */
function onHomeNow(card) {
  // Waiting on a decision, the user's or its Director's, which the user may still make.
  if (IN_MOTION.includes(card.stage) || liveOf(card)?.working || decisionHolds(card.id) || waitsForUser(card.id) || openInTerminal(card) || outbox.has(card.id)) return true;
  if (openAgentAsks().some((ask) => ask.asker_card === card.id || ask.asked_card === card.id)) return true;
  // A Director is there for itself only while it is at work or waits for the user. It is always in the side menu.
  if (isDirector(card)) return false;
  // Spawned children rest off Home once idle after answering their parent; they stay nested in the sidebar tree.
  if (card.spawned_by && state.openCard !== card.id) return false;
  // Done, with what it said not read yet: until its conversation is left, or cleared.
  return card.stage === "your_turn" && (state.openCard === card.id || !seenOnHome(card));
}

// Conversations read on this device, by id: a fingerprint of their agent's last words then. The demo's are kept only
// while it runs.
const HOME_SEEN = "unimatrix.home-seen";
let homeSeen = null;

function seenConversations() {
  if (!homeSeen) try { homeSeen = state.session?.demo ? {} : JSON.parse(localStorage.getItem(HOME_SEEN) || "{}") ?? {}; } catch { homeSeen = {}; }
  return homeSeen;
}

/** Its agent's last words, as they are kept once read. A rename changes when a conversation changed, not these. */
const lastSaid = (card) => fingerprint(card.last_agent_message ?? "");

/** Whether what a conversation's agent said last was read, here or as it rested off Home before. */
const seenOnHome = (card) => seenConversations()[card.id] === lastSaid(card) || (restingAgents()[card.id] ?? -1) >= card.updated_at;

/**
 * What the conversation open says is read: as listed, or as it shows, which can be a reply ahead. Called as it is
 * shown and as it is left. Those gone to History are let go.
 */
function markSeen() {
  const listed = state.openCard && state.cards.find((candidate) => candidate.id === state.openCard);
  const shown = state.detail?.card?.id === state.openCard && state.detail.card.last_agent_message !== undefined ? state.detail.card : null;
  const card = shown && notOlder(shown, listed) ? shown : listed;
  if (!card || seenConversations()[card.id] === lastSaid(card)) return;
  const open = new Set(state.cards.filter((candidate) => candidate.stage !== "history").map((candidate) => candidate.id));
  homeSeen = Object.fromEntries(Object.entries(seenConversations()).filter(([id]) => open.has(id)));
  homeSeen[card.id] = lastSaid(card);
  if (state.session?.demo) return;
  try { localStorage.setItem(HOME_SEEN, JSON.stringify(homeSeen)); } catch { /* for this run of the App */ }
}

/** Whether one of a project's conversations is being cleared: its project's tile does not stand in for it meanwhile. */
const clearingIn = (project) => state.cards.some((card) => card.project_id === project.id && clearing.has(card.id));

/** Whether a project has a tile on Home. Those that do not are listed in the sidebar. */
const onHome = (project) => homeTiles(project).length > 0;

// The projects already seen since Home began to follow the work, on this device.
const HOME_FOLLOWS = "unimatrix.home-follows";
// The projects already seen since each conversation has a tile of its own, on this device, or in the demo while it runs.
const AGENTS_FOLLOW = "unimatrix.agents-follow";
let agentsSeen = null;

/**
 * The first time a project is seen since Home follows the work: an agent idle on an older conversation starts in
 * the sidebar's list, as after Clear, though nothing moves to History. One at work or asking stays on Home. A
 * project on a machine that is off waits until the machine answers, so its conversations are known.
 */
function startClean() {
  agentsClean();
  if (state.session?.demo || state.phone) return;
  let seen;
  try { seen = new Set(JSON.parse(localStorage.getItem(HOME_FOLLOWS) || "[]")); } catch { return; }
  const before = seen.size;
  for (const project of state.projects) {
    if (seen.has(project.id) || !projectOnline(project)) continue;
    seen.add(project.id);
    const open = openOf(project.id);
    if (!open.length || open.some((card) => waitingOn(card).length || IN_MOTION.includes(card.stage)) || project.busy) continue;
    rememberFresh(project.id, Math.max(...open.map((card) => card.updated_at)));
    rest(open);
  }
  if (seen.size === before) return;
  try { localStorage.setItem(HOME_FOLLOWS, JSON.stringify([...seen])); } catch {}
  // Projects an App from before put away are kept no longer.
  saveAway(storedAway());
}

/**
 * The first time a project is seen since each conversation has a tile: Home keeps the one tile it had, and the
 * project's other idle conversations rest in its conversations' list until something happens in them. Those at
 * work or asking keep theirs.
 */
function agentsClean() {
  if (!agentsSeen) try { agentsSeen = new Set(state.session?.demo ? [] : JSON.parse(localStorage.getItem(AGENTS_FOLLOW) || "[]")); } catch { return; }
  const seen = agentsSeen;
  const before = seen.size;
  for (const project of state.projects) {
    if (seen.has(project.id) || !projectOnline(project)) continue;
    seen.add(project.id);
    const last = lastInProject(project.id);
    const open = openOf(project.id);
    const kept = conversationFor(project) ?? open.filter((card) => !(last?.fresh && card.updated_at <= last.fresh)).sort((a, b) => b.updated_at - a.updated_at)[0];
    const live = liveFor(project).filter((item) => item.working).map((item) => item.card_id);
    rest(open.filter((card) => card !== kept && !isDirector(card) && !card.ask && !IN_MOTION.includes(card.stage) && !live.includes(card.id)));
  }
  if (seen.size === before || state.session?.demo) return;
  try { localStorage.setItem(AGENTS_FOLLOW, JSON.stringify([...seen])); } catch {}
}

/** How a machine's tile is kept among the projects put away. */
const machineKey = (machineId) => `machine:${machineId}`;
const machineOf = (key) => (key.startsWith("machine:") ? key.slice("machine:".length) : null);

/** A machine's tile goes from what is put away once the machine has a project: the tile is gone from Home then. */
function dropGrownMachines() {
  const away = storedAway();
  const kept = [...away].filter((key) => !machineOf(key) || !state.projects.some((project) => project.machine_id === machineOf(key)));
  if (kept.length !== away.size) saveAway(new Set(kept));
}

/** What stands for a key on Home: a project's card or a machine's tile. */
function homeTile(key) {
  const machineId = machineOf(key);
  return machineId ? document.querySelector(`.machine-card[data-machine-id="${CSS.escape(machineId)}"]`) : cardElement(key);
}

const machineEntry = (machineId) => (machineId ? shell.sidebar?.querySelector(`.nav-machine[data-machine-id="${CSS.escape(machineId)}"]`) : null);

/** Where a key is in the side menu: a machine's row, an agent's entry, or a project's row. */
function sidebarEntry(key) {
  const machineId = machineOf(key);
  if (machineId) return machineEntry(machineId);
  return shell.sidebar?.querySelector(`.menu-agent[data-agent="${CSS.escape(key)}"]`) ?? projectEntry(projectOfKey(key));
}

/** Puts a machine's tile away: it shrinks and flies into its entry in the sidebar, then the entry lights up. */
function putAway(key, card = homeTile(key)) {
  const away = storedAway();
  away.add(key);
  saveAway(away);
  const from = card?.isConnected ? card.getBoundingClientRect() : null;
  const copy = from && !lessMotion.matches ? card.cloneNode(true) : null;
  paintSidebar();
  const entry = sidebarEntry(key);
  // It lands where it can be seen, though the sidebar's list scrolls.
  entry?.scrollIntoView({ block: "nearest" });
  const light = () => {
    entry?.classList.remove("took");
    void entry?.offsetWidth;
    entry?.classList.add("took");
  };
  if (copy && entry) {
    flyBetween(copy, from, entry.getBoundingClientRect(), "away").then(light);
  } else {
    light();
  }
  paintMain(false);
}

const projectEntry = (projectId) => shell.sidebar?.querySelector(`.nav-item.project[data-project-id="${projectId}"]`);

/** Light arriving at an agent whose card is not on Home: its entry in the side menu lights up, or its project's row. */
function lightEntry(projectId) {
  const entry = sidebarEntry(projectId);
  if (!entry || lessMotion.matches) return;
  entry.classList.remove("took");
  void entry.offsetWidth;
  entry.classList.add("took");
}

/**
 * A copy of a card moving between its place on Home and its sidebar entry, above everything: shrinking
 * into the entry ("away") or growing out of it ("back"). It is removed when it lands.
 */
function flyBetween(copy, card, entry, way) {
  copy.classList.add("flight-card");
  copy.classList.remove("lifted", "leaving", "refused", "picked", "speaking", "received");
  copy.removeAttribute("id");
  for (const node of copy.querySelectorAll("[id]")) node.removeAttribute("id");
  // Its place on screen already counts how far the card was moved to make room.
  Object.assign(copy.style, { left: `${card.left}px`, top: `${card.top}px`, width: `${card.width}px`, height: `${card.height}px`, translate: "" });
  document.body.append(copy);
  const scale = Math.min(entry.width / card.width, entry.height / card.height);
  const shrunk = `translate(${entry.left - card.left}px, ${entry.top + entry.height / 2 - card.height * scale / 2 - card.top}px) scale(${scale})`;
  const frames = way === "away"
    ? [{ transform: "none", opacity: 1 }, { transform: shrunk, opacity: 0.15 }]
    : [{ transform: shrunk, opacity: 0.15 }, { transform: "none", opacity: 1 }];
  const flight = copy.animate(frames, { duration: 450, easing: "cubic-bezier(0.2, 0.85, 0.25, 1)", fill: "forwards" });
  return flight.finished.catch(() => {}).then(() => copy.remove());
}

/** Brings a machine's tile back on Home, in its machine's column, as tiles are not moved. */
function bringBack(key) {
  const away = storedAway();
  away.delete(key);
  saveAway(away);
  const from = sidebarEntry(key)?.getBoundingClientRect();
  paintSidebar();
  paintMain(false);
  const card = homeTile(key);
  if (from && card && !lessMotion.matches) {
    // The card itself waits unseen while a copy of it grows out of the entry to its place.
    const copy = card.cloneNode(true);
    card.style.visibility = "hidden";
    flyBetween(copy, card.getBoundingClientRect(), from, "back").then(() => { card.style.visibility = ""; });
  }
}

/** Brings a machine's tile back from the sidebar, on Home, going there first from another screen. */
function bringBackFromSidebar(key) {
  if (state.view !== "home" || !pageShown()) {
    const away = storedAway();
    away.delete(key);
    saveAway(away);
    navigate("home");
    return;
  }
  bringBack(key);
}

/** A machine dragged from the sidebar: a chip with its name follows the pointer, and dropped on Home its tile comes back. */
function pullOut(event, key, name) {
  if (event.button !== 0 || state.phone) return;
  const start = { x: event.clientX, y: event.clientY };
  let chip = null;
  const overHome = (x, y) => {
    const main = shell.main?.getBoundingClientRect();
    return Boolean(main && x > main.left && x < main.right && y > main.top && y < main.bottom);
  };
  const move = (next) => {
    if (!chip) {
      if (Math.hypot(next.clientX - start.x, next.clientY - start.y) < 6) return;
      chip = h("div", { class: "drag-chip", "aria-hidden": "true" }, name);
      document.body.append(chip);
    }
    next.preventDefault();
    chip.style.left = `${next.clientX}px`;
    chip.style.top = `${next.clientY}px`;
    chip.classList.toggle("over", overHome(next.clientX, next.clientY));
  };
  const letGo = (up) => {
    removeEventListener("pointermove", move);
    removeEventListener("pointerup", letGo);
    removeEventListener("pointercancel", letGo);
    if (!chip) return;
    chip.remove();
    drag.endedAt = Date.now();
    if (up?.type !== "pointerup" || !overHome(up.clientX, up.clientY)) return;
    bringBackFromSidebar(key);
  };
  addEventListener("pointermove", move);
  addEventListener("pointerup", letGo);
  addEventListener("pointercancel", letGo);
}

/**
 * The machines on the two sides of the presence, each on the side with fewer cards. When that leaves
 * one side much heavier, such as with every project on one machine, the cards are split evenly instead,
 * and a machine that is split is named on both sides.
 */
/**
 * Where each machine's cards go: two machines take the sides, and one alone is split across both.
 * Machines beyond two share the row along the top, which scrolls sideways.
 */
function placesOf(groups) {
  if (groups.length <= 2) {
    const [left, right] = sidesOf(groups);
    return { left, right, top: [] };
  }
  const ranked = groups.map((group, at) => ({ group, at })).sort((a, b) => b.group.tiles.length - a.group.tiles.length || a.at - b.at);
  const inOrder = (list) => list.sort((a, b) => a.at - b.at).map((item) => item.group);
  const [left, right] = inOrder(ranked.slice(0, 2));
  return { left: [left], right: [right], top: inOrder(ranked.slice(2)) };
}

function sidesOf(groups) {
  const sides = [[], []];
  const counts = [0, 0];
  for (const group of groups) {
    const side = counts[0] <= counts[1] ? 0 : 1;
    sides[side].push(group);
    counts[side] += Math.max(1, group.tiles.length);
  }
  if (Math.abs(counts[0] - counts[1]) <= 2) return sides;
  const cards = groups.flatMap((group) => group.tiles.map((tile) => ({ group, tile })));
  const half = Math.ceil(cards.length / 2);
  const regroup = (slice) => slice.reduce((list, { group, tile }) => {
    if (list.at(-1)?.machine === group.machine) list.at(-1).tiles.push(tile);
    else list.push({ ...group, tiles: [tile] });
    return list;
  }, []);
  return [regroup(cards.slice(0, half)), [...regroup(cards.slice(half)), ...groups.filter((group) => !group.tiles.length)]];
}

/**
 * A desktop's Home as it is now: its machines and their tiles by column, all its tiles, the places of those moved, and
 * `frame`, which is all that decides how it is laid out, the machines' own cards included. Null while it has no cards.
 */
function homeNow() {
  if (state.phone || !state.loaded || !state.machines.length || !state.projects.length) return null;
  const wide = homeWide();
  const places = wide ? cardPlaces() : {};
  const away = storedAway();
  // A tile for each agent of each project on Home, hidden projects' too.
  const groups = machineGroups()
    .map((group) => ({ ...group, tiles: group.projects.flatMap(homeTiles), had: group.projects.length > 0 }))
    .filter((group) => group.tiles.length || (!group.had && !away.has(machineKey(group.machine.id))));
  const { left, right, top } = placesOf(groups);
  const tiles = groups.flatMap((group) => group.tiles);
  const placed = Object.fromEntries(tiles.filter((tile) => placeOf(places, tile)).map((tile) => [tile.key, placeOf(places, tile)]));
  const frame = JSON.stringify([wide, [left, top, right].map((column) => column.map((group) => (group.tiles.length ? group.tiles.map((tile) => tile.key) : machineLook(group.machine)))),
    tiles.map((tile) => placed[tile.key] ?? null)]);
  return { wide, left, right, top, tiles, placed, frame };
}

/** What a machine's own card shows. */
const machineLook = (machine) => [machine.id, machine.name, Boolean(machine.online), Boolean(unpaired(machine.id)), machine.version, machine.os];

/** What a desktop's Home shows: its layout and each of its cards. */
function homeLook() {
  const home = homeNow();
  return home && [home.frame, home.tiles.map(tileLook)];
}

/**
 * Brings a desktop's Home on screen up to date in place: only the cards of agents something changed for are made again,
 * and the others stay as they are, with whatever runs on them. False where Home has to be made again whole.
 */
function patchHome() {
  const hub = state.view === "home" ? shell.main.querySelector(".hub") : null;
  const home = hub && homeNow();
  if (!home || hub.dataset.frame !== home.frame) return false;
  const cards = new Map([...hub.querySelectorAll(".project-card")].map((card) => [card.dataset.agent, card]));
  if (cards.size !== home.tiles.length || home.tiles.some((tile) => !cards.has(tile.key))) return false;
  for (const tile of home.tiles) {
    const card = cards.get(tile.key);
    const look = tileLook(tile);
    const naming = card.querySelector(".rename");
    if (tileLooks.get(card) === look && !naming) continue;
    // One in the user's hand and one a name is typed on stay until that is done, and the page is looked at again then.
    if (card === drag.card || (naming && naming === document.activeElement)) shell.mainSignature = "";
    else replaceCard(card, homeCard(tile, look));
  }
  const picked = selectedIds();
  for (const node of hub.querySelectorAll(".agent[data-agent], .child-row[data-agent]")) node.classList.toggle("picked", picked.includes(node.dataset.agent));
  for (const button of hub.querySelectorAll(".card-mute")) {
    const { projectId, card } = button.dataset;
    if ((button.getAttribute("aria-pressed") === "true") !== agentMuted(projectId, card)) paintMute(button, projectId, card);
  }
  return true;
}

/** What a button on a card does, to find the same one on the card made in its place. */
const controlKey = (button) => [button.dataset.action, button.dataset.agent, button.dataset.action === "option" ? button.textContent : ""].join("\n");

/**
 * Puts a card made again in the place of the one before it. Where it stands, how it moves, the light on its line and the
 * focus in it go on as they were, so only what it says is seen to change.
 */
function replaceCard(before, card) {
  // The place it was moved to, and how far it stands from there to keep clear of the others (spreadCards).
  for (const name of ["side", "guest"]) if (name in before.dataset) card.dataset[name] = before.dataset[name];
  for (const name of ["--x", "--y", "--h"]) if (before.style.getPropertyValue(name)) card.style.setProperty(name, before.style.getPropertyValue(name));
  card.style.translate = before.style.translate;
  // Who speaks is lit at the next frame (layoutLights), and stays lit until then.
  card.classList.toggle("speaking", before.classList.contains("speaking"));
  for (const row of before.querySelectorAll(".child-row.speaking")) card.querySelector(`.child-row[data-agent="${CSS.escape(row.dataset.agent)}"]`)?.classList.add("speaking");
  // A glide, the way out of the orb or settling in, which goes on from where it is. What the stylesheet runs begins with the card.
  const moving = before.getAnimations().filter((animation) => !(animation instanceof CSSAnimation || animation instanceof CSSTransition));
  const focused = before.contains(document.activeElement) ? controlKey(document.activeElement) : null;
  before.after(card);
  if (focused !== null) [...card.querySelectorAll("button")].find((button) => controlKey(button) === focused)?.focus({ preventScroll: true });
  before.remove();
  for (const animation of moving) animation.effect.target = card;
  followCard(before, card);
}

/**
 * The command center: the orb in the middle with whom it talks to under it, and each machine's cards beside it, tied to
 * the orb by lines that light carries along. A phone has a list instead (`homeList`), with the orb in its tab bar.
 */
function homeView() {
  const first = nothingToWorkOn();
  if (first || !state.loaded) {
    return h("main", { class: "page" }, phoneBar({ title: "Home" }),
      h("div", { class: "home" }, h("div", { class: "heading" }, h("h1", {}, "Home")), first));
  }
  const page = (frame, ...content) => h("main", { class: "page command-page hub-page" }, phoneBar({ title: "Home" }), h("div", { class: "hub", "data-frame": frame }, content));
  // On a phone one list, what needs the user first, over the orb in the tab bar.
  if (state.phone) return page(null, h("div", { class: "heading" }, h("h1", {}, "Home")), homeList());
  const { wide, left, right, top, tiles, placed, frame } = homeNow();
  const column = (groups) => h("div", { class: "agents" }, homeCards(groups, placed));
  const moved = tiles.filter((tile) => placed[tile.key]);
  // The column a moved card would be in, where it shows while there is no room for it.
  const sides = new Map(Object.entries({ left, top, right }).flatMap(([side, groups]) => groups.flatMap((group) => group.tiles.map((tile) => [tile.key, side]))));
  return page(frame,
    h("section", { class: "side left", id: "projects", "data-column": "left", "data-scroll": "home-left", "aria-label": "Projects" }, column(left)),
    top.length ? h("section", { class: "top-row", id: "top-projects", "data-column": "top", "data-scroll": "home-top", "aria-label": "Projects on more machines" }, column(top)) : null,
    // The middle holds the orb, large, while Home is on screen (placeOrb).
    h("section", { class: "presence", id: "presence" }),
    h("section", { class: "side right", id: "more-projects", "data-column": "right", "data-scroll": "home-right", "aria-label": "More projects" }, column(right)),
    wide ? h("section", { class: "free-cards", id: "free-cards", "aria-label": "Moved projects" }, moved.map((tile) => placedCard(homeCard(tile), placed[tile.key], sides.get(tile.key)))) : null);
}

function updateHistoryFade() {
  const page = shell.main.querySelector(".history-page");
  if (page) page.classList.toggle("more-below", page.scrollHeight - page.clientHeight - page.scrollTop > 1);
}

const historyResize = new ResizeObserver(updateHistoryFade);

function historyTitle(title, card) {
  let header = title;
  if (card && (card.name || card.number || isDirector(card))) {
    const actor = isDirector(card) || card.name ? agentName(card) : `Agent #${card.number}`;
    if (actor && actor !== targetOf(card).projectName && actor !== title) {
      header = actor.endsWith(" " + title) ? actor : `${actor} · ${title}`;
    }
  }
  return h("div", { class: "title truncate" }, header);
}

function historyWhen(when) {
  const full = when ? new Date(when * 1000).toLocaleString() : null;
  return h("time", { class: "muted truncate when", "data-tip": full, "aria-label": full }, ago(when));
}

/** The project a row is on, with its machine as the tooltip. */
const historyPlace = (projectName, machineName) => h("div", { class: "muted truncate", "data-tip": machineName || null }, projectName);

/** A conversation, open or closed. An open one says what it does or waits on, or at rest whether a terminal has it. */
function cardRow(card) {
  const { projectName, machineName } = targetOf(card);
  const rests = card.stage !== "history" && !waitingOn(card).length && !IN_MOTION.includes(card.stage);
  const label = rests ? h("div", { class: "state-label" }, h("span", { class: "truncate" }, openInTerminal(card) ? "Terminal" : "Open")) : stateLabel(card);
  if (card.last_effort) label.dataset.tip = reasoningTip(card.last_effort);
  if (card.harness) label.prepend(harnessMark(card.harness, 13));
  return h("button", {
    class: `list-row with-project${card.stage === "history" && card.outcome === "failed" ? " history-failed" : ""}`,
    "data-card": card.title, "data-history-id": card.id, "data-stage": card.stage, onClick: () => openCard(card.id),
  }, historyTitle(card.title, card), historyPlace(projectName, machineName), label, historyWhen(card.updated_at));
}

/** A session started in a terminal, which a press carries on here. */
function sessionRow(session) {
  const project = state.projects.find((candidate) => candidate.id === session.project_id);
  return h("button", { class: "list-row with-project", "data-session": session.id, onClick: () => continueSession(session) },
    historyTitle(session.title),
    historyPlace(project?.name ?? session.project_name, session.machine_name),
    h("div", { class: "state-label", "data-tip": [session.live ? "Written to in the last two minutes. It may still be open in a terminal." : null,
      reasoningTip(session.effort)].filter(Boolean).join(" ") || null },
      harnessMark(session.harness, 13),
      // Written to in the last two minutes: most likely still open in a terminal.
      session.live ? h("span", { class: "dot blue pulse" }) : null,
      h("span", { class: "truncate" }, session.live ? "Live" : "Terminal")),
    historyWhen(session.updated_at));
}

/**
 * What Conversations lists, newest first: every conversation but an open one of a room's, and the sessions started in a
 * terminal in the last 30 days. A session carried on here is listed once, as its conversation, closed ones too.
 */
function historyRows() {
  const listed = new Set(state.cards.map((card) => card.id));
  const shown = (one) => state.historyProject === "all" || one.project_id === state.historyProject;
  return [
    ...state.cards.filter((card) => (card.stage === "history" || !card.room_id) && shown(card)).map((card) => ({ at: card.updated_at, card })),
    ...(state.sessions ?? []).filter((session) => !listed.has(session.card_id) && shown(session)).map((session) => ({ at: session.updated_at, session })),
  ].sort((a, b) => b.at - a.at);
}

let taskHistoryAt = 0;
let taskHistoryAsking = false;

async function loadTaskHistory(now = false) {
  if (taskHistoryAsking) return;
  if (!now && state.taskHistory !== null && Date.now() - taskHistoryAt < 1500) return;
  taskHistoryAsking = true;
  taskHistoryAt = Date.now();
  try {
    const items = await api("GET", "/v1/tasks/history");
    items.sort((a, b) => (b.done_at || b.archived_at || b.updated_at || 0) - (a.done_at || a.archived_at || a.updated_at || 0));
    state.taskHistory = items;
  } catch {
    state.taskHistory ??= [];
  } finally {
    taskHistoryAsking = false;
  }
  if (state.view === "history" && !state.openCard && mainSignature() !== shell.mainSignature) paintMain(false);
  if (document.querySelector(".scrim")) refreshTaskSheet();
}

function cardHistoryRow(task) {
  const project = state.projects.find((candidate) => candidate.id === task.project_id);
  const projectName = project?.name ?? task.project_name ?? "";
  const completed = Boolean(task.done_at);
  const when = task.done_at || task.archived_at || task.updated_at;
  const fullWhen = when ? new Date(when * 1000).toLocaleString() : null;
  const statusTip = completed
    ? (task.archived_at ? `Done ${fullWhen}` : `Done ${fullWhen} (on Board)`)
    : `Deleted from ${LANE_NAMES[task.lane] ?? task.lane}${fullWhen ? ` · ${fullWhen}` : ""}`;
  return h("button", {
    class: `list-row with-project history-task-row${task.outcome === "failed" ? " history-failed" : ""}`,
    "data-history-task": task.id,
    "data-title": task.title,
    "data-status": completed ? "done" : "deleted",
    onClick: () => openTask(task),
  },
    historyTitle(task.title, state.cards.find((card) => card.id === task.card_id)),
    h("div", { class: "muted truncate" }, projectName),
    h("div", { class: `state-label ${completed ? "" : "muted"}`, "data-tip": statusTip },
      completed && task.harness && task.card_id ? harnessMark(task.harness, 13) : null,
      h("span", { class: "truncate" }, completed ? "Done" : "Deleted"),
      task.outcome === "failed" ? "Failed" : null),
    historyWhen(when));
}

/** A page's project filter, with every project, while there is more than one. */
function projectFilter(id, current, choose) {
  if (state.projects.length < 2) return null;
  return choicePicker(id, [{ id: "all", label: "All projects" }, ...state.projects.map((project) => ({ id: project.id, label: projectLabel(project) }))], current, choose, "Project");
}

function historyView() {
  const isCards = state.historyTab === "cards";
  if (isCards && state.taskHistory === null) loadTaskHistory();
  const switcher = segmented([["conversations", "Conversations"], ["cards", "Cards"]], state.historyTab, (tab) => {
    state.historyTab = tab;
    if (tab === "cards") loadTaskHistory(true); else loadSessions();
    paintMain(false);
  }, { label: "History" });
  if (state.historyProject !== "all" && !state.projects.some((project) => project.id === state.historyProject)) state.historyProject = "all";
  const filter = projectFilter("history-project", state.historyProject, (id) => { state.historyProject = id; paintMain(false); });
  let body = null;
  if (isCards) {
    const all = state.taskHistory ?? [];
    const shown = state.historyProject === "all" ? all : all.filter((task) => task.project_id === state.historyProject);
    body = state.taskHistory === null
      ? (state.loaded && state.projects.length ? h("div", { class: "empty-state muted loading", role: "status" }, "Loading") : null)
      : shown.length
        ? h("div", { class: "group", id: "card-history" }, shown.map(cardHistoryRow))
        : state.loaded && state.projects.length ? h("div", { class: "empty-state muted", id: "no-card-history" }, "No card history") : null;
  } else {
    const rows = historyRows();
    body = rows.length ? h("div", { class: "group" }, rows.map(({ card, session }) => (card ? cardRow(card) : sessionRow(session))))
      : !state.loaded || !state.projects.length ? null
      // Each machine reads its terminal sessions from disk, which takes a moment. Conversations are listed at once.
      : state.sessions === null ? h("div", { class: "empty-state muted loading", role: "status" }, "Loading")
      : h("div", { class: "empty-state muted", id: "no-history" }, "No conversations");
  }
  return h("main", { class: "page history-page" }, phoneBar({ title: "History" }), h("div", { class: "narrow" },
    h("div", { class: "heading" }, h("h1", {}, "History"), h("div", { class: "history-controls" }, filter, switcher)),
    h("div", { class: "history-summary" },
      h("div", {}, h("strong", {}, String(workingCount())), "Working"),
      h("div", {}, h("strong", {}, String(waitingCount())), "Need you")),
    nothingToWorkOn(),
    body));
}

// ---- files -------------------------------------------------------------------------
// Every image agents showed, newest first, from every machine and from what this device keeps. A copy read once
// stays here for a week after it arrived or was last opened, so it still opens when its machine is off.

const FILES_SEEN = "unimatrix.files-seen";

/** When Files was last looked at. The first run starts from now, so nothing from before counts as new. */
function filesSeenAt() {
  let seen = 0;
  try { seen = Number(localStorage.getItem(FILES_SEEN)) || 0; } catch {}
  if (!seen) {
    seen = Math.floor(Date.now() / 1000);
    try { localStorage.setItem(FILES_SEEN, String(seen)); } catch {}
  }
  return seen;
}

const newFileCount = () => {
  if (state.view === "files" || !state.files?.length) return 0;
  const seen = filesSeenAt();
  return state.files.filter((file) => file.created_at > seen).length;
};

/** Everything listed now counts as seen, by the newest image's time should its machine's clock run ahead. */
function markFilesSeen() {
  const newest = Math.max(Math.floor(Date.now() / 1000), ...(state.files ?? []).map((file) => file.created_at || 0));
  try { localStorage.setItem(FILES_SEEN, String(newest)); } catch {}
}

// Every look asks every machine for its list, which a busy agent changes often, so away from Files it is read at most
// once a minute: enough for its count, and to keep new images on this device soon after they arrive.
const FILES_EVERY = 60000;
let filesReadAt = 0;

async function loadFiles() {
  filesReadAt = Date.now();
  try {
    state.files = await invoke("files_list");
  } catch {
    // What is listed stays until the next look.
    state.files ??= [];
  }
  if (state.view === "files") markFilesSeen();
  paint();
}

function filesView() {
  const files = state.files ?? [];
  return h("main", { class: "page" }, phoneBar({ title: "Files" }), h("div", { class: "narrow" },
    h("div", { class: "heading" }, h("h1", {}, "Files")),
    // Images kept here open with their machines off, so only an error loading stands above them.
    files.length && state.loaded ? null : nothingToWorkOn(),
    files.length ? h("div", { class: "group files", id: "files" }, fileRows(files))
      : state.files && state.projects.length ? h("div", { class: "empty-state muted", id: "no-files" }, "No images yet") : null));
}

/** A row per image: its thumbnail, what it shows, where it came from and when. A press opens it. */
function fileRows(files) {
  const rows = files.map((file) => {
    const thumb = h("span", { class: "image-thumb file-thumb loading", id: `file-thumb-${file.id}`, "aria-hidden": "true" });
    const seen = imagesSeen.get(`${file.id}:thumb`);
    if (seen) showThumb(thumb, seen.source);
    const row = h("button", {
      class: "list-row file-row", "data-file": file.id, "data-tip": file.name || null, "aria-label": `Open image ${file.name ?? ""}`.trim(),
      onClick: () => openImage(file, { among: state.files, fromFiles: true }),
    }, thumb,
      h("div", { class: "title truncate" }, file.caption || file.name || "Image"),
      h("div", { class: "muted truncate" }, file.project_name),
      h("div", { class: "muted truncate when" }, ago(file.created_at)));
    return { file, thumb, row };
  });
  waitForThumbs(rows.filter(({ file }) => !imagesSeen.has(`${file.id}:thumb`)).map(({ file, thumb }) => ({ image: file, thumb, wanted: () => thumb.isConnected })));
  return rows.map(({ row }) => row);
}
// ---- decisions ---------------------------------------------------------------------
// Everything that waits for the user, over all projects and machines, decided right there. Beside it, what their
// Directors' decisions were settled with, and what agents may use of the machines' secrets and did.

/** Its tabs. An App that owns no project hears of no secret. */
const decisionsTabs = () => [["waiting", "Waiting"], ["decided", "Decided"], ...(ownedProjects().length ? [["secrets", "Secrets"]] : [])];
const decisionsTab = () => (decisionsTabs().some(([tab]) => tab === state.decisionsTab) ? state.decisionsTab : "waiting");

function showDecisionsTab(tab) {
  state.decisionsTab = tab;
  if (tab === "decided") loadDecided();
  if (tab === "secrets") loadSecretUses();
  paintMain(false);
}

function decisionsView() {
  const tab = decisionsTab();
  return h("main", { class: "page decisions-page" }, phoneBar({ title: "Decisions" }), h("div", { class: "narrow" },
    h("div", { class: "heading" }, h("h1", {}, "Decisions"),
      h("div", { class: "history-controls" }, segmented(decisionsTabs(), tab, showDecisionsTab, { tabs: true, label: "Decisions" }))),
    nothingToWorkOn(),
    tab === "secrets" ? secretsList() : tab === "decided" ? decidedList() : waitingList()));
}

/** Everything the page shows that the cards alone do not tell, so it is drawn again when any of it changes. */
function decisionsLook() {
  return [decisionsFrame(), waitingGroups().map(({ id, name, asks }) => [id, name, asks.map((one) => [entryLook(one), ago(askedAt(one))])]),
    state.decided?.map((entry) => [entry.id, entry.answer, entry.was, entry.settled_at, ago(entry.settled_at), entry.director?.id, decidedPlace(entry)]) ?? null];
}

/** What the page has around its list. While it stays the same, the list changes in place. */
const decisionsFrame = () => JSON.stringify([decisionsTab(), decisionsTabs().length, state.phone, state.loaded, state.loadError, state.machines.length > 0, state.projects.length > 0]);

/** Since when something waits: a Director's decision by its own time, the rest by when its conversation last changed. */
const askedAt = (one) => one.ask.decision?.created_at ?? one.updated_at;

/** What waits, by project: the one that waited longest first in each, and so are the projects. */
function waitingGroups() {
  const groups = new Map();
  for (const one of waitingAsks().sort((a, b) => askedAt(a) - askedAt(b) || a.id.localeCompare(b.id))) {
    if (!groups.has(one.project_id)) groups.set(one.project_id, []);
    groups.get(one.project_id).push(one);
  }
  return [...groups].map(([id, asks]) => {
    const project = state.projects.find((candidate) => candidate.id === id);
    return { id, name: project ? projectLabel(project) : targetOf(asks[0]).projectName, asks };
  });
}

function waitingList() {
  const groups = waitingGroups();
  if (!groups.length) return state.loaded && state.projects.length ? h("div", { class: "empty-state muted", id: "no-decisions" }, "Nothing waiting") : null;
  const list = h("div", { class: "decision-list", id: "waiting-decisions", "data-frame": decisionsFrame() });
  fillDecisions(list, groups);
  return list;
}

const entryKey = (one) => `${one.id}\n${one.ask.id}`;
/** What an entry is drawn from. How long it waits changes in place. */
const entryLook = (one) => JSON.stringify([one.ask.id, agentLabel(one), askedFor(one), one.title, targetOf(one), one.ask.plan ? fingerprint(one.ask.plan) : null,
  one.plan_schedule ?? null, askAnswers[one.ask.id] ?? null, isPressed(one)]);

/** One thing that waits: whose it is, since when, Talk, and its panel as it is everywhere else. */
function decisionEntry(one) {
  return h("section", {
    class: "decision-entry", "data-card": one.id, "data-ask": one.ask.id, "data-kind": one.ask.decision ? "decision" : askKind(one), "data-key": entryKey(one),
    "data-signature": entryLook(one), "aria-label": `${agentLabel(one)}, ${BADGE[askKind(one)]}`,
  },
    h("div", { class: "entry-head" },
      h("span", { class: "entry-name truncate", "data-tip": one.title }, agentLabel(one)),
      askedFor(one) ? h("span", { class: "asked-for truncate" }, askedFor(one)) : null,
      h("span", { class: "entry-when", "data-tip": new Date(askedAt(one) * 1000).toLocaleString() }, ago(askedAt(one))),
      h("button", { class: "link-btn entry-talk", "data-action": "talk", "aria-label": `Talk to ${agentLabel(one)}`, onClick: () => talkAbout(one) }, "Talk")),
    askPanel(one, true));
}

/** Opens a conversation with what was pressed on top. A decision stays open while it is talked over. */
function talkAbout(one) {
  turnTo(one);
  openCard(one.id).catch(toast);
}

/**
 * Brings the list on screen up to date in place, so an entry nobody touched stays as it is, and one being typed in keeps
 * its box, its words and its caret. False where the page has to be made again.
 */
function patchDecisions() {
  const list = shell.main.querySelector("#waiting-decisions");
  if (!list || state.view !== "decisions" || state.openCard || list.dataset.frame !== decisionsFrame()) return false;
  const groups = waitingGroups();
  if (groups.length) fillDecisions(list, groups);
  return groups.length > 0;
}

function fillDecisions(list, groups) {
  const entries = new Map([...list.querySelectorAll(".decision-entry")].map((node) => [node.dataset.key, node]));
  const sections = new Map([...list.children].map((node) => [node.dataset.projectId, node]));
  const typing = list.contains(focusedField()) ? focusedField() : null;
  if (typing) {
    // Nothing changes places under the user's hands: what is new comes after what was there.
    const place = (map, key) => { const at = [...map.keys()].indexOf(key); return at < 0 ? map.size : at; };
    groups.sort((a, b) => place(sections, a.id) - place(sections, b.id));
    for (const { asks } of groups) asks.sort((a, b) => place(entries, entryKey(a)) - place(entries, entryKey(b)));
  }
  keepOrder(list, groups.map(({ id, name, asks }) => {
    const section = sections.get(id) ?? h("section", { class: "decision-group", "data-project-id": id }, h("h2", { class: "section-head" }), h("div", { class: "group" }));
    const [head, rows] = section.children;
    if (head.textContent !== name) head.textContent = name;
    keepOrder(rows, asks.map((one) => {
      const node = entries.get(entryKey(one));
      // The one being typed in is made again only once its answer is on its way.
      if (!node || (node.dataset.signature !== entryLook(one) && (!node.contains(typing) || isPressed(one)))) return decisionEntry(one);
      const when = node.querySelector(".entry-when");
      if (when.textContent !== ago(askedAt(one))) when.textContent = ago(askedAt(one));
      return node;
    }));
    return section;
  }));
}

/** Gives a list these children in this order. The one with the focus is never taken out, so nothing in it is lost. */
function keepOrder(list, nodes) {
  for (const child of [...list.children]) if (!nodes.includes(child)) child.remove();
  if (nodes.length === list.children.length && nodes.every((node, index) => list.children[index] === node)) return;
  const still = nodes.findIndex((node) => node.parentNode === list && node.contains(document.activeElement));
  nodes.forEach((node, index) => {
    if (index < still) list.insertBefore(node, nodes[still]);
    else if (index > still) list.append(node);
  });
}

/** The decisions open on every Director's Card, by id. */
const openDecisions = () => state.cards.flatMap((card) => (card.decisions ?? []).map((decision) => decision.id));

/** Reads what the Directors' decisions were settled with. A machine from before keeps none, and is left out. */
async function loadDecided() {
  const listed = await api("GET", "/v1/decisions").catch(() => null);
  state.decided = Array.isArray(listed) ? [...listed].sort((a, b) => b.settled_at - a.settled_at) : (state.decided ?? []);
  paint();
}

function decidedList() {
  const decided = state.decided;
  if (decided === null) return null;
  return decided.length ? h("div", { class: "group", id: "decided" }, decided.map(decidedRow))
    : state.loaded && state.projects.length ? h("div", { class: "empty-state muted", id: "no-decided" }, "Nothing decided yet") : null;
}

/** The project a settled decision was made in, with its machine's where two share a name. */
function decidedPlace(entry) {
  const project = state.projects.find((candidate) => candidate.id === entry.project_id);
  return project ? projectLabel(project) : entry.project_name ?? "";
}

/** A settled decision: what was asked, the answer, where and when. Who settled it, and how, is in the tooltip. */
function decidedRow(entry) {
  const tip = [`${entry.how === "words" ? "Said" : "Picked"}${entry.by ? ` by ${entry.by}` : ""}`, entry.was ? `Was ${entry.was}` : null].filter(Boolean).join(" · ");
  return h("button", { class: "list-row decided-row", "data-decision": entry.id, "data-how": entry.how, "data-tip": tip, onClick: () => openDecided(entry) },
    h("div", { class: "title" }, entry.question),
    h("div", { class: "decided-answer" }, entry.answer),
    h("div", { class: "muted truncate decided-place" }, decidedPlace(entry)),
    h("div", { class: "muted decided-when", "data-tip": new Date(entry.settled_at * 1000).toLocaleString() }, ago(entry.settled_at)));
}

/** A settled decision with its options, the chosen one marked. Another pick changes it, while its Director is on. */
function openDecided(entry) {
  const { director } = entry;
  const one = asDecision(director ?? { id: null, role: "director", project_id: entry.project_id, project_name: entry.project_name, machine_name: entry.machine_name }, entry);
  openSheet([agentName(one), askedFor(one)].filter(Boolean).join(" "),
    h("div", { class: "ask-sheet", id: "decided-sheet", "data-ask": entry.id, "data-press": director ? pressKey(one) : null }, askPanel(one, true)),
    director ? h("div", { class: "sheet-actions" },
      h("button", { class: "btn", id: "decided-talk", "data-action": "talk", onClick: () => { closeSheet(); openCard(director.id).catch(toast); } }, "Talk")) : null);
  const other = document.querySelector("#decided-sheet .question-other-box");
  if (other?.value) fitBox(other);
}

/**
 * Opens a board card over the page it was pressed on: from its project's board, or from Done or History. A copy older
 * than the open conversation's own is read again, and that one is the last resort, as History lists only the newest.
 * Nothing opens once the user has gone elsewhere.
 */
async function openBoardCard(projectId, id) {
  const page = () => `${state.view}\n${state.openCard}`;
  const pressedOn = page();
  const own = state.detail?.tasks?.find((task) => task.id === id);
  const found = () => knownTasks().find((task) => task.id === id && !(own?.updated_at > task.updated_at));
  if (!found()) {
    if (board.projectId !== projectId) chooseBoardProjectQuietly(projectId);
    await loadBoard(true);
  }
  if (!found()) await loadTaskHistory(true);
  if (page() !== pressedOn) return;
  const task = found() ?? own;
  if (task) openTask(task); else toast(board.error || "That card is no longer there.");
}

// The secrets agents may use now without asking, and every use of one on every machine, newest first. The values
// never leave their machines.

async function loadSecretUses() {
  // A machine that does not answer is left out, and the next look tries again.
  const [uses, grants] = await Promise.allSettled([api("GET", "/v1/secret-uses"), api("GET", "/v1/secret-grants")]);
  state.secretUses = uses.status === "fulfilled" ? uses.value.sort((a, b) => b.at - a.at) : (state.secretUses ?? []);
  state.secretGrants = grants.status === "fulfilled" ? grants.value.sort((a, b) => a.at - b.at) : (state.secretGrants ?? []);
  paint();
}

function secretsList() {
  const uses = state.secretUses;
  return [
    // What agents may use now without asking, each with a way to end it. Only there while something is.
    state.secretGrants?.length ? h("section", { class: "requests-group", id: "allowed-now" },
      h("div", { class: "section-head" }, h("h2", {}, "Allowed now")),
      h("div", { class: "group grants" }, state.secretGrants.map(grantRow))) : null,
    h("section", { class: "requests-group", id: "secret-log" },
      h("div", { class: "section-head" }, h("h2", {}, "Log")),
      uses === null ? null
        : uses.length ? h("div", { class: "group log" }, uses.map(logRow))
        : h("div", { class: "empty-state muted", id: "no-uses" }, "No secret used yet")),
  ];
}

/** A secret an agent asks for, from its Bridge Service: its name, whose request it is, the agent's reason and the answers. */
function requestPanel(card) {
  const ask = card.ask;
  const target = targetOf(card);
  const why = ask.action.replace(/^Use [^:]+:\s*/, "");
  const permit = (allow, always = false) => act("permit", JSON.stringify({ ask: ask.id, allow, ...(always ? { always } : {}) }), card);
  return h("div", { class: "request", "data-card": card.id, "data-ask": ask.id, "data-secret": ask.secret, "data-project": target.projectName },
    h("div", { class: "request-name selectable" }, ask.secret),
    h("div", { class: "request-place truncate", "data-tip": card.title }, `${target.projectName} · ${target.machineName}`),
    h("div", { class: "request-why selectable" }, why),
    h("div", { class: "panel-actions" },
      h("button", { class: "btn", ...decidingLook(card), "data-action": "deny", "data-project": target.projectName, onClick: () => permit(false) }, "Deny"),
      h("button", { class: "btn", ...decidingLook(card), "data-action": "always", "data-project": target.projectName, "data-tip": "Allows it for the rest of this conversation without asking", onClick: () => permit(true, true) }, "Always"),
      h("button", { class: "btn primary", ...decidingLook(card), "data-action": "allow", "data-project": target.projectName, "data-secret": ask.secret, "data-tip": "Allows it until this turn ends", onClick: () => permit(true) }, "Allow")));
}

/** A permission that still holds: which secret, whose, for how long and since when, and Take back. */
function grantRow(grant) {
  const machines = new Set((state.secretGrants ?? []).map((one) => one.machine_id));
  const place = [grant.project_name, machines.size > 1 ? grant.machine_name : null].filter(Boolean).join(" · ") || grant.machine_name;
  const tip = [grant.title, grant.agent, grant.by ? `Allowed ${grant.by}` : null].filter(Boolean).join(" · ");
  const takeBack = async (button) => {
    button.disabled = true;
    try {
      await api("DELETE", `/v1/cards/${grant.card_id}/secret-grants/${encodeURIComponent(grant.name)}`);
    } catch (error) { toast(error); }
    await loadSecretUses();
  };
  return h("div", { class: "grant-row", "data-card": grant.card_id, "data-secret": grant.name, "data-project": grant.project_name ?? "", "data-lasts": grant.lasts },
    h("span", { class: "log-secret truncate" }, grant.name),
    h("span", { class: "log-place truncate", "data-tip": tip || null }, place),
    h("span", { class: "grant-lasts" }, grant.lasts === "turn" ? "For the turn" : "For the conversation"),
    h("span", { class: "log-when", "data-tip": new Date(grant.at * 1000).toLocaleString() }, since(grant.at)),
    h("button", { class: "btn", "data-action": "take-back", "data-secret": grant.name, "data-tip": "Ends it now. The agent has to ask again.", onClick: (event) => takeBack(event.currentTarget) }, "Take back"));
}

/** One use of a secret: when, which, whose, and what came of it. Who acted and why is in the tooltip. */
function logRow(row) {
  const what = secretOutcome(row);
  const machines = new Set((state.secretUses ?? []).map((use) => use.machine_id));
  const place = [row.project_name, machines.size > 1 ? row.machine_name : null].filter(Boolean).join(" · ") || row.machine_name;
  const tip = [row.by, row.why].filter(Boolean).join(" · ");
  return h("div", { class: `log-row ${row.what}`, "data-what": row.what, "data-secret": row.name, "data-project": row.project_name ?? "" },
    h("span", { class: "log-when", "data-tip": new Date(row.at * 1000).toLocaleString() }, since(row.at)),
    h("span", { class: "log-secret truncate" }, row.name),
    h("span", { class: "log-place truncate" }, place),
    h("span", { class: "log-what", "data-tip": tip || null }, row.count > 1 ? `${what} ×${row.count}` : what));
}

// ---- spoken ------------------------------------------------------------------------
// Every line agents said aloud, on every machine, newest first: who, the words and when. A press opens the line where it
// was said, and its speaker plays it again. A machine hands them out a page at a time.

/** The project whose lines the page shows, or "all". */
const spokenProject = () => (state.projects.some((project) => project.id === state.spokenProject) ? state.spokenProject : "all");

/**
 * The lines this page holds of the project picked, by machine and id, as an id is its machine's own. `ends` has the
 * machines that have more, each with when its lines read so far end. `missed` has those that did not answer Earlier, each
 * with the second it was asked up to. Whoever waits for a page keeps this list, and lets the page go when another list
 * has taken its place.
 */
function spokenList() {
  const project = spokenProject();
  if (state.spoken?.project !== project) state.spoken = { project, lines: new Map(), ends: new Map(), missed: new Map(), read: false, reading: false, again: false, earlier: false };
  return state.spoken;
}

const lineKey = (line) => `${line.machine_id}/${line.id}`;

/** Reads a page of the list's project: the newest lines, or those said up to the second `until`. */
function readSpoken(list, until = null) {
  const asked = new URLSearchParams();
  if (list.project !== "all") asked.set("project", list.project);
  if (until !== null) asked.set("until", until);
  const query = String(asked);
  return api("GET", query ? `/v1/spoken?${query}` : "/v1/spoken");
}

const addSpoken = (list, page) => { for (const line of page) list.lines.set(lineKey(line), line); };

/** Takes in the page a list starts with, or goes on with below its cut, and where its machines' lines end now. */
function takePage(list, page) {
  addSpoken(list, page);
  for (const line of page) list.ends.delete(line.machine_id);
  for (const line of page) if (line.more) list.ends.set(line.machine_id, line.created_at);
}

/** Only lines newer than this are shown: below it a machine has lines this page has not read. 0 with none that has. */
const cutOf = (list) => Math.max(0, ...list.ends.values());

/** Whether lines are missing between the newest ones and those held: a machine's page ends before it reaches them. */
function leavesHole(list, page) {
  const newest = new Map();
  for (const { machine_id, id } of list.lines.values()) newest.set(machine_id, Math.max(id, newest.get(machine_id) ?? id));
  return page.some((line) => line.more && !(line.id <= newest.get(line.machine_id)));
}

/**
 * Whether a machine that did not answer Earlier does now, asked the same again. The newest page can't tell: one that is
 * off is in it with what it last sent.
 */
async function missedAnswers(list) {
  for (const [id, until] of list.missed) {
    if (!machineOnline(id, false) || unpaired(id)) continue;
    const page = await readSpoken(list, until).catch(() => []);
    if (page.some((line) => line.machine_id === id)) return true;
  }
  return false;
}

/** Lets go of all there is of a machine no longer paired with. Paired again, it is read as one never seen. */
function dropUnpaired(list, page) {
  for (const id of new Set([...list.lines.values()].map((line) => line.machine_id))) {
    if (page.some((line) => line.machine_id === id) || (state.machines.some((machine) => machine.id === id) && !unpaired(id))) continue;
    list.ends.delete(id);
    list.missed.delete(id);
    for (const [key, line] of list.lines) if (line.machine_id === id) list.lines.delete(key);
  }
}

const paintSpoken = () => { if (state.view === "spoken" && !state.openCard) paint(); };

/**
 * Reads the newest lines and adds them to those held. It starts over with them where they leave a hole, and once a machine
 * that Earlier went on without answers again.
 */
async function loadSpoken() {
  const list = spokenList();
  if (list.reading) { list.again = true; return; }
  list.reading = true;
  const page = await readSpoken(list).catch((error) => { if (!list.read) toast(error); return null; });
  const back = page !== null && await missedAnswers(list);
  list.reading = false;
  if (spokenList() !== list) return;
  const again = list.again;
  list.again = false;
  if (page && (!list.read || back || leavesHole(list, page))) {
    state.spoken = null;
    takePage(spokenList(), page);
  } else if (page) {
    dropUnpaired(list, page);
    addSpoken(list, page);
  }
  state.spoken.read = true;
  paintSpoken();
  if (again) loadSpoken();
}

/** Reads the page before what is shown, from the machines that answer. */
async function loadEarlier() {
  const list = spokenList();
  const cut = cutOf(list);
  if (list.earlier || !cut) return;
  list.earlier = true;
  paintSpoken();
  try {
    const page = await readSpoken(list, cut);
    // With no line at all nobody answered, and Earlier stays as it was.
    if (spokenList() === list && page.length) {
      // A machine that has more answers with the line it stopped at at least, so one with no line did not answer.
      for (const id of list.ends.keys()) {
        if (page.some((line) => line.machine_id === id)) continue;
        list.ends.delete(id);
        list.missed.set(id, cut);
      }
      // One missed before has a gap above these lines, so they wait until the list starts over with it.
      takePage(list, page.filter((line) => !list.missed.has(line.machine_id)));
    }
  } catch (error) {
    toast(error);
  } finally {
    list.earlier = false;
    paintSpoken();
  }
}

/** The lines shown, newest first, each with its agent's name, its place and whether it would be heard now. */
function spokenRows() {
  const list = spokenList();
  const cut = cutOf(list);
  const known = new Map();
  const about = (line) => {
    if (!known.has(line.card_id)) known.set(line.card_id, saidBy(line));
    return known.get(line.card_id);
  };
  return [...list.lines.values()].filter((line) => line.created_at > cut)
    .sort((a, b) => b.created_at - a.created_at || (a.machine_id === b.machine_id ? b.id - a.id : a.machine_id < b.machine_id ? -1 : 1))
    .map((line) => ({ line, ...about(line) }));
}

/**
 * Whose line it is, and where it was said: the room, the title of a conversation in History, whose agent's number
 * another may have by now, or else the project where the agent's name does not say it. `heard` is whether its machine
 * would say it now and this device play it.
 */
function saidBy(line) {
  const card = state.cards.find((candidate) => candidate.id === line.card_id);
  const project = state.projects.find((candidate) => candidate.id === line.project_id);
  const name = card ? agentLabel(card) : line.project_name;
  const label = project ? projectLabel(project) : line.project_name;
  return {
    card, name, place: roomTitleOf(line.room_id) ?? (card?.stage === "history" ? card.title : name.includes(label) ? null : label),
    // Until a conversation on its machine was read, there is no telling whether it speaks.
    heard: Boolean(state.voice?.ready) && machineOnline(line.machine_id, project?.online) && speaksOn[line.machine_id] !== false && !isMuted(line.project_id, line.card_id),
  };
}

/** Everything the page shows, so it is drawn again when any of it changes. The day is in it, as today's times become yesterday's. */
function spokenLook() {
  const list = spokenList();
  return [list.project, list.read, cutOf(list), list.earlier, new Date().toDateString(), spokenRows().map(({ line, name, place, heard }) => [lineKey(line), name, place, heard])];
}

function spokenView() {
  const list = spokenList();
  const rows = spokenRows();
  const first = nothingToWorkOn();
  const filter = projectFilter("spoken-project", list.project, (id) => { state.spokenProject = id; state.spoken = null; loadSpoken(); paintMain(false); });
  return h("main", { class: "page spoken-page" }, phoneBar({ title: "Spoken" }), h("div", { class: "narrow" },
    h("div", { class: "heading" }, h("h1", {}, "Spoken"), filter ? h("div", { class: "history-controls" }, filter) : null),
    first,
    first || !state.loaded ? null : [
      rows.length ? h("div", { class: "group", id: "spoken" }, rows.map(spokenRow))
        : !list.read ? h("div", { class: "empty-state muted loading", id: "loading-spoken", role: "status" }, "Loading")
        : cutOf(list) ? null : h("div", { class: "empty-state muted", id: "no-spoken" }, "No spoken lines"),
      cutOf(list) ? h("button", { class: "btn", id: "spoken-earlier", ...pressedLook(list.earlier), onClick: loadEarlier }, "Earlier") : null,
    ].filter(Boolean)));
}

/** A line: its agent, the words in full, where and when. The agent's button covers the row, under its time and speaker. */
function spokenRow({ line, card, name, place, heard }) {
  const open = () => openLine(line);
  return h("div", { class: "list-row spoken-row", "data-line": lineKey(line), "data-card": line.card_id, "data-name": name },
    h("button", { class: "spoken-open", onClick: open }, name),
    h("div", { class: "spoken-words" }, line.text),
    place ? h("div", { class: "muted spoken-place" }, place) : null,
    // It lies over the button for its tooltip, so a press on it is one on the row.
    h("time", { class: "muted spoken-when", datetime: new Date(line.created_at * 1000).toISOString(), "data-tip": fullTime(line.created_at), onClick: open }, saidAt(line.created_at)),
    heard ? h("button", {
      class: "orb-icon spoken-play", "data-action": "play", "aria-label": "Play",
      onClick: () => playAgain({ cardId: line.card_id, projectId: line.project_id, name: card ? agentLabel(card, true) : line.project_name, text: line.text, lang: line.lang || null }),
    }, icon("volume")) : null);
}

/** Opens a line where it was said: its room, answered there, or its conversation, with the line in the middle. */
async function openLine(line) {
  const at = roomOfLine({ cardId: line.card_id });
  if (at && rooms.list?.some((room) => room.id === at.room)) { answerInRoom(at.room, at.member); return; }
  await openCard(line.card_id);
  if (state.openCard !== line.card_id) return;
  const turn = openTurn;
  const place = () => state.detail.messages.findIndex((message) => message.id === line.id);
  // It may be before what is loaded, so earlier parts are read until it is there and can be drawn, or was passed.
  while (state.detail.earlier > 0 && place() < firstToDraw(state.detail) && (place() >= 0 || line.id < state.detail.messages[0].id)) {
    await loadPart({ last: LINE_PART, again: true });
    if (turn !== openTurn || state.openCard !== line.card_id) return;
    if (earlierError()) { showError(earlierError()); return; }
  }
  // It may be before what is drawn too. Then the conversation is drawn from a little before it on.
  const index = place();
  if (index < 0) return;
  if (index - 10 < hosts.from) showEarlier(index - 10);
  const list = hosts.messages;
  const node = hosts.nodes[index - hosts.from];
  const toMiddle = () => {
    const [said, frame] = [node.getBoundingClientRect(), list.getBoundingClientRect()];
    list.scrollTop += said.top - frame.top - (frame.height - said.height) / 2;
  };
  toMiddle();
  // In a tall window the few before it may be too short for it to get there.
  drawAhead();
  toMiddle();
}

// ---- terminal sessions ---------------------------------------------------------------
// Agent sessions started outside UniMatrix, such as in a terminal at the desk. They are in History and in their project's
// list of conversations. Opening one carries it on as a conversation like any other.

let sessionsAsking = null;

/** Reads them from every machine, which reads them from disk: one read at a time, and whoever asks meanwhile gets that one. */
function loadSessions() {
  sessionsAsking ??= (async () => {
    try {
      state.sessions = await api("GET", "/v1/sessions");
    } catch (error) {
      state.sessions ??= [];
      toast(error);
    } finally {
      sessionsAsking = null;
    }
    if (state.view === "history" && !state.openCard) paint();
  })();
  return sessionsAsking;
}

async function continueSession(session) {
  if (session.card_id) { await openCard(session.card_id); return; }
  if (state.busy) return;
  state.busy = true;
  let id;
  try {
    const made = await api("POST", `/v1/projects/${session.project_id}/sessions/${session.id}/continue`, { last: PART });
    // Carried on without an answer, as by a machine from before parts when it is very long, it is among those listed.
    if (!made?.card) await loadAll();
    id = made?.card?.id ?? state.cards.find((card) => card.session_id === session.id)?.id;
  } catch (error) {
    toast(error);
    return;
  } finally {
    state.busy = false;
  }
  if (!id) return;
  session.card_id = id;
  await openCard(id);
}

/** Opens the Card's session in a terminal on its machine. Replies wait until that window closes. */
function openTerminal(card) {
  return cardCall(async () => {
    takeDetail(await api("POST", `/v1/cards/${card.id}/terminal`, { last: PART }));
    paintDetail();
  });
}

// ---- alerts on a phone ---------------------------------------------------------------
// A machine seals a short note for the phone when a Card comes to need its user. The phone
// opens it and shows it, so the Task Hub and the push service never read it.

/** Whether alerts reach this phone, as its last registration said (`{ alerts, error }`, null until then), and when. */
const alerts = { state: null, at: 0, pending: null };
const ALERTS_RETRY_AFTER = 60000;

/** At launch, once there is a machine whose work could need the user. Then, since Android shows one
 *  prompt at a time, leave to reach machines on the same Wi-Fi. */
function askForAlerts() {
  if (!state.session?.mobile || state.pushAsked) return;
  state.pushAsked = true;
  registerAlerts().then(() => invoke("allow_nearby")).catch(() => {});
}

/**
 * Gives the Task Hub the phone's push token, and keeps what came of it for Settings. It runs at launch,
 * each time the App comes back and after a failure, so a token the Task Hub dropped comes back. `ask`,
 * from Turn on, asks Android again or opens the App's notification settings.
 */
function registerAlerts(ask = false) {
  if (!state.session?.mobile || !state.machines.length) return Promise.resolve();
  if (alerts.pending) return ask ? alerts.pending.then(() => registerAlerts(true)) : alerts.pending;
  alerts.pending = invoke("push_register", { ask })
    .catch((error) => ({ alerts: "unavailable", error: String(error) }))
    .then((answer) => {
      Object.assign(alerts, { state: answer, at: Date.now(), pending: null });
      if (state.view === "settings" && !state.openCard) paintMain(false);
    });
  return alerts.pending;
}

/** Tries again, now and then, while alerts do not reach this phone for a reason that may pass. */
function retryAlerts() {
  if (state.pushAsked && alerts.state?.error && Date.now() - alerts.at > ALERTS_RETRY_AFTER) registerAlerts();
}

/** Opens the Card of a notification the user tapped. */
async function openTappedCard() {
  if (!inside()) return;
  const opened = await invoke("push_opened").catch(() => null);
  if (!opened?.card) return;
  // An alert about a secret opens Decisions, where it is answered, or where its use is logged.
  if (opened.asking === "secret" || opened.asking === "used_secret") {
    navigate("decisions");
    if (opened.asking === "used_secret") showDecisionsTab("secrets");
    return;
  }
  // One about a question turns to its Director's newest decision, which this page may read only as the conversation opens.
  const newest = () => { if (opened.asking === "question") turnTo(waitingOn(cardNow(opened.card)).findLast((one) => one.ask.decision)); };
  newest();
  await openCard(opened.card).catch(toast);
  if (state.detail?.card.id !== opened.card) return;
  newest();
  paintDetail();
}

/** Pairs with the machine whose QR code a phone scanned: the long code in it names the machine's keys. */
async function pairWith(text) {
  const name = await invoke("pair_machine", { code: text });
  paired(name);
}

function paired(name) {
  pairing.error = "";
  toast(`Paired with ${name}`);
  invoke("session_info").then((session) => { state.session = session; }).catch(() => {});
  setTimeout(loadAll, 600);
}

// ---- pairing by camera -------------------------------------------------------------
// The camera runs behind the page, which turns see-through around a viewfinder.

const scanner = { active: false };

async function scanPairingCode() {
  const camera = window.__TAURI__.barcodeScanner;
  if (!camera || scanner.active) return;
  try {
    if ((await camera.checkPermissions()) !== "granted" && (await camera.requestPermissions()) !== "granted") {
      toast("Allow the camera for UniMatrix in the phone's settings, or type the code shown here.");
      return;
    }
    scanner.active = true;
    document.documentElement.classList.add("scanning");
    document.body.append(h("div", { class: "scanner", id: "scanner", role: "dialog", "aria-label": "Scan the QR code" },
      h("div", { class: "viewfinder", "aria-hidden": "true" }),
      h("button", { class: "scanner-cancel", id: "scan-cancel", onClick: () => stopScan() }, "Cancel")));
    const { content } = await camera.scan({ windowed: true, formats: ["QR_CODE"] });
    if (!scanner.active) return;
    navigator.vibrate?.(12);
    stopScan(false);
    await pairWith(content);
  } catch (error) {
    // Cancelling ends the scan with an error, which is not one to show.
    if (!scanner.active) return;
    stopScan(false);
    showPairError(error);
  }
}

function stopScan(cancel = true) {
  if (!scanner.active) return;
  scanner.active = false;
  document.documentElement.classList.remove("scanning");
  document.getElementById("scanner")?.remove();
  if (cancel) window.__TAURI__.barcodeScanner?.cancel().catch(() => {});
}

// ---- pairing with a short code -------------------------------------------------------
// This App shows a code; the user types it in a machine's Bridge Service. The native side waits for
// that machine through the Task Hub and directly, and says here how it went. A code works once,
// for five minutes, so a new one takes its place whenever it is used or runs out.

const pairing = { view: null, timer: 0, asking: false, error: "" };

/** Why the last code did not pair stays beside the code, until one pairs. */
function showPairError(error) {
  pairing.error = sentence(error);
  const node = document.getElementById("pair-error");
  if (node) showNotice(node, pairing.error);
}

/** Keeps a working code on screen while it is shown, and notices when it paired. */
function watchCode() {
  if (!pairing.timer) pairing.timer = setInterval(tickCode, 1000);
  tickCode();
}

async function tickCode() {
  if (!document.getElementById("pair-code")) {
    clearInterval(pairing.timer);
    pairing.timer = 0;
    return;
  }
  if (pairing.asking) return;
  pairing.asking = true;
  try {
    let view = await invoke("code_state");
    if (view?.state === "paired") paired(view.machine);
    if (view?.state === "failed") showPairError(view.error);
    if (!view || view.state !== "waiting") view = await invoke("show_code");
    // Waiting without the Task Hub, as while it cannot be reached, which changes where the code works.
    if (view?.state === "waiting" && view.error && view.error !== pairing.error) showPairError(view.error);
    pairing.view = view;
    paintCode();
  } catch (error) {
    showPairError(error);
  } finally {
    pairing.asking = false;
  }
}

function paintCode() {
  const node = document.getElementById("pair-code");
  if (node && pairing.view) node.textContent = pairing.view.code;
}

/**
 * Pairing a machine: the code this App shows, to type in the machine's Bridge Service, and on a
 * phone a QR code to scan from it instead. The same wherever pairing is the next step: in Settings,
 * and where work would be before any machine is paired.
 */
function pairingControls() {
  const code = h("div", {
    class: "pair-code selectable", id: "pair-code", role: "status", "aria-label": "Pairing code",
    "data-tip": "Type this in the Bridge Service, under People, or run unimatrix-bridge-server pair with it. It works once, for five minutes.",
  }, pairing.view?.code ?? "");
  const error = h("div", { class: "notice", id: "pair-error", hidden: !pairing.error }, pairing.error);
  const camera = Boolean(state.session?.mobile && window.__TAURI__.barcodeScanner);
  requestAnimationFrame(watchCode);
  return h("div", { class: "pairing-controls" },
    code,
    camera ? h("button", { class: "btn scan", id: "pair-scan", "data-tip": "Scan the owner QR code in the Bridge Service, under People", onClick: scanPairingCode }, "Scan QR code") : null,
    error);
}

function confirmRemoveMachine(machine) {
  confirmSheet({
    title: `Remove ${machine.name} from this App?`, confirm: "Remove", id: "confirm-remove-machine",
    tip: "This App stops reaching it, and it stops reaching this App. Its projects stay on it. Pairing again brings it back.",
    onConfirm: async () => {
      try {
        await api("DELETE", `/v1/machines/${machine.id}`);
        await loadAll();
      } catch (error) { toast(error); }
    },
  });
}

/** A new conversation: which agent it is with, and the first thing to say to it. */
// ---- talking to a project ----------------------------------------------------------
// A tap on a project opens its agent's conversation, ready to talk, as its terminal would be.
// A new conversation is made by the first thing said in it, so a tap and nothing more makes nothing.

const FRESH = "new:";
const isFresh = (id) => typeof id === "string" && id.startsWith(FRESH);
const LAST_IN_PROJECT = "unimatrix.last-in-project";
const starting = new Map();
// Whether each machine turns recordings into text, as its last conversation said.
const voiceOn = {};
// Whether each machine says agents' lines for the Apps, as its last conversation said.
const speaksOn = {};

function lastInProject(projectId) {
  try { return JSON.parse(localStorage.getItem(LAST_IN_PROJECT) || "{}")[projectId] ?? null; } catch { return null; }
}

function rememberInProject(card) {
  // A room's conversation is the room's, not the one a tap on the project's card opens, and neither is its Director's.
  if (card.room_id || isDirector(card) || isStartup(card)) return;
  setLastInProject(card.project_id, card.id);
  // One opened is on Home again, as its agent's tile.
  wake(card);
}

/** After Move to History the project's card holds a new conversation, until something newer happens in the project. */
function rememberFresh(projectId, since) {
  setLastInProject(projectId, { fresh: since });
}

function setLastInProject(projectId, value) {
  try {
    const all = JSON.parse(localStorage.getItem(LAST_IN_PROJECT) || "{}");
    all[projectId] = value;
    localStorage.setItem(LAST_IN_PROJECT, JSON.stringify(all));
  } catch {}
}

/**
 * The conversation a project's card shows and a tap on it opens: the one last open there, else the
 * one its agent is on, here or in a terminal, else the one lined up next, else the latest. Others of
 * the project at work are counted on its card. Null is a new conversation, as after Move to History.
 */
function conversationFor(project) {
  // Only one with the project's agent: one begun with another carries on when it is opened, and the card holds a new one.
  // One nothing has started in yet starts with the project's agent.
  const open = openOf(project.id).filter((card) => !isDirector(card)
    && (!card.harness || card.harness === project.harness))
    .sort((a, b) => b.updated_at - a.updated_at);
  const last = lastInProject(project.id);
  if (last?.fresh && !open.some((card) => card.updated_at > last.fresh)) return null;
  const live = liveFor(project).filter((item) => item.working).map((item) => item.card_id);
  return open.find((card) => card.id === last)
    ?? open.find((card) => WORKING.includes(card.stage) || live.includes(card.id))
    ?? open.find((card) => card.stage === "queued")
    ?? open[0] ?? null;
}

function openProject(projectId) {
  const project = state.projects.find((p) => p.id === projectId);
  if (!project) return;
  const card = conversationFor(project);
  if (card) openCard(card.id); else openFresh(project);
  // Its terminal sessions are read from disk, which takes a moment, so they are ready for its list.
  if (!state.sessions) loadSessions();
}

/** A conversation with a project's agent that nothing has been said in yet. */
function openFresh(project) {
  markSeen();
  openTurn++;
  if (!state.openCard) enterScreen();
  try { localStorage.setItem(VOICE_PROJECT, project.id); } catch {}
  if (state.phone) selectProject(`${FRESH}${project.id}`);
  state.openCard = `${FRESH}${project.id}`;
  // A new conversation again, with a draft of its own.
  madeFrom.delete(state.openCard);
  state.detail = {
    card: freshCard(project),
    messages: [],
    ...(project.machine_id in voiceOn ? { voice_messages: voiceOn[project.machine_id] } : {}),
    ...(project.machine_id in speaksOn ? { voice_speaks: speaksOn[project.machine_id] } : {}),
  };
  prepareNames();
  showConversation(state.openCard);
  if (!state.phone) document.getElementById("message")?.focus({ preventScroll: true });
}

/** Makes the conversation on screen, once something is said in it. Asked twice, it is made once. */
function startedCard(cardId) {
  if (!isFresh(cardId)) return Promise.resolve(cardId);
  if (!starting.has(cardId)) {
    const made = (async () => {
      const card = await api("POST", "/v1/cards", { project_id: cardId.slice(FRESH.length) });
      justMade.set(card.id, Date.now());
      // Words typed and pictures pasted meanwhile, or put back after a failed send, stay with the conversation it became.
      const typed = messageDrafts.get(cardId);
      messageDrafts.delete(cardId);
      madeFrom.set(cardId, card.id);
      if (typed) messageDrafts.set(card.id, typed);
      movePictures(cardId, card.id);
      const detail = await readCard(card.id);
      // Listed at once, so a tile on Home that started it finds it, and opens it next time.
      state.cards = [detail.card, ...state.cards.filter((candidate) => candidate.id !== card.id)];
      rememberInProject(detail.card);
      // Picked as the new conversation was, so the orb and the box go on talking to this agent.
      reselect(cardId, card.id);
      if (state.openCard === cardId) {
        state.openCard = card.id;
        takeDetail(detail);
        rememberInProject(detail.card);
        try { localStorage.setItem(LAST_CONVERSATION, card.id); } catch {}
      }
      return card.id;
    })();
    starting.set(cardId, made);
    made.finally(() => starting.delete(cardId)).catch(() => {});
  }
  return starting.get(cardId);
}

/** The project's conversations, newest first, to carry one on or start another. */
function openConversations(anchor, card) {
  const project = state.projects.find((p) => p.id === card.project_id);
  if (!project) return;
  const mine = state.cards.filter((candidate) => candidate.project_id === project.id).sort((a, b) => b.updated_at - a.updated_at);
  const open = mine.filter((candidate) => candidate.stage !== "history");
  const closed = mine.filter((candidate) => candidate.stage === "history").slice(0, 12);
  // Sessions started in a terminal that UniMatrix has not carried on yet.
  const terminals = (state.sessions ?? []).filter((session) => session.project_id === project.id && !session.card_id).slice(0, 12);
  const columns = (title, word, at) => [
    h("span", { class: "grow" }, title),
    h("span", { class: "menu-column" }, word),
    h("span", { class: "menu-column when" }, since(at)),
  ];
  const conversation = (candidate) => ({
    label: columns(candidate.title, stageWord(candidate), candidate.updated_at), selected: candidate.id === card.id,
    attributes: { "data-card": candidate.title }, onSelect: () => openCard(candidate.id),
  });
  // On a phone this menu is also the way to the agent's own sheet, which a desktop opens from its card.
  const aboutAgent = state.phone && !isFresh(card.id) && !card.room_id && card.stage !== "history" && !isStartup(card);
  const named = agentLabel(card) !== project.name;
  openMenu(anchor, [
    // Another agent in the project, beside those it has, as another terminal in its folder would be.
    { id: "new-conversation", label: "New agent", action: true, selected: isFresh(card.id), onSelect: () => (state.phone ? openFresh(project) : newAgent(project, { open: true })) },
    ...(isFresh(card.id) || card.room_id || card.stage === "history" || isDirector(card) || isStartup(card) ? [] : [{ id: "rename-agent", label: "Rename", action: true, onSelect: () => nameSheet(card) }]),
    ...(aboutAgent && named ? [{ id: "about-agent", label: `About ${agentLabel(card)}`, action: true, onSelect: () => openCardFacts(project, card) }] : []),
    // The project's sheet opens from here too: its facts, its voice and auto-approve. An agent that goes by its
    // project's name has the one sheet for both.
    { id: "about-project", label: `About ${project.name}`, action: true, onSelect: () => openCardFacts(project, aboutAgent && !named ? card : null) },
    // A phone has no room for the link a desktop's bar has, so it is here.
    ...(state.phone && whiteboardable(card) ? [{ id: "whiteboard-link", label: "Whiteboard", action: true, onSelect: () => openWhiteboard(card.id) }] : []),
    ...open.map(conversation),
    ...terminals.map((session) => ({
      label: columns(session.title, session.live ? "Live" : "Terminal", session.updated_at),
      attributes: { "data-session": session.id }, onSelect: () => continueSession(session),
    })),
    ...closed.map(conversation),
  ], { listbox: true, label: `${project.name} conversations`, wide: true });
  // Each machine reads its sessions from disk, which takes a moment, so they are there next time.
  loadSessions();
}

/**
 * The control that names the conversation on screen and opens the project's others. `bare` beside the title of the
 * board card it works on, which nearly always says the same: then it is its icon alone.
 */
function conversationPicker(card, bare) {
  const button = h("button", {
    class: `picker-button conversation-picker ${bare ? "bare" : ""}`, id: "conversations", "aria-haspopup": "listbox", "data-card-title": card.title,
    "aria-label": bare ? `Conversations, ${card.title}` : null, "data-tip": "This project's conversations", onClick: () => openConversations(button, card),
  }, bare ? null : h("span", { class: "truncate", id: "card-title" }, card.title), icon("chooser", 14));
  return button;
}

// ---- conversation ---------------------------------------------------------------
// One Project Agent, as in a terminal: what was said, its steps while it works, what it
// asks, and one box to say the next thing. What is said while it works reaches it after
// its current step. Nothing changes in the project until the user presses Proceed on its plan.

// Opening, closing or leaving a conversation stops neither a recording nor what the agents say:
// the recording still goes where it was meant to, and the voices carry on in turn.
// Which tap to open or close a conversation came last. Only its conversation opens, however the answers arrive.
let openTurn = 0;
// Presses made in any conversation so far. A conversation shown before its read is filled in by the read only
// if no press brought a newer copy meanwhile, even one made in the same second.
let presses = 0;

// The conversations last seen, by card, so one opens at once with what it said last, and is filled in when its
// machine answers. Only the newest part of each is kept.
const remembered = new Map();
const REMEMBERED = 20;

function rememberDetail(detail) {
  const id = detail?.card?.id;
  if (!id || detail.shown || isFresh(id) || !notOlder(detail.card, remembered.get(id)?.card)) return;
  remembered.delete(id);
  remembered.set(id, newestOf(detail));
  if (remembered.size > REMEMBERED) remembered.delete(remembered.keys().next().value);
}

/**
 * A conversation as this page knows it before its machine answers, or null when it knows nothing of it. The card
 * is the newer of the listed and the remembered one, so a Stop or a Proceed that has since gone never shows; the
 * lines are what was last seen. It is marked `shown`, so nothing in it is said aloud or noted again.
 */
function shownAtOnce(id) {
  const listed = state.cards.find((card) => card.id === id);
  const kept = remembered.get(id);
  if (!listed && !kept) return null;
  const card = !kept ? listed : !listed ? kept.card : notOlder(listed, kept.card) ? listed : kept.card;
  return {
    card, messages: kept?.messages ?? [], earlier: kept?.earlier, pictures_before: kept?.pictures_before, tasks: kept?.tasks ?? [], shown: true,
    ...(card.machine_id in voiceOn ? { voice_messages: voiceOn[card.machine_id] } : {}),
    ...(card.machine_id in speaksOn ? { voice_speaks: speaksOn[card.machine_id] } : {}),
  };
}

/** Puts a conversation on screen, as it opens. */
function showOpened(detail) {
  // A conversation opened from another replaces it, so Back still leads off it, and what that one said is read.
  if (!state.openCard) enterScreen();
  else if (state.openCard !== detail.card.id) markSeen();
  state.openCard = detail.card.id;
  state.detail = detail;
  // It opens at its end, also one that is on screen already, and an earlier part that could not be read is asked for again.
  hosts.place = null;
  if (early?.error) early = null;
  // The orb follows the agent last opened, however it was opened: Home rings it, and blue in the side menu is its.
  selectProject(keyOf(detail.card));
  rememberInProject(detail.card);
  try { localStorage.setItem(LAST_CONVERSATION, detail.card.id); } catch {}
  // The names of the agents on machines that speak are made while the user reads, so a first line does not wait for one.
  prepareNames();
  showConversation(keyOf(detail.card));
  // A phone's keyboard would cover the conversation, so it waits for a tap there.
  if (!state.phone) document.getElementById("message")?.focus({ preventScroll: true });
}

/**
 * Opens a conversation at once from what this page knows of it, and fills it in when its machine answers. One
 * it knows nothing of opens once its machine answers. `failed` shows why it could not be opened; `opening` runs
 * before it shows.
 */
async function openCard(id, { failed = toast, opening = null } = {}) {
  const turn = ++openTurn;
  const shown = shownAtOnce(id);
  if (shown) {
    opening?.();
    showOpened(shown);
  }
  const pressed = presses;
  let detail;
  try {
    detail = await readCard(id);
  } catch (error) {
    if (turn !== openTurn) return;
    if (!shown) failed(error);
    // What was last seen stays, with why it could not be read; a conversation with nothing in it yet goes.
    else if (shown.messages.length) showError(error);
    else { closeCard(); toast(error); }
    return;
  }
  if (turn !== openTurn) return;
  voiceOn[detail.card.machine_id] = Boolean(detail.voice_messages);
  speaksOn[detail.card.machine_id] = Boolean(detail.voice_speaks);
  if (!shown) {
    opening?.();
    showOpened(detail);
    return;
  }
  // Still the one open, and nothing newer came meanwhile: a press's own answer, or a read that set out later.
  if (state.openCard !== id) return;
  const held = state.detail?.card.id === id ? state.detail : null;
  if (held && !held.shown && (presses !== pressed || !notOlder(detail.card, held.card))) return;
  takeDetail(detail);
  if (document.querySelector(".detail")) paintDetail();
  if (state.panel && mainSignature() !== shell.mainSignature) paintMain(false);
}

/** `byBack` is true when Back closed it; a button that closes it also drops its history entry. */
function closeCard(byBack = false) {
  markSeen();
  openTurn++;
  try { localStorage.removeItem(LAST_CONVERSATION); } catch {}
  if (!byBack) leaveScreen();
  if (!byBack) shell.direction = "back";
  state.openCard = null;
  state.detail = null;
  if (state.panel) closePanel(); else render(true);
  loadAll();
}

// ---- the conversation beside Home -----------------------------------------------------
// On a desktop window wide enough, a conversation opened from Home slides in as a panel on the right, and Home stays
// alive beside it: its hub is laid out again in the room left, the orb shows what the conversation's agent does and
// records for it, and blue rings that agent's card. Anywhere else, and in a narrower window, the conversation takes the
// page as before.

// The least room Home's hub needs beside the panel to keep its orb large and a column of cards.
const PANEL_HUB_MIN = 480;
/** The panel's width in this window, as --panel-w in app.css: 44% of the window, from 540 to 760 px. */
const panelWidth = () => Math.round(Math.min(760, Math.max(540, innerWidth * 0.44)));

/** Whether Home's hub has its least room beside the panel, with the side menu as wide as it is now. */
const panelHasRoom = () => innerWidth - shell.sidebar.getBoundingClientRect().width - panelWidth() >= PANEL_HUB_MIN;

/** Whether a conversation opened now sits beside Home. */
function panelFits() {
  if (state.phone || state.view !== "home" || !shell.sidebar) return false;
  return panelHasRoom();
}

/** Whether the page under an open conversation is on screen: with none open, or beside the panel. */
const pageShown = () => !state.openCard || state.panel;

/** Shows the open conversation: in the panel beside Home where it fits, else as the page. `key` is its agent's. */
function showConversation(key) {
  if (!state.panel && !panelFits()) { render(true); return; }
  const opening = !state.panel;
  state.panel = true;
  // Blue is whom the user talks to: the conversation's agent.
  if (!selectedIds().includes(settledKey(key) ?? key) || selectedIds().length > 1) selectProject(key);
  shell.panel ??= h("section", { class: "panel", id: "panel", "aria-label": "Conversation" });
  if (!shell.panel.isConnected) shell.main.after(shell.panel);
  shell.panel.parentNode.classList.add("with-panel");
  shell.panel.classList.toggle("enter", opening && !lessMotion.matches);
  replace(shell.panel, ...detailView());
  paintSidebar();
  paintMain(false);
  takePlace();
}

/** Takes the panel away, and Home has its room back. `repaint` is false when the page is about to be made again. */
function closePanel(repaint = true) {
  state.panel = false;
  shell.panel?.parentNode?.classList.remove("with-panel");
  shell.panel?.remove();
  if (!repaint) return;
  paintSidebar();
  paintMain(false);
}

/** A window made too narrow for both, or a side menu made too wide, takes the conversation out of the panel onto the page. */
function leaveTightPanel() {
  if (!state.panel || !state.openCard || state.phone || panelHasRoom()) return;
  closePanel(false);
  render();
}
addEventListener("resize", () => {
  leaveTightPanel();
  // Its words take more lines in a narrower window, so a conversation read at its end is taken there again.
  if (hosts.messages?.isConnected && !hosts.place) hosts.messages.scrollTop = hosts.messages.scrollHeight;
});

const hosts = {};

function inlineMarkdown(text) {
  const parts = [];
  const pattern = /(`[^`]+`|\*\*[^*]+\*\*|\*[^*\s][^*]*\*|\[[^\]]+\]\([^)]+\))/g;
  let last = 0;
  let match;
  while ((match = pattern.exec(text))) {
    if (match.index > last) parts.push(text.slice(last, match.index));
    const token = match[0];
    if (token[0] === "`") parts.push(h("code", {}, token.slice(1, -1)));
    else if (token.startsWith("**")) parts.push(h("strong", {}, token.slice(2, -2)));
    else if (token[0] === "*") parts.push(h("em", {}, token.slice(1, -1)));
    else parts.push(token.slice(1, token.indexOf("]")));
    last = match.index + token.length;
  }
  if (last < text.length) parts.push(text.slice(last));
  return parts;
}

/** The cells of a table row, or null when the line is not one. */
function tableCells(line) {
  const row = (line ?? "").trim();
  if (!row.startsWith("|")) return null;
  return row.replace(/^\|/, "").replace(/\|$/, "").split(/(?<!\\)\|/).map((cell) => cell.trim().replace(/\\\|/g, "|"));
}

/** The line of dashes under a table's header. */
function isTableRule(line) {
  return tableCells(line)?.every((cell) => /^:?-+:?$/.test(cell)) ?? false;
}

/** A small Markdown subset, built from text nodes so nothing can inject markup. */
function markdown(text) {
  const blocks = [];
  let lists = []; // The lists being read, outermost first, each with its indent and latest item.
  let code = null;
  let rows = null; // The body of the table being read.
  const lines = text.split(/\r?\n/);
  for (const [index, line] of lines.entries()) {
    if (line.trim().startsWith("```")) {
      if (code) { blocks.push(h("pre", {}, code.join("\n"))); code = null; }
      else { code = []; lists = []; rows = null; }
      continue;
    }
    if (code) { code.push(line); continue; }

    const cells = tableCells(line);
    if (cells && rows) {
      if (!isTableRule(line)) rows.append(h("tr", {}, cells.map((cell) => h("td", {}, inlineMarkdown(cell)))));
      continue;
    }
    if (cells && isTableRule(lines[index + 1])) {
      rows = h("tbody");
      blocks.push(h("div", { class: "table-wrap" }, h("table", {},
        h("thead", {}, h("tr", {}, cells.map((cell) => h("th", {}, inlineMarkdown(cell))))), rows)));
      lists = [];
      continue;
    }
    rows = null;

    const item = line.match(/^(\s*)(?:[-*+]|(\d{1,3})[.)])\s+(.*)$/);
    if (item) {
      const indent = item[1].replace(/\t/g, "    ").length;
      const tag = item[2] ? "ol" : "ul";
      const ends = (list) => indent < list.indent || (indent === list.indent && list.node.localName !== tag);
      while (lists.length && ends(lists.at(-1))) lists.pop();
      let open = lists.at(-1);
      if (!open || indent > open.indent) {
        const node = h(tag, item[2] && item[2] !== "1" ? { start: item[2] } : {});
        if (open) open.last.append(node); else blocks.push(node);
        open = { indent, node, last: null };
        lists.push(open);
      }
      open.last = h("li", {}, inlineMarkdown(item[3]));
      open.node.append(open.last);
      continue;
    }
    // A blank line may sit between the items of one list.
    if (!line.trim()) continue;
    lists = [];
    const heading = line.match(/^#{1,6}\s+(.*)$/);
    blocks.push(heading ? h("h4", {}, inlineMarkdown(heading[1])) : h("p", {}, inlineMarkdown(line)));
  }
  if (code) blocks.push(h("pre", {}, code.join("\n")));
  return blocks;
}

/** Who said it, as the conversation names them: its agent's name, as its tile shows it. The user's own are the blue ones on the right. */
function speaker(message, card) {
  if (["project_agent", "said", "note", "image"].includes(message.role)) return agentName(card);
  if (message.role === "voice_agent") return "Voice Agent";
  // A room's post, by whoever wrote it.
  if (message.role === "post") return message.author || "Room";
  return null;
}

/**
 * The user's words as they said them. A session read back from an agent program's own file, as when one started in a
 * terminal is carried on, holds them as the agent got them, after "Robin said: ", which is left out for this App's name.
 */
function unnamed(message) {
  const name = state.session?.name;
  const lead = name ? `${name} said: ` : null;
  return lead && !message.author && message.text.startsWith(lead) ? message.text.slice(lead.length) : message.text;
}

/** The user's words without the note that they were spoken, or typed while listening, and whether they were spoken. */
function spoken(text) {
  const trimmed = text.trimEnd();
  if (trimmed.endsWith(TRANSCRIBED_NOTE)) return [trimmed.slice(0, -TRANSCRIBED_NOTE.length).trimEnd(), true];
  if (trimmed.endsWith(LISTENING_NOTE)) return [trimmed.slice(0, -LISTENING_NOTE.length).trimEnd(), false];
  // As an agent got it, read back from its own session file: "(Robin is listening.)".
  const named = trimmed.match(/\n\n\([^()\n]{1,60} is listening\.\)$/);
  if (named) return [trimmed.slice(0, named.index).trimEnd(), false];
  return [text, false];
}

const NOTE_TIP = { said: "Said aloud", note: "Noted by its machine" };

/** What an image message says of its image: its id, file name and caption. */
function imageOf(message) {
  try { return JSON.parse(message.text) ?? {}; } catch { return {}; }
}

/** An image in a conversation, with where and when it was shown, which Files keeps with it. */
function imageIn(card, message) {
  return { ...imageOf(message), card_id: card.id, project_name: targetOf(card).projectName, conversation: card.title, created_at: message.created_at };
}

/**
 * The number an agent's picture has on its conversation's whiteboard: as its machine numbered it, else by its place
 * among the conversation's pictures, as the machine numbers those shown before it kept whiteboards.
 */
function pictureNumber(card, message) {
  const image = imageOf(message);
  if (Number.isInteger(image.number)) return image.number;
  const { messages = [], pictures_before = 0 } = state.detail?.card.id === card.id ? state.detail : {};
  const at = messages.filter(showsPicture).indexOf(message);
  return at < 0 ? null : pictures_before + at + 1;
}

/** Whether a message is a picture its agent showed. One right after another is of one group with it, named once. */
const showsPicture = (message) => message?.role === "image" && !imageOf(message).whiteboard;

/**
 * An image an agent showed, as a tag: a press opens it. Where the conversation has a whiteboard the picture is on
 * it, and the tag is its number there, which opens the board on it, or the image itself once it was taken off. A board
 * the user sent is a tag on their side, and a picture they put in their message is there to be seen, under its words. A
 * file of theirs is a tag with its name.
 * The tag ends with `time`, when the image was shown.
 */
function imageTag(message, card, before = null, time = null) {
  const image = imageIn(card, message);
  if (image.file) return sentFile(image);
  const among = () => conversationPictures(state.detail.card);
  if (image.pasted) return pastedImage(image, () => state.openCard === card.id, among);
  if (card.whiteboard && image.whiteboard) {
    return h("div", { class: "message image you", "data-role": "image", role: "group", "aria-label": "You" },
      h("button", {
        class: "image-tag", "data-action": "open-snapshot", "data-image": image.id ?? "", "data-tip": "The whiteboard as it went with this message",
        "aria-label": "Open the whiteboard sent", onClick: () => openImage({ ...image, name: "Whiteboard" }, { among: among() }),
      }, h("span", { class: "pill image" }, "Whiteboard"), time));
  }
  const number = card.whiteboard && whiteboardable(card) ? pictureNumber(card, message) : null;
  if (number) {
    const who = speaker(message, card);
    const follows = showsPicture(before);
    return h("div", { class: `message image ${follows ? "follows" : ""}`, "data-role": "image", role: "group", "aria-label": who || "Image" },
      messageHead(follows ? null : who),
      h("button", {
        class: "image-tag", "data-action": "open-whiteboard", "data-image": image.id ?? "", "data-number": number, "data-tip": "On the whiteboard",
        "aria-label": `Picture ${number} on the whiteboard`, onClick: () => openWhiteboard(card.id, { focus: number, image }),
      }, h("span", { class: "pill number" }, String(number)), h("span", { class: "image-name truncate" }, image.caption || image.name || "Picture"), time));
  }
  const who = speaker(message, card);
  return h("div", { class: "message image", "data-role": "image", role: "group", "aria-label": who || "Image" },
    messageHead(who),
    h("button", {
      class: "image-tag", "data-action": "open-image", "data-image": image.id ?? "", "data-tip": image.caption || null,
      "aria-label": `Open image ${image.name ?? ""}`.trim(), onClick: () => openImage(image, { among: among() }),
    }, h("span", { class: "pill image" }, "Image"), h("span", { class: "image-name truncate" }, image.name || "Image"), time));
}

// Copies read in this run of the App, by image and copy, so a second look does not read it again, and those being
// read, so a thumbnail and a tap share one read. The native side keeps them on the device, checked against their hash.
const imagesSeen = new Map();
const imagesComing = new Map();
const IMAGE_TYPES = ["image/png", "image/jpeg", "image/gif", "image/webp"];

/**
 * A copy of an image, `thumb`, `display` or `original`, as a data URL, with whether it is the original itself.
 * It comes from this device if kept here, else from its machine. A read that failed is tried again next time.
 */
function imageSource(image, which = "display") {
  const key = `${image.id}:${which}`;
  if (imagesSeen.has(key)) return Promise.resolve(imagesSeen.get(key));
  if (!imagesComing.has(key)) {
    // One the user sent with a message is not told about, or this device would list it in Files.
    const about = image.pasted ? null : { project_name: image.project_name ?? "", conversation: image.conversation ?? "", name: image.name ?? "", caption: image.caption ?? "", created_at: image.created_at ?? 0 };
    const coming = invoke("file_get", { card: image.card_id, id: image.id, which, about, off: machineOffFor(image) }).then((found) => {
      if (!IMAGE_TYPES.includes(found?.media_type) || typeof found.data !== "string") throw "That image could not be shown.";
      const shown = { source: `data:${found.media_type};base64,${found.data}`, original: Boolean(found.original) };
      imagesSeen.set(key, shown);
      if (shown.original) imagesSeen.set(`${image.id}:original`, shown);
      return shown;
    }).finally(() => imagesComing.delete(key));
    imagesComing.set(key, coming);
  }
  return imagesComing.get(key);
}

/** The name of the machine that holds an image, when it is off: its copies then come from this device or not at all. */
function machineOffFor(image) {
  const card = state.cards.find((candidate) => candidate.id === image.card_id);
  const machine = state.machines.find((candidate) => candidate.id === card?.machine_id) ?? state.machines.find((candidate) => candidate.name === image.machine_name);
  return machine && !machine.online ? machine.name : null;
}

/**
 * Every picture of the open conversation, oldest first, each once: those its agent showed, by their numbers where it has a
 * whiteboard, those the user sent, and the whiteboards sent. Text files are none.
 */
function conversationPictures(card) {
  const { messages, earlier } = state.detail;
  const numbered = Boolean(card.whiteboard && whiteboardable(card));
  const loaded = messages.filter((message) => message.role === "image").map((message) => {
    const image = imageIn(card, message);
    if (image.whiteboard && !image.pasted) return { ...image, name: "Whiteboard" };
    return numbered ? { ...image, number: pictureNumber(card, message) } : image;
  });
  const ids = new Set(loaded.map((image) => image.id));
  // Those from before the first message loaded are as Files lists them, the newest first. It leaves out some conversations,
  // such as a room's: there they come with their part. One of the same second may be loaded already.
  const before = earlier > 0 ? (state.files ?? []).filter((file) => file.card_id === card.id && file.created_at <= messages[0].created_at && !ids.has(file.id)).reverse() : [];
  return [...new Map([...before, ...loaded.filter((image) => image.id && !image.file)].map((image) => [image.id, image])).values()];
}

// ---- the conversation's images, always in reach -----------------------------------------
// Every image of the open conversation as a thumbnail, oldest first: a narrow strip to the left of the
// conversation on a wide screen, one row above the box on a phone or a narrow window. The thumbnails are read
// newest first and two at a time, as the conversation opens, and a tap opens the display copy.

const THUMBS_AT_ONCE = 2;
const thumbsWaiting = [];
let thumbsComing = 0;

/** Paints the strip when the conversation's images change, and shows the newest when one arrives. */
function paintStrip(card) {
  // A conversation with a whiteboard has its pictures there, numbered.
  if (card.whiteboard && whiteboardable(card)) {
    hosts.stripKey = null;
    hosts.strip.hidden = true;
    return;
  }
  // A picture the user sent with a message is seen under it.
  const images = conversationPictures(card).filter((image) => !image.pasted);
  const key = images.map((image) => image.id).join(",");
  if (key === hosts.stripKey) return;
  hosts.stripKey = key;
  const { strip } = hosts;
  const fresh = images.filter((image) => !hosts.thumbs.has(image.id));
  const arrived = images.at(-1)?.id !== [...hosts.thumbs.keys()].at(-1);
  const fromEnd = state.phone ? strip.scrollWidth - strip.scrollLeft : strip.scrollHeight - strip.scrollTop;
  const thumbs = new Map(images.map((image) => [image.id, hosts.thumbs.get(image.id) ?? imageThumb(image, () => conversationPictures(state.detail.card))]));
  hosts.thumbs = thumbs;
  replace(strip, [...thumbs.values()]);
  strip.hidden = !images.length;
  // Earlier ones come in front, and leave those in view where they are.
  if (!arrived) { if (state.phone) strip.scrollLeft = strip.scrollWidth - fromEnd; else strip.scrollTop = strip.scrollHeight - fromEnd; }
  if (!fresh.length) return;
  // The newest is wanted first: read before the older ones, and scrolled to.
  waitForThumbs(fresh.reverse().map((image) => ({ image, thumb: thumbs.get(image.id), wanted: () => state.openCard === card.id })));
  if (arrived) requestAnimationFrame(() => { if (state.phone) strip.scrollLeft = strip.scrollWidth; else strip.scrollTop = strip.scrollHeight; });
}

/**
 * One image's thumbnail: a quiet placeholder until its picture comes, which a tap opens among those `among` gives then. One
 * that can be there twice goes without an `id`.
 */
function imageThumb(image, among, id = `image-thumb-${image.id}`) {
  const thumb = h("button", {
    class: "image-thumb loading", id, "data-action": "open-image", "data-image": image.id,
    "data-tip": image.caption || null, "aria-label": `Open image ${image.name ?? ""}`.trim(), onClick: () => openImage(image, { among: among() }),
  });
  if (imagesSeen.has(`${image.id}:thumb`)) showThumb(thumb, imagesSeen.get(`${image.id}:thumb`).source);
  return thumb;
}

/** Shows a thumbnail's picture, with its caption in the tooltip again after a failed read. */
function showThumb(thumb, source, image = null) {
  thumb.classList.remove("loading", "failed");
  if (image?.caption) thumb.dataset.tip = image.caption; else if (image) delete thumb.dataset.tip;
  replace(thumb, h("img", { src: source, alt: "", draggable: "false" }));
}

/** Queues thumbnails to read, first in front, unless this run has read them already. */
function waitForThumbs(wanted) {
  thumbsWaiting.unshift(...wanted.filter(({ image }) => !imagesSeen.has(`${image.id}:thumb`)));
  setTimeout(fetchThumbs);
}

/** Reads the thumbnails waiting, a few at a time, while they are still wanted. */
function fetchThumbs() {
  while (thumbsComing < THUMBS_AT_ONCE && thumbsWaiting.length) {
    const { image, thumb, wanted } = thumbsWaiting.shift();
    if (!wanted()) continue;
    thumbsComing += 1;
    imageSource(image, "thumb").then((shown) => showThumb(thumb, shown.source), (error) => {
      thumb.classList.remove("loading");
      thumb.classList.add("failed");
      thumb.dataset.tip = String(error);
      replace(thumb, h("span", { class: "thumb-failed" }, "Failed"));
    }).finally(() => {
      thumbsComing -= 1;
      fetchThumbs();
    });
  }
}
/** A CLI can have been updated since the failed turn. Keep the chosen model unless the owner changes it.
 * Restore the words for review instead of replaying a press or overwriting a newer draft. */
function codexRecovery(card, messages, project) {
  const last = messages.at(-1);
  if (last?.role !== "system" || !last.text.includes("model is not supported when using Codex with a ChatGPT account")
      || conversationHarness(card, project) !== "codex" || !ownsProject(card.project_id)
      || !["drafting", "your_turn"].includes(card.stage) || card.ask || inTerminal(card)) return null;
  const previous = messages.at(-2);
  const own = previous?.role === "reply" && (!previous.author || previous.author === state.session?.name);
  const edit = own && !state.detail.tasks?.length ? h("button", {
    class: "link-btn", id: "recover-message", onClick: () => {
      const field = conversationBox();
      if (!field || field.readOnly || field.dataset.card !== card.id) return;
      if (!field.value.trim()) {
        field.value = spoken(unnamed(previous))[0];
        field.dispatchEvent(new Event("input"));
      }
      field.focus();
    },
  }, "Edit message") : null;
  const model = h("button", { class: "link-btn", id: "recover-model", "aria-haspopup": "listbox",
    "data-tip": "Changes the Codex model for this App", onClick: async () => {
      await loadModels();
      if (!model.isConnected) return;
      const choices = modelsFor("codex");
      if (!choices.length) { toast("No Codex models available."); return; }
      openMenu(model, choices.map((choice) => ({
        label: choice.label, selected: choice.id === chosenModel("codex"), onSelect: () => chooseModel("codex", choice.id),
      })), { listbox: true, label: "Codex model" });
    } }, "Codex model");
  return h("div", { class: "row recovery" }, edit, model);
}

/**
 * When a message came, in this device's time: the time today, Yesterday and the time, the weekday and time within the
 * last week, and the date and time before that.
 */
function saidAt(at, now = new Date()) {
  const date = new Date(at * 1000);
  const time = date.toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });
  const midnight = (day) => new Date(day.getFullYear(), day.getMonth(), day.getDate()).getTime();
  const days = Math.round((midnight(now) - midnight(date)) / 86400000);
  if (days <= 0) return time;
  if (days === 1) return `Yesterday ${time}`;
  if (days < 7) return `${date.toLocaleDateString([], { weekday: "long" })} ${time}`;
  const year = date.getFullYear() === now.getFullYear() ? undefined : "numeric";
  return `${date.toLocaleDateString([], { day: "numeric", month: "short", year })} ${time}`;
}

/** A message's whole date and time, for the tooltip of its time. */
const fullTime = (at) => new Date(at * 1000).toLocaleString([], { dateStyle: "full", timeStyle: "short" });

/** When a message came, as it stands on the message. The whole date and time is its tooltip, never the message's. */
function messageTime(at) {
  return h("time", { class: "message-at", "data-at": String(at), datetime: new Date(at * 1000).toISOString(), "data-tip": fullTime(at) }, saidAt(at));
}

/** The line over a message: who wrote it and when it came, or the one of them there is. */
function messageHead(who, time = null) {
  return who || time ? h("div", { class: "message-head" }, who ? h("div", { class: "who" }, who) : null, time) : null;
}

/**
 * The messages read in together from a session that began outside UniMatrix, such as in a terminal: they all carry the
 * second they were read in, not when they were said, so their times would mislead. A run that shares one second and
 * holds both the user's words and the agent's is such a read.
 */
function readInTogether(messages) {
  const read = new Set();
  for (let start = 0, end = 1; start < messages.length; start = end, end = start + 1) {
    while (end < messages.length && messages[end].created_at === messages[start].created_at) end++;
    const run = messages.slice(start, end);
    if (wasReadIn(run)) run.forEach((message) => read.add(message));
  }
  return read;
}

/** Whether messages that share one second are such a read. */
const wasReadIn = (run) => run.some((message) => message.role === "reply") && run.some((message) => message.role === "project_agent");

// What each message on screen was drawn from, so that it stays while none of it changes.
const messageKeys = new WeakMap();

/** Everything a message is drawn from but its time and what it shares with every other in its conversation. */
function messageKey(message, card, before) {
  const { role, queued, text, author, cut } = message;
  // A picture is opened as its conversation's, and may go by its number on the whiteboard.
  const picture = role === "image" ? [card.title, targetOf(card).projectName, Boolean(card.whiteboard), whiteboardable(card) ? pictureNumber(card, message) : null, showsPicture(before)] : null;
  return [role, Boolean(queued), text.length, fingerprint(text), Boolean(cut), author, isPlanMessage(card, message), before?.role, before?.author, picture];
}

/**
 * A conversation's messages from the one at `from` on, each with when it came on it and in `data-at`, plan lines and
 * pictures too. Those read in together show no time, and neither does what is still on its way. `shown` is what is on
 * screen: a message in it that has not changed stays the node it is, with what is selected or open in it. The times change
 * with the day. The first is worked out from the one before it too, so it stays as it is when that one is drawn.
 */
function timedMessages(messages, card, shown = [], from = 0) {
  const kept = new Map();
  for (const node of shown) {
    const key = messageKeys.get(node);
    // A picture that could not be read is tried again.
    if (!key || node.querySelector(".image-thumb.failed")) continue;
    if (kept.has(key)) kept.get(key).push(node); else kept.set(key, [node]);
  }
  const readIn = readInTogether(messages);
  const shared = [card.id, agentName(card), state.session?.name, new Date().toDateString()];
  const drawn = messages.slice(from).map((message, index) => {
    const at = message.created_at;
    const before = messages[from + index - 1];
    const timed = Number.isFinite(at) && at > 0 && !readIn.has(message);
    return { message, at, before, timed, key: JSON.stringify([...shared, at, timed, ...messageKey(message, card, before)]) };
  });
  // From the newest back: of two that are alike the later one was on screen, when the other is an earlier one just drawn.
  for (const one of [...drawn].reverse()) one.same = kept.get(one.key)?.pop();
  return drawn.map(({ message, at, before, timed, key, same }) => {
    if (same) return same;
    const view = messageView(message, card, before, timed ? messageTime(at) : null);
    if (Number.isFinite(at)) view.dataset.at = String(at);
    messageKeys.set(view, key);
    return view;
  });
}

/** Gives a conversation these children in this order. Only those not in their place are put there, so what is selected in the others stays selected. */
function fillMessages(list, nodes) {
  const wanted = new Set(nodes);
  for (const child of [...list.children]) if (!wanted.has(child)) child.remove();
  let at = list.firstElementChild;
  for (const node of nodes) {
    if (node === at) at = at.nextElementSibling;
    else list.insertBefore(node, at);
  }
}

// A conversation comes in parts. `state.detail` holds its newest messages, and earlier ones as the reader gets near them,
// and says how many come before those (`earlier`) and how many pictures (`pictures_before`). A machine from before parts,
// and the demo, send all of it and say neither.
//
// Of the messages loaded it is drawn from `hosts.from` on, the place of the first one on the page among them. It opens with
// its newest. Earlier ones are drawn before the reader gets to them, and go again once the reader is back at the end
// with many drawn. With all of a long one on the page, every step and every message would lay out all of them again
// (measured 541 ms a step with 10,000 on a desktop, 8 to 11 ms with the newest 60).
const NEWEST = 40;
const EARLIER = 30;
// How many screens of messages are kept drawn above the reader.
const SCREENS_AHEAD = 2;
// The early part goes when there are more messages and more screens above than these. With only one of the two, it would go
// and come back by turns in a tall window.
const MOST_DRAWN = 100;
const MOST_SCREENS = 8;
// How many messages a read of a conversation, or a press in one, asks for. The newest part can hold more, back to the first
// one queued. A line said long ago is looked for in larger parts, as large as a machine sends them.
const PART = 100;
const LINE_PART = 1000;
// With fewer than this loaded before those drawn, the part before them is asked for, once a reader further up has fewer
// screens than these above. A part of large messages holds few of them, so their number alone would never be enough.
const LOADED_AHEAD = 60;
const LOADED_SCREENS = 8;
// How long after one could not be read a scroll asks for it again.
const EARLIER_AGAIN_AFTER = 1000;

/** Reads a conversation's newest part, or with `before` the part just before that message. */
const readCard = (id, asked = {}) => api("GET", `/v1/cards/${id}`, { last: PART, ...asked });

/**
 * The first message loaded that can be drawn. While earlier ones aren't loaded, the very first can't: it is drawn after the
 * one before it, so it would be made again once that comes, and the reader's place would jump. Nor can those that share
 * its second, as they show their times by who else wrote in it (`readInTogether`), unless that is settled. With nothing
 * else loaded they are drawn all the same.
 */
function firstToDraw({ messages, earlier }) {
  if (!earlier) return 0;
  const other = messages.findIndex((message) => message.created_at !== messages[0].created_at);
  const alike = other < 0 ? messages.length : other;
  const first = wasReadIn(messages.slice(0, alike)) ? 1 : alike;
  return first < messages.length ? first : 0;
}

const newestFrom = (detail) => Math.max(firstToDraw(detail), detail.messages.length - NEWEST);

/** A conversation with only its newest part loaded. One that came whole stays whole. */
function newestOf(detail) {
  const gone = Number.isInteger(detail.earlier) ? detail.messages.slice(0, -PART) : [];
  if (!gone.length) return detail;
  return { ...detail, messages: detail.messages.slice(gone.length), earlier: detail.earlier + gone.length, pictures_before: (detail.pictures_before ?? 0) + gone.filter(showsPicture).length };
}

/** Draws only the newest messages, and lets go of the parts loaded before them. */
function putEarlyAway() {
  state.detail = newestOf(state.detail);
  hosts.from = newestFrom(state.detail);
}

/** Holds the open conversation as it is now, with as many messages before those drawn as it has. */
function holdDetail(detail) {
  const held = state.detail?.card.id === detail.card.id ? state.detail : null;
  const first = held?.messages[hosts.from]?.id;
  // Messages without an id come whole, so nothing moves. Where the first one drawn is gone, the newest are drawn.
  const at = !held ? -1 : first === undefined ? hosts.from : detail.messages.findIndex((message) => message.id === first);
  const from = at < 0 ? detail.messages.length : at;
  hosts.known += from - hosts.from;
  hosts.from = from;
  state.detail = detail;
}

/**
 * A conversation's newest part joined to the messages held from before it, or null when some between them are missing. A
 * part reaches back to the first message still queued, so none before it is.
 */
function joinParts(held, answer) {
  // All of it, or nothing held from before it.
  const before = answer.earlier ? held.messages.filter((message) => message.id < answer.messages[0]?.id) : [];
  if (!before.length) return answer;
  const { earlier = 0, pictures_before = 0 } = held;
  if (earlier + before.length !== answer.earlier) return null;
  return { ...answer, messages: [...before.map((message) => (message.queued ? { ...message, queued: false } : message)), ...answer.messages], earlier, pictures_before };
}

/** A conversation with the part before it in front. A machine from before parts answers with all of it instead. */
function inFront(part, detail) {
  const before = part.messages.filter((message) => message.id < detail.messages[0].id);
  return { ...detail, messages: [...before, ...detail.messages], earlier: before.length ? part.earlier ?? 0 : 0, pictures_before: before.length ? part.pictures_before ?? 0 : 0 };
}

/**
 * Whether an answer was read before what is held of its conversation. No message is ever taken out of one, and each new one
 * has a higher id, so an answer that ends earlier is older. `notOlder` can't tell within a second.
 */
const endsBefore = (answer, held) => (answer.messages.at(-1)?.id ?? 0) < held.messages.at(-1)?.id;

/**
 * Takes in what a machine answered of the open conversation, to a read or a press: its newest part, or all of it. What the
 * page has loaded before that stays. An answer without a conversation leaves it as it is: the press went through. So does
 * one that arrives after a newer one.
 */
function takeDetail(answer) {
  if (!answer?.card) return;
  const { id } = answer.card;
  const held = state.detail?.card.id === id ? state.detail : null;
  if (held && endsBefore(answer, gap?.id === id ? gap.detail : held)) return;
  const joined = held ? joinParts(held, answer) : answer;
  if (joined || atEnd()) {
    if (gap?.id === id) gap = null;
    holdDetail(joined ?? answer);
    return;
  }
  // More came than a part holds while the reader is further up. Those in view stay until the ones between are there.
  hearSaid(answer);
  noteSaid(answer);
  holdDetail({ ...answer, messages: held.messages, earlier: held.earlier, pictures_before: held.pictures_before });
  fillGap(answer);
}

// The newest part of the open conversation (`detail`) while the messages between it and those held are read.
let gap = null;

/** Reads what is missing between the messages held and the newest part, back from there, and joins them. */
async function fillGap(answer) {
  const { id } = answer.card;
  if (gap?.id === id) { gap.detail = joinParts(gap.detail, answer) ?? answer; return; }
  const own = gap = { id, detail: answer };
  try {
    while (gap === own && state.detail?.card.id === id) {
      const held = state.detail;
      const joined = joinParts(held, own.detail) ?? (atEnd() ? own.detail : null);
      if (joined) {
        gap = null;
        holdDetail(joined);
        repaintOpen(id);
        return;
      }
      const first = own.detail.messages[0].id;
      const missing = own.detail.earlier - (held.earlier ?? 0) - held.messages.filter((message) => message.id < first).length;
      const part = await readCard(id, { last: Math.min(LINE_PART, Math.max(PART, missing)), before: first });
      if (own.detail.messages[0].id === first) own.detail = inFront(part, own.detail);
    }
  } catch {
    // The conversation's next read tries again.
  } finally {
    if (gap === own) gap = null;
  }
}

// The read of the part before the open conversation's first message loaded, by both (`key`): under way (`coming`), or why
// it failed (`error`) and when.
let early = null;
const partKey = () => `${state.detail.card.id}\n${state.detail.messages[0]?.id}`;
/** Why the part before those loaded could not be read, until it is asked for again. */
const earlierError = () => (state.detail && early?.key === partKey() ? early.error : "");

/** Says at the top of those drawn that the ones before them are on their way, or why they are not. */
function sayEarlier() {
  const error = earlierError();
  const words = error ? sentence(error) : "Loading earlier messages";
  if (hosts.earlier.textContent !== words) hosts.earlier.textContent = words;
  hosts.earlier.classList.toggle("failed", Boolean(error));
}

/**
 * Reads the part before those loaded and puts it in front, one read at a time. One that failed is only asked for `again` on
 * a scroll or for a line. The answer is dropped when another conversation is open by then, or begins elsewhere.
 */
function loadPart({ last = PART, again = false } = {}) {
  const key = partKey();
  if (early?.key === key && (early.coming || !again || Date.now() - early.at < EARLIER_AGAIN_AFTER)) return early.coming;
  const own = early = { key, coming: null, error: "", at: 0 };
  own.coming = readCard(state.detail.card.id, { last, before: state.detail.messages[0].id }).then((part) => {
    if (early !== own) return;
    early = null;
    if (!state.detail || partKey() !== key) return;
    holdDetail(inFront(part, state.detail));
    // Where the line saying so stands, it goes as some are drawn above, so what is under it stays where it is.
    showEarlier(hosts.earlier.isConnected ? hosts.from - EARLIER : hosts.from);
    paintStrip(state.detail.card);
    drawAhead();
  }, (error) => {
    Object.assign(own, { coming: null, error: String(error), at: Date.now() });
    sayEarlier();
  });
  sayEarlier();
  return own.coming;
}

/** Draws the open conversation's messages from `hosts.from` on, and what follows them, if any of it changed. */
function drawMessages() {
  const { card, messages, earlier = 0 } = state.detail;
  const list = hosts.messages;
  // What the user sent that its machine has not taken yet follows the conversation, grey.
  const sending = outbox.get(card.id) ?? [];
  // Any change to a message drawn is looked for in all of those, so the conversation never shows text that has been
  // replaced. The ones before them stay as they are: only whether one is queued changes, and those are at the end. A new
  // day is a change too, since today's times become yesterday's.
  const signature = `${new Date().toDateString()}:${card.stage}:${inTerminal(card)}:${earlier}:${hosts.from}:${messages.length}:${fingerprint(messages.slice(hosts.from).map((message) => `${message.role}\n${message.queued}\n${message.text}`).join("\n\n"))}:${(plans[card.id]?.seen ?? []).join(",")}:${sending.map((message) => `${message.id} ${message.pictures.filter((picture) => picture.url).length}`).join(",")}`;
  if (signature === hosts.signature) return;
  hosts.signature = signature;
  const project = state.projects.find((p) => p.id === card.project_id);
  // How many there are before the first one drawn, for tests and agents to read.
  list.dataset.earlier = String(earlier + hosts.from);
  hosts.nodes = timedMessages(messages, card, hosts.nodes, hosts.from);
  // With none left to draw above them, a reader who gets to the top sees that more are coming.
  const more = earlier > 0 && hosts.from <= firstToDraw(state.detail);
  if (more) sayEarlier();
  fillMessages(list, [more ? hosts.earlier : null, ...hosts.nodes, sending.length ? null : codexRecovery(card, messages, project),
    ...sending.flatMap((message) => sendingView(message, card)), hosts.live].filter(Boolean));
}

/** Whether the reader is at the end of the open conversation. One that is not on screen is read at its end. */
const atEnd = () => hosts.messages.scrollTop + hosts.messages.clientHeight >= hosts.messages.scrollHeight - 60;

/** The place among those drawn of the first message in view, or of the last one where all are above. */
function firstInView() {
  const { top } = hosts.messages.getBoundingClientRect();
  let [low, high] = [0, hosts.nodes.length - 1];
  while (low < high) {
    const middle = (low + high) >> 1;
    if (hosts.nodes[middle].getBoundingClientRect().bottom > top) high = middle; else low = middle + 1;
  }
  return low;
}

/** Draws the conversation from an earlier message on. What the reader has in view stays where it is on screen. */
function showEarlier(from) {
  const at = firstInView();
  const was = hosts.nodes[at]?.getBoundingClientRect().top;
  const before = hosts.from;
  hosts.from = Math.max(firstToDraw(state.detail), from);
  drawMessages();
  // Measured only now, as the browser may have held the place in part by itself.
  const first = hosts.nodes[at + before - hosts.from];
  if (first) hosts.messages.scrollTop += first.getBoundingClientRect().top - was;
}

/**
 * Draws earlier messages until enough are above the reader, or none are left, and asks for the part before those loaded
 * while few are and the reader gets near them. At the end, with enough drawn, it isn't asked for yet. A list that is not on
 * screen has no height yet.
 */
function drawAhead(scrolled = false) {
  const list = hosts.messages;
  if (!state.detail || !list.clientHeight) return;
  const near = () => list.scrollTop < SCREENS_AHEAD * list.clientHeight;
  while (hosts.from > firstToDraw(state.detail) && near()) showEarlier(hosts.from - EARLIER);
  const few = hosts.from < LOADED_AHEAD || hosts.from <= firstToDraw(state.detail);
  const screens = atEnd() ? SCREENS_AHEAD : LOADED_SCREENS;
  if (state.detail.earlier > 0 && few && list.scrollTop < screens * list.clientHeight) loadPart({ again: scrolled });
}

/**
 * Notes where the reader is as the conversation is scrolled, for when it is made again: `hosts.place` is the first message
 * in view, by its place among all of the conversation's (`nth`), and where it stands, or null at the end. Then it may be off
 * the page already, or laid out anew in a narrower window, so it can't be measured any more.
 */
function notePlace() {
  const list = hosts.messages;
  if (!state.detail || !list.clientHeight) return;
  const at = firstInView();
  const node = hosts.nodes[at];
  if (!node || atEnd()) { hosts.place = null; return; }
  const { top, height } = node.getBoundingClientRect();
  hosts.place = { card: state.detail.card.id, nth: (state.detail.earlier ?? 0) + hosts.from + at, top: top - list.getBoundingClientRect().top, height };
}

/**
 * Puts a conversation just made on the page where its reader was: at its end, as one that opens, or with the same message
 * in view. A message is taller in a narrower place, so one that began above the view keeps the same share of it there.
 */
function takePlace() {
  const list = hosts.messages;
  const { nth, top, height } = hosts.place ?? {};
  const node = hosts.nodes[nth - (state.detail.earlier ?? 0) - hosts.from];
  const put = () => {
    if (!node) { list.scrollTop = list.scrollHeight; return; }
    const box = node.getBoundingClientRect();
    list.scrollTop += box.top - list.getBoundingClientRect().top - (top < 0 ? (top * box.height) / height : top);
  };
  put();
  // Those drawn above it may be too few for it to get there.
  drawAhead();
  put();
}

/** A message as the conversation shows it, with `time`, when it came, if that is known. */
function messageView(message, card, before = null, time = null) {
  if (message.role === "image") return imageTag(message, card, before, time);
  if (isPlanMessage(card, message)) {
    return h("button", { class: "message plan-line", "data-role": "plan", "aria-label": "Plan", onClick: () => showPlan(cardNow(card.id) ?? card, message.text) },
      h("span", { class: "pill plan" }, "Plan"), h("span", { class: "plan-line-text truncate" }, planGist(message.text)[0] ?? ""), time);
  }
  const mine = ["reply", "you", "consult"].includes(message.role);
  const [text, wasSpoken] = mine ? spoken(unnamed(message)) : [message.text, false];
  // Words from another person's App are named, as several people can talk in one conversation.
  const by = mine && message.author && message.author !== (state.session?.name || "") ? message.author : null;
  // A phone's conversation reads as a document, so the user's words are named too.
  const who = by ?? speaker(message, card) ?? (mine && state.phone ? "You" : null);
  return h("div", {
    class: `message ${mine ? "you" : message.role} ${by ? "other" : ""} ${message.queued ? "queued" : ""}`, "data-role": message.role, role: "group",
    "data-author": mine ? message.author || null : null,
    "aria-label": mine ? by ?? "You" : who || "Update", "data-tip": wasSpoken ? "Transcribed from speech" : null,
  },
    messageHead(who, time),
    ["project_agent", "post"].includes(message.role) ? h("div", { class: "body md" }, markdown(text)) : h("div", { class: "body", "data-tip": NOTE_TIP[message.role] ?? null }, text),
    message.cut ? h("div", { class: "cut-tag" }, "The rest is too long to show here.") : null,
    message.queued ? h("div", { class: "queued-tag", "data-tip": "It reaches the agent after its current step" }, "Queued") : null);
}

/** A message on its way to the conversation's machine, with its pictures: the user's, grey until the machine has it. */
function sendingView(message, card) {
  const view = messageView({ role: "reply", text: message.text, queued: false }, card);
  view.classList.add("sending");
  view.setAttribute("aria-busy", "true");
  view.dataset.sending = "";
  return [view, ...sendingPictures(message.pictures)];
}

function detailView() {
  // Made again while it is open, such as in a window made too narrow for the panel, it keeps the reader's place (takePlace).
  const { card, messages, earlier = 0 } = state.detail;
  const at = hosts.place?.card === card.id ? hosts.place.nth - earlier : -1;
  if (!messages[at]) hosts.place = null;
  hosts.phoneBar = h("div");
  hosts.bar = h("div", { class: "detail-head" });
  hosts.messages = h("div", { class: "messages", id: "messages", onScroll: () => { notePlace(); drawAhead(true); } });
  hosts.earlier = h("div", { class: "earlier-messages", id: "earlier-messages", role: "status" });
  hosts.composer = h("div", { class: "composer" });
  // What went wrong with the last thing pressed in this conversation. It stays until the next try.
  hosts.notice = h("div", { class: "notice card-notice", id: "card-error", role: "alert", hidden: true });
  // The conversation's images, out of the messages' scroll and the box's repaints, so it stays in reach.
  hosts.strip = h("div", { class: "image-strip", id: "image-strip", role: "group", "aria-label": "Images", hidden: true });
  Object.assign(hosts, { from: 0, known: 0, nodes: [], signature: "", composerKey: null, headKey: null, live: null, stripKey: "", thumbs: new Map() });
  if (hosts.place) Object.assign(hosts, { from: Math.min(at, newestFrom(state.detail)), known: messages.length });
  // The orb is the frame's: a phone's in its cradle in the tab bar, a desktop's in the bar along the foot of the window,
  // whose box is the conversation's own.
  hosts.detail = h("div", { class: "detail" }, h("section", { class: "conversation" }, hosts.messages, hosts.strip, state.phone ? null : hosts.composer));
  hosts.body = h("div", { class: "card-body" }, hosts.detail, state.phone ? hosts.composer : null);
  paintDetail();
  return state.phone ? [hosts.phoneBar, hosts.notice, hosts.body] : [hosts.bar, hosts.notice, hosts.body];
}

// ---- the orb ---------------------------------------------------------------------
// One orb, in the App's frame wherever the user is: in the bar along the foot of a desktop window, or in a
// phone's tab bar. It talks to the open conversation, else the agents picked last. Nothing an agent does
// moves it. Tap to talk, tap to send. Its name, state, colour and buttons are about whoever gets the next words.
// What the agents say aloud plays in turn, each introduced by its name when the speaker changes. The line of an agent
// the orb doesn't talk to shows away from it, at the top of the window (`paintOtherVoice`).

const ORB_WORDS = { offline: "Offline", ready: "Ready", listening: "Listening", sending: "Sending", thinking: "Thinking", working: "Working", speaking: "Speaking", yours: "Your turn" };

/**
 * The orb, whom it talks to, and its line: what the orb does, then Cancel, and Skip or Again, which plays the last line
 * again; a project's own last line is replayed from its sheet. What the agent starts doing rises out of it.
 */
function makeOrb() {
  const canvas = h("canvas", { class: "orb-canvas", "aria-hidden": "true" });
  const ui = {};
  ui.orb = new Orb(canvas, () => (recording.active ? recordingLevel() : speechLevel()));
  ui.tags = h("div", { class: "orb-tags", "aria-hidden": "true" });
  ui.button = h("button", { class: "orb-button", id: "dock-orb", onClick: pressOrb }, canvas, ui.tags);
  ui.targets = h("div", { class: "targets", id: "targets", "aria-label": "Talking to" });
  ui.label = h("span", { class: "orb-state", id: "dock-state", role: "status" });
  ui.cancel = h("button", { class: "orb-icon orb-cancel", id: "dock-cancel", hidden: true, "aria-label": "Cancel", "data-tip": "Throws this recording away", onClick: cancelRecording }, icon("close", 16));
  ui.skip = h("button", { class: "orb-icon orb-skip", id: "dock-skip", hidden: true, "aria-label": "Skip", "data-tip": "Ends this line. The next one plays.", onClick: skipLine }, icon("skip", 16));
  ui.again = h("button", { class: "orb-icon orb-again", id: "dock-again", hidden: true, "aria-label": "Again", "data-tip": "Plays the last line again", onClick: () => againLine() }, icon("volume", 16));
  ui.orb.start();
  ui.root = h("div", { class: "voice-dock", id: "voice-dock" },
    ui.button,
    h("div", { class: "orb-caption" }, ui.targets, h("div", { class: "orb-line" }, ui.label, ui.cancel, ui.skip, ui.again)));
  return ui;
}

const orbs = { dock: null };

/** The frame's orb, made once and moved with the frame. */
function voiceDock() {
  orbs.dock ??= makeOrb();
  orbs.dock.orb.start();
  return orbs.dock.root;
}

/** The orb, while it is on screen. */
function currentOrb() {
  for (const ui of [orbs.dock]) if (ui?.root.isConnected) return ui;
  return null;
}

// The project the orb talks to while nobody was ever picked on this device: the one a new conversation was last opened in.
const VOICE_PROJECT = "unimatrix.voice-project";
function voiceProject() {
  let id = null;
  try { id = localStorage.getItem(VOICE_PROJECT); } catch {}
  return state.projects.find((p) => p.id === id) ?? state.projects.find((p) => projectOnline(p)) ?? state.projects[0] ?? null;
}

/** The conversation whose state the orb shows: the open one, else the first picked. */
const voiceCard = () => voiceTargets()[0] ?? null;

/**
 * Whom the words being recorded, or on their way as text, are for: their `names` and conversations as the recording
 * began with, or the `room`. Null while there are none.
 */
function wordsTo() {
  if (!recording.active && !dictation.cardId && !dictation.room) return null;
  const room = recording.active ? recording.room : dictation.room;
  return { names: recording.names, room, cards: room ? [] : recording.targets };
}

/** Whether the orb talks into the room on screen. Words recorded before for someone else still go to them. */
function orbInRoom() {
  const words = wordsTo();
  return inRoom() && (!words || words.room === rooms.openId);
}

/** The room a line was said in, and the member that said it, or null for one said in an agent's own conversation. */
function roomOfLine(line) {
  const card = state.cards.find((candidate) => candidate.id === line.cardId);
  return card?.room_id ? { room: card.room_id, member: `${card.machine_id}/${card.project_id}` } : null;
}

/** Whether a line is from someone the orb talks to: a conversation, or in a room a member picked there. A voice tried in a sheet is nobody's. */
function fromTarget(line) {
  if (!line || line.sample) return false;
  const words = wordsTo();
  const room = words ? words.room : inRoom() ? rooms.openId : null;
  if (room) {
    const at = roomOfLine(line);
    return at?.room === room && roomPicks(room).includes(at.member);
  }
  return Boolean(line.cardId) && (words?.cards ?? voiceTargets().map((card) => card.id)).includes(line.cardId);
}

/** Whether the voice playing is that of someone the orb talks to. */
const targetSpeaks = () => speaking() && fromTarget(speech.said);

/** What the orb shows: the user's voice first, then its own agent's, then what that agent is doing. With nobody picked it is ready. */
function orbState(card) {
  if (recording.active) return "listening";
  if (dictation.cardId || dictation.room || hosts.sending || presenceSending) return "sending";
  if (targetSpeaks()) return "speaking";
  if (!card) return "ready";
  if (!machineOnline(card.machine_id, state.projects.find((p) => p.id === card.project_id)?.online)) return "offline";
  if ((card.ask && !heldBy(card)) || turnWaits(card.id)) return "yours";
  if (card.stage === "running" || liveOf(card)?.working) return currentStep(card) && currentStep(card) !== "Thinking" ? "working" : "thinking";
  if (card.stage === "queued") return "thinking";
  return waitsForUser(card.id) ? "yours" : "ready";
}

/** The step the agent is on, from what its machine says it is doing. */
const currentStep = (card) => stepOf(liveOf(card));

/** The name of the agent a conversation is with, as its tile shows it. Instructions are still signed with its project's name. */
const agentName = (cardOrId) => {
  const card = typeof cardOrId === "string" ? state.cards.find((candidate) => candidate.id === cardOrId) : cardOrId;
  return card ? agentLabel(card) : "";
};

const busyAgent = ".project-card[data-agent][data-busy]:not(.offline)";

function countWorkers(ui) {
  const hub = ui.root.closest(".hub");
  ui.orb.largeHome = !state.phone && Boolean(hub && ui.root.classList.contains("large"));
  ui.orb.count(state.phone ? workingCount() : ui.orb.largeHome ? hub.querySelectorAll(busyAgent).length : 0);
  if (!state.phone && !ui.orb.largeHome) ui.orb.lit = 0;
}

/** The buttons in the orb's line: Cancel while it records, and Skip or Again for a line of someone it talks to. */
function paintOrbButtons(ui) {
  ui.cancel.hidden = !recording.active;
  ui.skip.hidden = !targetSpeaks();
  ui.again.hidden = !fromTarget(replayable());
  // On a phone name and line float over the page, only while the orb's own agent is heard or the user's words are recorded or on their way.
  ui.root.classList.toggle("active", targetSpeaks() || Boolean(wordsTo()));
}

/**
 * The orb as it stands now, with all that goes with it. `arrivals` are the steps that just came, from paintLive: a step
 * moves no line, so Home's lines are drawn again for one only where the orb's state or how many are at work changed.
 */
function repaintOrb(arrivals = null) {
  const before = arrivals && orbLook(currentOrb());
  paintOrb(arrivals);
  if (!arrivals || orbLook(currentOrb()) !== before) drawLights();
}

const orbLook = (ui) => (ui ? `${ui.button.dataset.state} ${ui.orb.workers}` : "");

function paintOrb(arrivals) {
  // The screen stays on while the user records or hears an agent.
  holdAwake();
  // The name at the orb, the line of another agent and Home's lines follow whom it talks to, who speaks and whether it records.
  paintTargets();
  paintOtherVoice();
  markReading();
  if (!state.phone) paintMoods();
  const ui = currentOrb();
  // Each working connection lights one arc, including work in a nested row.
  if (ui) countWorkers(ui);
  // The steps rising out of the orb are its conversation's, and go with it.
  const tagsOf = !state.phone && state.openCard ? state.openCard : null;
  if (ui && ui.tagsOf !== tagsOf) { ui.tags.replaceChildren(); ui.tagsOf = tagsOf; }
  // The screen around the orb glows in its colour: a phone's around its cradle, a desktop's around the bar.
  const glow = () => { if (ui) (state.phone ? shell.sidebar : shell.talk)?.parentNode?.setAttribute("data-orb", ui.button.dataset.state ?? ""); };
  // In a room the orb talks into the room, to the agents its badges name.
  if (ui && orbInRoom()) { paintRoomOrb(ui); glow(); return; }
  if (!ui) return;
  const card = voiceCard();
  const phase = orbState(card);
  ui.orb.set(phase);
  ui.button.dataset.state = phase;
  glow();
  const targets = wordsTo()?.names || namesOf(voiceTargets());
  ui.button.setAttribute("aria-label", phase === "listening" ? `Send to ${targets}` : phase === "speaking" ? "Stop and talk" : targets ? `Talk to ${targets}` : "No agent picked");
  paintOrbButtons(ui);
  const conversation = !state.phone && Boolean(state.openCard);
  const item = conversation && phase === "working" ? liveOf(card) : null;
  const group = item && currentGroup(item);
  // While recording the label is its clock (recordingFrame).
  if (phase !== "listening") {
    // While the agent works, the line under a conversation's orb is what it is doing. On Home its card says.
    const word = !card && phase === "ready" ? ""
      : phase === "speaking" ? ORB_WORDS.speaking
      : phase === "yours" ? ASKING[askKind(shownOn(card))] ?? ORB_WORDS.yours
      : phase === "working" ? (group ? groupWords(group) : ORB_WORDS.working)
      : phase === "thinking" && card.stage === "queued" ? "Queued" : ORB_WORDS[phase];
    if (ui.label.textContent !== word) ui.label.textContent = word;
  }
  // What the agent starts doing rises out of a conversation's orb, in plain words.
  if (group) {
    const arrival = arrivals?.get(liveKey(item));
    if (arrival?.motion === "arrived" || arrival?.repeatTag) addOrbTag(ui, groupWords(group, false));
    if (arrival?.repeatTag) ui.orb.ripple();
  }
}

/** On a phone, the open conversation's last words from its agent have a green edge while its agent speaks. */
function markReading() {
  const list = state.phone && state.openCard ? hosts.messages : null;
  const reading = Boolean(list?.isConnected) && speaking() && Boolean(speech.said?.cardId) && speech.said.cardId === state.detail?.card.id;
  const last = reading ? [...list.querySelectorAll(".message.project_agent, .message.said")].at(-1) : null;
  for (const node of document.querySelectorAll(".message.reading")) if (node !== last) node.classList.remove("reading");
  last?.classList.add("reading");
}

// ---- another agent's voice -------------------------------------------------------
// The voice of an agent the orb doesn't talk to, in one line at the top of the window on every page: Answer with its
// name, which makes it the one the orb talks to, and Skip, or once it has finished Again, for as long as that is offered.

// A press so soon after what it is on changed was meant for what was there before.
const SPEAKER_SETTLES_MS = 500;
// `who` is whose line it shows, `answer` how that one is answered; `named` and `turned` say since when.
const otherVoice = { who: "", answer: null, playing: false, named: 0, turned: 0, timer: 0 };
otherVoice.button = h("button", { class: "speaker-answer truncate", id: "speaker-answer", onClick: () => { if (Date.now() - otherVoice.named >= SPEAKER_SETTLES_MS) otherVoice.answer?.(); } });
otherVoice.name = h("span", { class: "speaker-name truncate", id: "speaker-name" });
otherVoice.skip = h("button", { id: "speaker-skip", "data-tip": "Ends this line. The next one plays.", onClick: () => { if (Date.now() - otherVoice.turned >= SPEAKER_SETTLES_MS) skipLine(); } }, "Skip");
otherVoice.again = h("button", { id: "speaker-again", "data-tip": "Plays the last line again", onClick: () => { if (Date.now() - otherVoice.turned >= SPEAKER_SETTLES_MS) againLine(); } }, "Again");
otherVoice.root = h("div", { class: "speaker", id: "speaker", role: "group", "aria-label": "Speaking", hidden: true },
  h("span", { class: "speaker-orb", "aria-hidden": "true" }), otherVoice.button, otherVoice.name, otherVoice.skip, otherVoice.again);

/**
 * How whoever said a line is answered: `name` as the conversation it was said in is called, and `answer`, which talks to
 * that one from now on without recording. A room's line is answered in its room, or in the conversation it was said in
 * where the room is a computer's own, only to read. Without `answer` where that conversation is in History, or the room or
 * its member is gone.
 */
function answerTo(line) {
  const at = roomOfLine(line);
  const open = openCardOf(line.cardId);
  if (at) {
    const room = rooms.details[at.room];
    const member = roomMembers(room).find((candidate) => candidate.key === at.member);
    const answer = roomMachine(room) ? open && (() => openCard(open.id)) : () => answerInRoom(at.room, at.member);
    return { who: `${at.room} ${at.member}`, name: member?.handle ?? line.name, answer: member ? answer : null };
  }
  return {
    who: line.cardId, name: agentName(line.cardId) || line.name,
    answer: open ? () => { if (state.openCard || inRoom()) openCard(open.id); else selectProject(open.id); } : null,
  };
}

function paintOtherVoice() {
  const playing = speaking();
  const line = playing ? speech.said : replayable();
  clearTimeout(otherVoice.timer);
  // Again goes once the line can't be heard again.
  if (line && !playing) otherVoice.timer = setTimeout(() => repaintOrb(), line.heardAt + REPLAY_MS - Date.now() + 50);
  otherVoice.root.hidden = !line || Boolean(line.sample) || fromTarget(line);
  if (otherVoice.root.hidden) { otherVoice.who = ""; return; }
  const { who, name, answer } = answerTo(line);
  const whose = JSON.stringify([who, name]);
  if (whose !== otherVoice.who) {
    otherVoice.who = whose;
    otherVoice.named = otherVoice.turned = Date.now();
    otherVoice.root.dataset.name = name;
    for (const [node, text] of [[otherVoice.button, `Answer ${name}`], [otherVoice.name, name]]) {
      node.textContent = text;
      node.dataset.whole = text;
    }
  } else if (playing !== otherVoice.playing) otherVoice.turned = Date.now();
  otherVoice.playing = playing;
  otherVoice.answer = answer;
  otherVoice.root.classList.toggle("playing", playing);
  otherVoice.button.hidden = !answer;
  otherVoice.name.hidden = Boolean(answer);
  otherVoice.skip.hidden = !playing;
  otherVoice.again.hidden = playing;
}

function addOrbTag(ui, text) {
  const tag = h("span", { class: "orb-tag" }, text.length > 44 ? `${text.slice(0, 43)}…` : text);
  ui.tags.append(tag);
  tag.addEventListener("animationend", () => tag.remove());
  while (ui.tags.children.length > 3) ui.tags.firstElementChild.remove();
}

function pressOrb() {
  // A press lets the page play the agent's voice later.
  audioContext();
  if (recording.active) { finishRecording(); return; }
  if (dictation.cardId || dictation.room) return;
  if (inRoom()) { recordInRoom(); return; }
  // Everyone picked hears it. The first one's machine turns it into text.
  const targets = voiceTargets().filter((target) => !inTerminal(target) && !onlyOwnerWrites(target));
  const card = targets[0];
  if (!card) {
    const held = voiceCard();
    if (!held) toast("Pick an agent");
    else if (!mayNotWriteTo(held)) showError(`This session is open in a terminal on ${targetOf(held).machineName}. Talk to it there, or close it there first.`);
    return;
  }
  if (!recordsVoiceMessages(card)) {
    showError(`Switch on Voice messages in the Bridge Service on ${targetOf(card).machineName} to talk here.`);
    return;
  }
  if (targets.some((target) => mayNotSendTo(target.machine_id))) return;
  startRecording(card.id, targets.map((target) => target.id), namesOf(targets));
  // The line playing stops. The ones after it wait until the recording is sent.
  if (speaking()) skipLine();
}

// Escape leaves a conversation on a desktop, unless a sheet, a menu or words being typed have it first. An empty box,
// as right after the conversation opens, does not hold it.
document.addEventListener("keydown", (event) => {
  if (event.key !== "Escape" || state.phone || !state.openCard || event.defaultPrevented) return;
  if (document.querySelector(".scrim, .menu") || (isTyping() && document.activeElement.value?.trim())) return;
  closeCard();
});

/** Where Back leads from a conversation: the page it was opened from, or Close for the panel beside Home. */
function backLabel() {
  if (state.panel) return "Close";
  return TAB_LABEL[state.view] ?? (state.view === "settings" ? "Settings" : "Back");
}

/**
 * The agent program a conversation talks to: its pinned or session harness once known, else its project's.
 */
function conversationHarness(card, project) {
  return cardHarness(card, project);
}

const conversationAgent = (card, project) => {
  const harness = conversationHarness(card, project);
  return harness ? HARNESS[harness] ?? harness : null;
};

/** Whom a conversation talks to, as its agent's maker's mark beside its name. */
function conversationMark(card, project, size) {
  const harness = conversationHarness(card, project);
  return harness ? harnessMark(harness, size) : null;
}

/**
 * Puts a conversation in History, and gives it back as its machine has it now. Its project's other agents stay; with
 * none left, a tap on the project starts a new conversation, until something newer happens there. A Director's makes
 * way for a fresh one, which comes back as `director`: the orb and the box talk to that one now, and what was half
 * typed waits there.
 */
async function moveToHistory(card) {
  // A machine from before parts answers with nothing where the conversation is very long. It is in History all the same.
  const { card: closed = { ...card, stage: "history" }, director } = await api("POST", `/v1/cards/${card.id}/close`, { last: PART }) ?? {};
  // Home must not show it a moment longer, so the list changes before the reload.
  state.cards = state.cards.map((candidate) => candidate.id === closed.id ? closed : candidate);
  try { if (localStorage.getItem(LAST_CONVERSATION) === card.id) localStorage.removeItem(LAST_CONVERSATION); } catch {}
  if (director) {
    // The agents it started are the fresh one's at once, as they are on their machine.
    state.cards = [director, ...state.cards.filter((candidate) => candidate.id !== director.id)
      .map((candidate) => candidate.spawned_by === card.id ? { ...candidate, spawned_by: director.id } : candidate)];
    justMade.set(director.id, Date.now());
    keepDraft(director.id, draftOf(card.id));
    keepDraft(card.id, "");
    movePictures(card.id, director.id);
    reselect(card.id, director.id);
    return { closed, director };
  }
  const project = state.projects.find((candidate) => candidate.id === closed.project_id);
  if (!project || !agentsOf(project).length) rememberFresh(closed.project_id, closed.updated_at);
  return { closed };
}

/**
 * Clear, on a card on Home: its conversation goes to History and the card back to the sidebar's list at once. It
 * comes back, saying why, if its machine refuses. A panel showing that conversation closes.
 */
async function clearCard(card) {
  if (clearing.has(card.id)) return;
  clearing.add(card.id);
  presses++;
  if (state.panel && state.detail?.card.id === card.id) {
    openTurn++;
    state.openCard = null;
    state.detail = null;
    closePanel(false);
  }
  paintSidebar();
  paintMain(false);
  try {
    await moveToHistory(card);
  } catch (error) {
    showError(error);
  } finally {
    clearing.delete(card.id);
    paint();
    loadAll();
  }
}

/**
 * The title of the board card a conversation carries out, which opens it. Several in In progress open their board. It is
 * grey until the sheet is there, and stays in reach of the keyboard, which the sheet hands back to it.
 */
function boardLink(card, task) {
  const open = async () => {
    if (task.more > 0) {
      chooseBoardProjectQuietly(card.project_id);
      navigate("board");
      loadBoard(true);
      return;
    }
    if (board.opening === task.id) return;
    // The bar can be made again meanwhile, so the press is on the page's state, and the link on screen follows it.
    const opening = (id) => {
      board.opening = id;
      const link = document.getElementById("board-link");
      if (id) link?.setAttribute("aria-busy", "true"); else link?.removeAttribute("aria-busy");
    };
    opening(task.id);
    try { await openBoardCard(card.project_id, task.id); } catch (error) { toast(error); } finally { if (board.opening === task.id) opening(null); }
  };
  const title = endedWork(task);
  return h("button", {
    class: "link-btn board-link", id: "board-link", "data-task": task.id, "data-whole": title, "aria-busy": board.opening === task.id ? "true" : null,
    "data-tip": task.more > 0 ? `The ${task.more + 1} board cards this conversation carries out` : "The board card this conversation carries out", onClick: open,
  }, h("span", { class: "truncate" }, title));
}

/** The conversation's bar: the way back, whom it talks to, its board card, and Stop or Move to History. */
function paintHead(card, { target, project, task, stoppable, closable, terminal }) {
  const stop = stoppable ? h("button", { class: "btn danger", id: "stop", ...pressedLook(stopping.has(card.id)), "data-tip": "Stops the Project Agent's turn. The conversation stays.", onClick: () => act("cancel", "") }, "Stop") : null;
  const closeTip = `Moves this conversation to History and starts a new one${isDirector(card) ? ". Its notes and its work stay." : ""}`;
  const close = closable ? h("button", { class: "btn", id: "close-card", ...pressedLook(state.busy), "data-tip": closeTip, onClick: () => cardCall(async () => {
    const { closed, director } = await moveToHistory(card);
    state.busy = false;
    if (director) { openCard(director.id); loadAll(); return; }
    const project = state.projects.find((p) => p.id === closed.project_id);
    if (!project) { closeCard(); return; }
    openFresh(project);
    loadAll();
  }) }, "Move to History") : null;
  if (state.phone) {
    // The project stays in view, because answering in the wrong place is what UniMatrix replaces. The bar
    // holds the way back and the one thing to do, as words; the agent's name is the large title under it,
    // and a tap on it lists the project's conversations. Its board card's title is the line under the name.
    const label = backLabel();
    const title = h("button", {
      class: "title-picker", id: "conversations", "aria-haspopup": "listbox", "data-card-title": card.title, "data-whole": agentName(card),
      "aria-label": `${agentName(card)}, ${card.title}`, onClick: () => openConversations(title, card),
    }, conversationMark(card, project, 22), h("span", { class: "truncate" }, agentName(card)), icon("chooser", 16));
    for (const button of [stop, close]) if (button) button.className = `bar-word ${button === stop ? "danger" : ""}`;
    replace(hosts.phoneBar,
      phoneBar({ backTo: label === target.projectName ? "" : label, trailing: stop ?? close, fixed: true }),
      h("h1", { class: "card-heading", id: "card-place" }, title),
      task ? boardLink(card, task) : null);
  } else {
    replace(hosts.bar,
      // Where it goes back to, as on a phone. Escape does the same.
      backButton(backLabel()),
      h("div", { class: "grow head-place" },
        agentOrb(project, card),
        conversationMark(card, project, 20),
        h("h1", { class: "truncate", id: "card-place", "data-name": agentName(card), "aria-label": agentName(card), "data-whole": agentName(card),
          "data-tip": `${conversationAgent(card, project) ?? "Agent"} on ${target.machineName}` }, agentName(card)),
        conversationPicker(card, Boolean(task)),
        task ? boardLink(card, task) : null,
        whiteboardable(card) ? h("button", {
          class: "link-btn whiteboard-link", id: "whiteboard-link", "data-tip": "This conversation's whiteboard",
          onClick: () => openWhiteboard(card.id),
        }, "Whiteboard") : null),
      terminal ? h("button", {
        class: "btn", id: "open-terminal",
        "data-tip": `Opens this session in a terminal on ${target.machineName}. Messages from the App wait until you close it.`,
        onClick: () => openTerminal(card),
      }, "Open in terminal") : null,
      close, stop);
  }
}

function paintDetail() {
  const { card } = state.detail;
  const target = targetOf(card);
  notePlan(card);
  const stoppable = !isStartup(card) && (IN_MOTION.includes(card.stage) || Boolean(card.ask));
  // Two programs must not work in one session, so it opens only while the agent is idle. A phone is away from the desk.
  // A terminal opens on the machine's own screen, so it is its owner's.
  const terminal = card.session_id && !state.phone && !inTerminal(card) && !stoppable && ownsProject(card.project_id) && !isDirector(card);
  // A Director's goes once something was said in it, where its machine starts a fresh one in its place: one from before
  // that says nothing of `replaced`, and would refuse.
  const movable = !isStartup(card) && (!isDirector(card) || (card.replaced === false && state.detail.messages.length > 0));
  // While its session is open in a terminal it is one of the project's agents, and its machine would bring it back.
  const closable = !stoppable && card.stage !== "history" && !isFresh(card.id) && !openInTerminal(card) && movable;
  // The bar is made again only when what it shows changes, so a press on it is never lost to a repaint.
  const project = state.projects.find((p) => p.id === card.project_id);
  const task = boardCardOf(card, state.detail.tasks);
  const headKey = JSON.stringify([state.phone, card.id, card.title, target, conversationHarness(card, project), backLabel(), stoppable, closable, Boolean(terminal),
    taskKey(task), stopping.has(card.id), state.busy, whiteboardable(card)]);
  if (hosts.headKey !== headKey) {
    hosts.headKey = headKey;
    paintHead(card, { target, project, task, stoppable, closable, terminal });
  }

  const list = hosts.messages;
  const stick = atEnd();
  // It opens with its newest messages, also where they come only once its machine answers. So does one whose reader is at
  // the end when more than those have come since it was last painted.
  const count = state.detail.messages.length;
  if (hosts.from >= count || (stick && count - hosts.known > NEWEST)) putEarlyAway();
  hosts.from = Math.max(hosts.from, firstToDraw(state.detail));
  hosts.known = state.detail.messages.length;
  drawMessages();
  paintStrip(card);
  // While the agent works, here or in a terminal on its machine, what it is doing follows the conversation.
  const item = liveOf(card);
  // Not while its turn is held for the user, such as on its plan: it is open, but the agent is not at work.
  const watching = (WORKING.includes(card.stage) || card.terminal || Boolean(item?.working)) && !card.ask && !turnWaits(card.id);
  if (watching) {
    const key = item ? liveKey(item) : card.terminal ? `terminal-${card.session_id}` : `run-${card.id}`;
    const label = `What ${agentName(card)} is doing`;
    if (hosts.live?.dataset.key !== key || hosts.live.getAttribute("aria-label") !== label) {
      hosts.live?.remove();
      hosts.live = h("div", { class: "message live", "data-role": "steps", "data-key": key, role: "group", "aria-label": label },
        h("div", { class: "who" }, h("span", { class: "dot blue pulse" }), agentName(card)),
        h("div", { class: "agent-steps live-steps", "data-live": key, "data-signature": item ? stepsSignature(item) : "" }, item ? stepLines(item) : null));
    }
    if (list.lastElementChild !== hosts.live) list.append(hosts.live);
  } else if (hosts.live) {
    hosts.live.remove();
    hosts.live = null;
  }

  // What the agent said aloud since joins what every agent says, to be spoken in turn.
  hearSaid(state.detail);
  noteSaid(state.detail);
  // With some missing before its newest ones, those are remembered as they were read.
  rememberDetail(gap?.id === card.id ? gap.detail : state.detail);
  repaintOrb();

  // The box is rebuilt only when something about it changes, so typing is never lost.
  const plan = currentPlan(card);
  const shown = shownOn(card);
  // Once a Director's decisions are settled, its next one comes open.
  if (!decisionsOf(card).length) foldedAsks.delete(decisionsFold(card));
  const composerKey = JSON.stringify([card.id, card.stage, waitingOn(card).map((one) => one.ask.id), shown.ask?.id, heldBy(card), askAnswers[shown.ask?.id], transcribing(), inTerminal(card), onlyOwnerWrites(card), plan?.state, plan ? fingerprint(plan.text) : null, acting.get(card.id) ?? null, isPressed(shown), foldedAsks.has(foldKey(shown))]);
  if (hosts.composerKey !== composerKey) {
    hosts.composerKey = composerKey;
    paintComposer(card);
  }
  // Measured last, because a new panel takes room from the conversation.
  if (stick) {
    list.scrollTop = list.scrollHeight;
    // Not while something in it is selected, which would go with the early part.
    const selected = getSelection();
    const selecting = !selected.isCollapsed && selected.containsNode(list, true);
    if (state.detail.messages.length - hosts.from > MOST_DRAWN && list.scrollTop > MOST_SCREENS * list.clientHeight && !selecting) {
      putEarlyAway();
      hosts.known = state.detail.messages.length;
      drawMessages();
      list.scrollTop = list.scrollHeight;
    }
  }
  drawAhead();
}

/**
 * Runs something pressed in the open conversation, one at a time. What goes wrong is said there
 * and stays until the next try.
 */
async function cardCall(work) {
  if (state.busy) return;
  state.busy = true;
  clearCardError();
  // What was pressed shows grey at once, until its machine answers.
  if (state.detail && document.querySelector(".detail")) paintDetail();
  try {
    await work();
  } catch (error) {
    showError(error);
  } finally {
    state.busy = false;
    if (state.detail && document.querySelector(".detail")) paintDetail();
  }
}

// What the user typed to each conversation and has not sent, by its card, while the App runs. It
// outlives the conversation's view, so leaving with words half-written and coming back finds them.
const messageDrafts = new Map();
// The conversation a new one became once something was said in it, so a draft follows it.
const madeFrom = new Map();

const draftOf = (cardId) => messageDrafts.get(madeFrom.get(cardId) ?? cardId) ?? "";

function keepDraft(cardId, text) {
  const id = madeFrom.get(cardId) ?? cardId;
  if (text) messageDrafts.set(id, text); else messageDrafts.delete(id);
}

/** Drafts of conversations that are gone, and the pictures with them. A new one is kept while its project is. */
function dropGoneDrafts() {
  const here = (id) => (isFresh(id) ? state.projects.some((p) => `${FRESH}${p.id}` === id) : id === state.openCard || state.cards.some((card) => card.id === id));
  for (const id of messageDrafts.keys()) if (!here(id)) messageDrafts.delete(id);
  dropGonePictures(here);
}

/**
 * Under the conversation: what the agent waits on, if anything, and always one box to say the next
 * thing. Answering a question or a plan in that box is talking back: the agent gets the words as the
 * user's own. A Director's decision stays above the box until it is settled, however much is said. While the session is open in a terminal, it is answered there. On a desktop the box is
 * the one in the bar along the foot of the window, which talks to this conversation while it is open.
 */
function paintComposer(card) {
  const typed = draftOf(card.id);
  // A box being typed in keeps the caret when it is made again, such as when a reply arrives.
  const was = conversationBox();
  const caret = was && was.dataset.card === card.id && document.activeElement === was ? [was.selectionStart, was.selectionEnd] : null;
  const wasOther = hosts.composer.querySelector("#question-other");
  const otherCaret = wasOther && document.activeElement === wasOther ? [wasOther.selectionStart, wasOther.selectionEnd] : null;
  const wasAsk = wasOther?.closest("[data-ask]").dataset.ask;
  if (inTerminal(card)) {
    const held = h("div", { class: "composer-state", id: "in-terminal" }, `Open in a terminal on ${targetOf(card).machineName}`);
    if (state.phone) replace(hosts.composer, held);
    else { replace(hosts.composer); mountTalk(held); }
    return;
  }
  // A Director in History takes nothing more: a newer conversation took its place, or its project's switch brings it back.
  if (isDirector(card) && card.stage === "history") {
    const held = card.replaced
      ? h("div", { class: "composer-state", id: "director-replaced" }, `${agentLabel(card)} has a newer conversation`)
      : h("div", { class: "composer-state", id: "director-off" }, `${agentLabel(card)} is switched off`);
    if (state.phone) replace(hosts.composer, held);
    else { replace(hosts.composer); mountTalk(held); }
    return;
  }
  if (isStartup(card)) {
    replace(hosts.composer, askPanel(shownOn(card)));
    if (!state.phone) mountTalk(h("div", { class: "composer-state", id: "no-message" }));
    return;
  }
  const plan = currentPlan(card);
  const owner = ownerOf(card.project_id);
  const bar = onlyOwnerWrites(card)
    ? h("div", { class: "composer-state", id: "owner-writes", "data-owner": owner, "data-tip": `It used one of ${owner}'s secrets. Start a new conversation.` }, `Only ${owner} can write here`)
    : messageBar(card, typed);
  replace(hosts.composer, askPanel(shownOn(card)), plan ? planBar(card, plan) : null, state.phone ? bar : null);
  if (!state.phone) mountTalk(bar);
  const box = conversationBox();
  if (box && typed) fitBox(box);
  if (box && caret && !box.readOnly) {
    box.focus({ preventScroll: true });
    box.setSelectionRange(...caret);
  }
  const other = hosts.composer.querySelector("#question-other");
  if (other?.value) fitBox(other);
  if (other && otherCaret && other.closest("[data-ask]").dataset.ask === wasAsk) {
    other.focus({ preventScroll: true });
    other.setSelectionRange(...otherCaret);
  }
}

/**
 * What waits on a Card, as a panel: in the open conversation, on Decisions, or in a sheet. `tile` is anywhere but the
 * open conversation, which has the ids; `whole` shows the whole plan, as a brief's sheet does.
 */
function askPanel(card, tile = false, whole = false) {
  if (isSecretAsk(card)) {
    if (tile) return requestPanel(card);
    return mayDecide(card) ? h("div", { class: "send-panel ask-panel", id: "request-panel", "data-ask": card.ask.id }, askHead(card, false, turnParts(card)), requestPanel(card)) : null;
  }
  if (card.ask?.kind === "question") return questionPanel(card, card.ask, tile);
  if (card.ask?.kind === "plan") return tile ? planPanel(card, card.ask, tile, whole) : null;
  if (card.ask?.kind === "permission") return permissionPanel(card, card.ask, tile);
  return null;
}

/** Paints a panel again after a press on it: in its sheet, where its conversation is open, or else on the page. */
function repaintAsk(card) {
  if (document.getElementById("ask-sheet")) openAsk(card);
  else if (state.detail?.card.id === card.id) paintDetail();
  else if (pageShown()) paintMain(false);
}

function messageBar(card, typed) {
  const hearing = transcribing();
  const name = agentName(card);
  const talksTo = () => [card];
  const input = h("textarea", {
    id: "message", rows: "1", value: typed, readonly: hearing, "data-card": card.id,
    placeholder: hearing ? "Transcribing" : `Message ${name}`, "aria-label": `Message ${name}`,
    onKeydown: (event) => {
      if (event.key === "Enter" && !event.shiftKey && !event.isComposing) { event.preventDefault(); send(); }
    },
    onInput: () => {
      keepDraft(card.id, input.value);
      fitBox(input);
      bar.classList.toggle("ready", hasToSend(card.id, input.value));
    },
    onPaste: (event) => pastePictures(event, card.id, talksTo),
  });
  // Emptied before it goes, since sending can rebuild the box with what it held. A send that
  // fails puts the words back in the conversation's draft, and in its box if that is on screen, and the pictures with them.
  const send = async () => {
    const text = input.value.trim();
    if (!hasToSend(card.id, text) || hearing || hosts.sending || picturesRefused(card.id, [card])) return;
    hosts.sending = true;
    input.value = "";
    keepDraft(card.id, "");
    input.style.height = "";
    const pictures = takePictures(card.id);
    bar.classList.remove("ready");
    repaintOrb();
    try {
      if (!(await sendMessage(card.id, text || pictureWords(pictures), pictures))) {
        putPicturesBack(card.id, pictures);
        if (text && !draftOf(card.id).trim()) {
          keepDraft(card.id, text);
          const shown = conversationBox();
          const box = shown ? (shown.dataset.card === (madeFrom.get(card.id) ?? card.id) || shown.dataset.card === card.id ? shown : null) : input;
          if (box && !box.value.trim()) {
            box.value = text;
            fitBox(box);
            box.closest(".chatbar")?.classList.add("ready");
          }
        }
      }
    } finally {
      hosts.sending = false;
      repaintOrb();
    }
  };
  const bar = takesDrops(h("div", { class: `chatbar ${hasToSend(card.id, typed) ? "ready" : ""}`, id: "message-bar" }, picturesRow(card.id), attachButton(card.id, talksTo, hearing), input, repliesButton(input, "replies"),
    h("button", {
      class: "send", id: "send", "aria-label": `Send to ${name}`,
      "data-tip": IN_MOTION.includes(card.stage) ? "It reaches the agent after its current step" : `Send to ${name}`, onClick: send,
    }, "Send")), card.id, talksTo);
  return bar;
}

// Messages on their way to each conversation's machine, by its card. Each shows in its conversation at once,
// grey, until the machine has it; one that could not be sent goes from it again.
const outbox = new Map();
let outgoing = 0;

function keepSending(cardId, message) {
  outbox.set(cardId, [...(outbox.get(cardId) ?? []), message]);
}

function doneSending(cardId, message) {
  const rest = (outbox.get(cardId) ?? []).filter((one) => one !== message);
  if (rest.length) outbox.set(cardId, rest); else outbox.delete(cardId);
}

const repaintOpen = (cardId) => { if (state.detail?.card.id === cardId && document.querySelector(".detail")) paintDetail(); };

/**
 * The decision a message to a Director is about: the one on screen as it is sent, above the box in its conversation or
 * on its card on Home. From any other page, and with anything else on screen, a message is about none.
 */
function aboutDecision(cardId) {
  const onScreen = state.openCard === cardId || (state.view === "home" && pageShown());
  const card = onScreen ? cardNow(cardId) : null;
  return card ? shownOn(card).ask?.decision?.id ?? null : null;
}

/** What its machine is sent of a message: the words, which decision they are about, then how they came or that they are listened to. */
function withNotes(text, about, listening) {
  const words = text.trimEnd();
  const spoke = words.endsWith(TRANSCRIBED_NOTE);
  const notes = [about ? aboutNote(about) : null, spoke ? TRANSCRIBED_NOTE : listening ? LISTENING_NOTE : null].filter(Boolean);
  return notes.length ? [spoke ? words.slice(0, -TRANSCRIBED_NOTE.length).trimEnd() : words, ...notes].join("\n\n") : text;
}

/** Sends what the user said to a conversation's agent, typed or a recording that has become text, with the pictures and files that go along. */
async function sendMessage(cardId, text, pictures = []) {
  const message = { id: ++outgoing, text, pictures };
  presses++;
  // What it is about is what is on screen now, whatever is turned to meanwhile.
  const about = aboutDecision(cardId);
  // The page of the whiteboard on screen goes along as it is now, whatever is turned to or drawn meanwhile.
  let page = whiteboardToSend(cardId);
  let at = cardId;
  keepSending(at, message);
  repaintOpen(at);
  // An agent in the sidebar's list comes out onto Home at once, as its conversation begins.
  if (isFresh(at) && state.view === "home" && pageShown()) paint();
  try {
    // An agent picked for the project a moment ago is the one a new conversation starts with, once its machine has it.
    const projectId = isFresh(cardId) ? cardId.slice(FRESH.length) : (state.cards.find((candidate) => candidate.id === cardId) ?? state.detail?.card)?.project_id;
    if (agentSwitches.has(projectId)) await agentSwitches.get(projectId);
    if (isFresh(cardId)) {
      const project = state.projects.find((p) => p.id === cardId.slice(FRESH.length));
      if (!project || mayNotSendTo(project.machine_id)) return false;
      cardId = await startedCard(cardId);
      page = whiteboardToSend(cardId);
      // It follows the conversation the new one became.
      doneSending(at, message);
      at = cardId;
      keepSending(at, message);
      repaintOpen(at);
    }
    const card = state.detail?.card.id === cardId ? state.detail.card : state.cards.find((candidate) => candidate.id === cardId);
    if (!card || mayNotSendTo(card.machine_id) || mayNotWriteTo(card)) return false;
    // With Answers aloud on here and not everything muted, and a machine that says the agent's lines, the agent
    // answers aloud however the words came. A recording says so already.
    text = withNotes(text, about, Boolean(state.voice?.ready && !allMuted() && speaksOn[card.machine_id]));
    // The pictures, files and that page are kept on its machine first, and their hashes signed with the words. One still
    // being read is waited for, and shows in the message once it is. A message without any goes at once.
    if (pictures.length) Promise.all(pictures.map((picture) => picture.ready)).then(() => repaintOpen(at));
    const attachments = pictures.length ? await picturesKept(card, pictures) : [];
    const board = page ? await oneUpload(card.machine_id, () => whiteboardSnapshot(page)) : null;
    if (board) attachments.push(board.sha256);
    const detail = await invoke("send_instruction", { cardId, action: "message", text, ...targetOf(card), ...(attachments.length ? { attachments } : {}), last: PART });
    if (board) { wb.sent.set(board.mark, board.changes); paintWbSend(); }
    doneSending(at, message);
    if (detail?.card) state.cards = state.cards.map((candidate) => candidate.id === cardId ? detail.card : candidate);
    if (state.openCard === cardId) {
      takeDetail(detail);
      clearCardError();
      paintDetail();
      if (state.panel && mainSignature() !== shell.mainSignature) paintMain(false);
    }
    // Taken without an answer, as by a machine from before parts in a very long conversation, it is read again.
    if (state.openCard !== cardId || !detail?.card) loadAll();
    awaitAnswer(cardId, detail?.card);
    return true;
  } catch (error) {
    showError(error);
    return false;
  } finally {
    if (outbox.get(at)?.includes(message)) {
      doneSending(at, message);
      repaintOpen(at);
    }
  }
}

// Conversations with a press on its way to their machine, and what it was. A second press waits for the first,
// and the controls that decide for the conversation stay grey until its machine answers. Stop has its own,
// so it goes through while another press is on its way.
const acting = new Map();
const stopping = new Set();
// Answers given so far to an agent's questions, by its ask, until the last one sends them all.
const askAnswers = {};

/** What a control carries while a press for its conversation is on its way: grey, busy, and not pressed again. */
const pressedLook = (on) => (on ? { disabled: true, "aria-busy": "true" } : {});
/** What a press is kept by: a decision's own id, since it holds nothing else of its Director's up, else the conversation's. */
const pressKey = (card) => (card.ask?.decision ? card.ask.id : card.id);
/** Whether what a Card asks is being answered. Stop ends its turn, and so what holds it, but settles no decision. */
const isPressed = (card) => acting.has(pressKey(card)) || (!card.ask?.decision && stopping.has(card.id));
const decidingLook = (card) => pressedLook(isPressed(card));

/** Draws again what shows a conversation's presses: the conversation, the sheet of what it asks, and Home. */
function showPressed(card) {
  if (state.detail?.card.id === card.id && document.querySelector(".detail")) paintDetail();
  // The sheet stays as it is, so it does not open again: only its buttons change.
  const sheet = document.querySelector(".ask-sheet[data-press]");
  if (sheet) {
    const on = acting.has(sheet.dataset.press);
    for (const button of sheet.querySelectorAll(".panel-actions button, .question-options button")) {
      button.disabled = on;
      if (on) button.setAttribute("aria-busy", "true"); else button.removeAttribute("aria-busy");
    }
  }
  if (pageShown() && !drag.card && mainSignature() !== shell.mainSignature) paintMain(false);
}

/**
 * The only path to a signature besides a message. Each call comes from a button the user pressed,
 * in the open conversation or on its project's tile on Home. It shows at once, and the machine's
 * answer follows.
 */
async function act(action, text, card = state.detail?.card) {
  if (!card) return;
  const stop = action === "cancel";
  // Stopping is always allowed, also while another press is on its way.
  const key = pressKey(card);
  if (stop ? stopping.has(card.id) : acting.has(key)) return;
  if (!stop && mayNotSendTo(card.machine_id)) return;
  if (!mayPress(action, text, card)) { showError(`Only ${ownerOf(card.project_id)} can decide that on this project.`); return; }
  if (stop) stopping.add(card.id); else acting.set(key, action);
  presses++;
  showPressed(card);
  try {
    const detail = await invoke("send_instruction", { cardId: card.id, action, text, ...targetOf(card), last: PART });
    if (card.ask?.decision) {
      if (detail?.card) settledHere.set(card.ask.id, detail.card.updated_at);
      otherAnswers.delete(otherKeyOf(card.ask, card.ask.questions[0]));
      loadDecided();
    }
    // The sheet of what it asked has done its work, wherever it was opened.
    if (card.ask && document.querySelector(".ask-sheet[data-ask]")?.dataset.ask === card.ask.id) closeSheet();
    // Home's card shows the answer at once, wherever it was given, and the rest follows.
    if (detail?.card) state.cards = state.cards.map((candidate) => candidate.id === card.id ? detail.card : candidate);
    if (state.detail?.card.id === card.id) {
      takeDetail(detail);
      hosts.composerKey = null;
      clearCardError();
      paintDetail();
      // The menu's number falls with it.
      if (sidebarSignature() !== shell.sidebarSignature) paintSidebar();
      if (state.panel && mainSignature() !== shell.mainSignature) paintMain(false);
      // It went through without an answer, as with a message.
      if (!detail?.card) loadAll();
    } else {
      flyPacket(currentOrb()?.button, cardElement(card.project_id, card.id), "out");
      paint();
      loadAll();
    }
  } catch (error) {
    showError(error);
  } finally {
    if (stop) stopping.delete(card.id); else acting.delete(key);
    showPressed(card);
  }
}

/** Whether this App's role lets it send a press, as its machine checks it again. Always is the owner's alone. */
function mayPress(action, text, card) {
  if (ownsProject(card.project_id)) return true;
  if (action === "proceed") return roleOf(card.project_id) !== "plan";
  if (action === "permit") {
    let permit = {};
    try { permit = JSON.parse(text) ?? {}; } catch { /* the machine refuses what it can't read */ }
    return !permit.always && mayDecide(card);
  }
  return action === "cancel" || (["message", "answer"].includes(action) && !onlyOwnerWrites(card));
}

/** Above a panel in the conversation: whose it is, and for whom. A tile names its agent already. */
function askHead(card, tile, extra = []) {
  const end = extra.filter(Boolean).length ? h("span", { class: "question-head-end" }, extra) : null;
  if (tile) return end ? h("div", { class: "question-head" }, end) : null;
  return h("div", { class: "question-head" },
    h("span", { class: "question-head-start" }, h("span", { class: "who truncate" }, agentName(card)), askedFor(card) ? h("span", { class: "asked-for truncate" }, askedFor(card)) : null),
    end);
}

/** Where what is above the box stands among all that waits on its conversation, and Next. Nothing where it is alone. */
function turnParts(card) {
  const all = waitingOn(cardNow(card.id));
  if (all.length < 2) return [];
  return [h("span", { class: "question-count", id: "ask-count" }, `${all.findIndex((one) => one.ask.id === card.ask.id) + 1} of ${all.length}`),
    h("button", { class: "link-btn question-hide", id: "ask-next", "aria-label": "Next question", onClick: () => turnNext(card) }, "Next")];
}

/** Turns to the one after it, and after the last to the first. What was folded stays folded. */
function turnNext(card) {
  const all = waitingOn(cardNow(card.id));
  const next = all[(all.findIndex((one) => one.ask.id === card.ask.id) + 1) % all.length];
  if (foldedAsks.has(foldKey(card))) foldedAsks.add(foldKey(next)); else foldedAsks.delete(foldKey(next));
  turnTo(next);
  paintDetail();
  // Beside Home its card shows the same one.
  if (state.panel && mainSignature() !== shell.mainSignature) paintMain(false);
  document.getElementById("ask-next")?.focus({ preventScroll: true });
}

// What the user typed as their own answer, by question, so a redraw keeps it until its machine has it.
const otherAnswers = new Map();
const otherKeyOf = (ask, question) => `${ask.id}\n${question.id}`;
// Questions folded to one line above the box, by their ask, so the conversation and its images show. A new question
// comes open. A Director's decisions fold together, so the line is all there is of them until it is opened.
const foldedAsks = new Set();
const decisionsFold = (card) => `${card.id}\ndecisions`;
const foldKey = (card) => (card.ask?.decision ? decisionsFold(card) : card.ask?.id);

function foldAsk(card, folded) {
  if (folded) foldedAsks.add(foldKey(card)); else foldedAsks.delete(foldKey(card));
  paintDetail();
  document.getElementById(folded ? "question-show" : "question-hide")?.focus({ preventScroll: true });
}

// A question longer than this, in characters, such as a card's whole note to approve, reads as text on a phone rather than as a heading.
const LONG_QUESTION = 240;

/** What a decision is about, on one row: its board card, which opens, and what waits on it. */
function decisionAbout(card, { card: task, waits }, tile) {
  if (!task && !waits) return null;
  return h("div", { class: "question-about", id: tile ? null : "question-about" },
    task ? h("button", { class: "link-btn truncate", "data-action": "decision-card", "data-task": task.id, "data-tip": "Opens this card", onClick: () => openBoardCard(card.project_id, task.id) }, task.title) : null,
    waits ? h("span", { class: "question-waits", "data-tip": `Waits for this decision: ${waits}` }, waits) : null);
}

/**
 * The agent's questions, one at a time: its options, an answer of the user's own, or Skip, which leaves it to the
 * agent. Once each question has an answer, they go together. On a tile the controls carry `data-action` and
 * `data-project` instead of ids, which are the open conversation's. A Director's decision is one question without Skip,
 * the option it recommends first. One settled before has its answer marked, and can only be read without its Director.
 */
function questionPanel(card, ask, tile = false) {
  const given = askAnswers[ask.id] ?? {};
  const questions = ask.questions;
  const index = Math.max(0, questions.findIndex((question) => !(question.id in given)));
  const question = questions[index];
  const { decision } = ask;
  const settled = decision?.answer === undefined ? null : decision;
  const readOnly = Boolean(settled) && !settled.director;
  const turn = tile ? [] : turnParts(card);
  // Its owner's alone to answer: what it asks, to read.
  if (!mayDecide(card)) {
    return h("div", { class: "send-panel question-panel", id: tile ? null : "question-panel", "data-ask": ask.id, "data-question": question.id },
      askHead(card, tile, turn), questions.map((asked) => h("div", { class: `question-text ${asked.question.length > LONG_QUESTION ? "long" : ""}` }, asked.question)),
      h("div", { class: "panel-actions" }, waitsFor(card.project_id, tile, onlyOwnerWrites(card))));
  }
  // Folded, in the open conversation: one line, as a plan's is, and a tap opens it again. A sheet closes instead.
  if (!tile && foldedAsks.has(foldKey(card))) {
    return h("div", { class: "send-panel question-bar", id: "question-panel", "data-ask": ask.id, "data-question": question.id, "data-folded": "" },
      h("button", { class: "question-bar-open", id: "question-show", "aria-label": "Show the question", onClick: () => foldAsk(card, false) },
        h("span", { class: "pill question" }, BADGE.question),
        h("span", { class: "question-gist truncate", id: "question-gist" }, question.question),
        h("span", { class: "question-bar-word" }, "Show")),
      turn);
  }
  const chosen = new Set();
  const project = targetOf(card).projectName;
  const answer = (value) => {
    // The same answer again changes nothing.
    if (settled?.answer === value) { closeSheet(); return; }
    const answers = { ...given, [question.id]: value };
    askAnswers[ask.id] = answers;
    if (questions.every((asked) => asked.id in answers)) {
      act("answer", JSON.stringify({ ask: ask.id, answers: questions.map((asked) => ({ question: asked.id, answer: answers[asked.id] })) }), card);
    } else {
      repaintAsk(card);
    }
  };
  const picked = (option) => settled?.answer === option.label;
  const options = question.options.map((option, number) => h("button", {
    class: `question-option ${picked(option) ? "selected" : ""}`, id: tile ? null : `question-option-${number + 1}`, "data-tip": option.description || null,
    ...(readOnly ? { disabled: true } : decidingLook(card)), "aria-pressed": settled ? String(picked(option)) : null,
    "data-action": "option", "data-project": tile ? project : null,
    onClick: (event) => {
      if (!question.multiple) { answer(option.label); return; }
      if (chosen.has(option.label)) chosen.delete(option.label); else chosen.add(option.label);
      event.currentTarget.classList.toggle("selected", chosen.has(option.label));
    },
  }, h("span", { class: "option-number" }, String(number + 1)), h("span", { class: "option-text" }, option.label),
    decision && !number ? h("span", { class: "option-mark" }, "Recommended") : null));
  // An answer of the user's own, after the options. It answers this question as an option does; with
  // a question that takes several, it joins the options picked when Done is pressed.
  const otherKey = otherKeyOf(ask, question);
  // Settled in the user's own words, those are the answer marked.
  const own = settled && !question.options.some(picked) ? settled.answer : null;
  const typed = otherAnswers.get(otherKey) ?? own ?? "";
  const other = h("textarea", {
    class: "question-other-box", id: tile ? null : "question-other", rows: "1", value: typed, placeholder: "Other", "aria-label": "Your own answer",
    "data-action": "other", "data-project": tile ? project : null, "data-optional": "",
    onInput: () => {
      otherAnswers.set(otherKey, other.value);
      fitBox(other);
      otherRow.classList.toggle("ready", Boolean(other.value.trim()));
    },
    onKeydown: (event) => {
      if (event.key === "Enter" && !event.shiftKey && !event.isComposing) { event.preventDefault(); question.multiple ? finish() : sendOther(); }
    },
  });
  const sendOther = () => {
    const text = other.value.trim();
    if (!text) return;
    // The last answer stays in its box until its machine has it, so a send that fails loses nothing.
    if (questions.length > 1) otherAnswers.delete(otherKey);
    answer(text);
  };
  const finish = () => {
    const text = other.value.trim();
    otherAnswers.delete(otherKey);
    answer([...chosen, ...(text ? [text] : [])].join(", "));
  };
  const otherRow = readOnly ? own && h("div", { class: "question-option selected" }, h("span", { class: "option-text" }, own)) : h("div", { class: `question-other ${typed.trim() ? "ready" : ""} ${own ? "selected" : ""}` }, other,
    question.multiple ? null : h("button", {
      class: "send", id: tile ? null : "question-other-send", "data-action": "send-other", "data-project": tile ? project : null, ...decidingLook(card),
      "aria-label": "Send this answer", onClick: sendOther,
    }, "Send"));
  return h("div", { class: "send-panel question-panel", id: tile ? null : "question-panel", "data-ask": ask.id, "data-question": question.id },
    askHead(card, tile, [
      questions.length > 1 ? h("span", { class: "question-count" }, `${index + 1} of ${questions.length}`) : null, ...turn,
      tile ? null : h("button", { class: "link-btn question-hide", id: "question-hide", "data-tip": "Folds it to one line, so the conversation shows", onClick: () => foldAsk(card, true) }, "Hide")]),
    h("div", { class: `question-text ${question.question.length > LONG_QUESTION ? "long" : ""}` }, question.question),
    decision ? decisionAbout(card, decision, tile) : null,
    h("div", { class: "question-options" }, options, otherRow),
    decision ? null : h("div", { class: "panel-actions" },
      h("button", { class: "btn", id: tile ? null : "question-skip", ...decidingLook(card), "data-action": "skip", "data-project": tile ? project : null, "data-tip": `Leaves it to ${project}`, onClick: () => { otherAnswers.delete(otherKey); answer(""); } }, "Skip"),
      question.multiple ? h("button", { class: "btn primary", id: tile ? null : "question-done", ...decidingLook(card), "data-action": "done", "data-project": tile ? project : null, onClick: finish }, "Done") : null));
}

// ---- the plan beside the conversation ---------------------------------------------
// A plan the agent shows stays in view while the user talks about it: in a column on the right of
// the conversation, or above its box on a phone and in a narrow window. The agent's revision replaces
// it in place, and it goes once the turn that carries it out has ended. Talking in the box turns the
// waiting plan down and gives the agent the words, so there is nothing to cancel first.

const PLANS_STORE = "unimatrix.plans";
const PLANS_KEPT = 40;
const PLAN_STATES = { waiting: "Waiting for you", revising: "Being revised", carrying: "Carrying out" };
// Each conversation's last plan, and a fingerprint of each plan it showed, kept across restarts where storage allows.
const plans = (() => {
  try { return JSON.parse(localStorage.getItem(PLANS_STORE) ?? "{}") ?? {}; } catch { return {}; }
})();

function keepPlans() {
  const ids = Object.keys(plans).sort((a, b) => (plans[b].at ?? 0) - (plans[a].at ?? 0));
  for (const id of ids.slice(PLANS_KEPT)) delete plans[id];
  try { localStorage.setItem(PLANS_STORE, JSON.stringify(plans)); } catch { /* kept for this run only */ }
}

/** Remembers the plan a conversation waits on. */
function notePlan(card) {
  if (card.ask?.kind !== "plan") return;
  const known = plans[card.id];
  // Proceed on its way leaves it proceeded, though the plan is still asked until the machine answers.
  if (known?.text === card.ask.plan && (!known.proceeded || acting.get(card.id) === "proceed")) return;
  const seen = [...new Set([fingerprint(card.ask.plan), ...(known?.seen ?? [])])].slice(0, 12);
  plans[card.id] = { text: card.ask.plan, proceeded: false, at: Date.now(), seen };
  keepPlans();
}

/** The plan to show with a conversation, and how it stands, or null. */
function currentPlan(card) {
  if (card.ask?.kind === "plan") return { text: card.ask.plan, state: "waiting" };
  const known = plans[card.id];
  if (!known || !IN_MOTION.includes(card.stage)) return null;
  return { text: known.text, state: known.proceeded ? "carrying" : "revising" };
}

/** Whether a message is one of the plans its conversation showed, which the chat folds to a line. */
function isPlanMessage(card, message) {
  if (message.role !== "project_agent") return false;
  if (card.ask?.kind === "plan" && card.ask.plan === message.text) return true;
  return (plans[card.id]?.seen ?? []).includes(fingerprint(message.text));
}

function proceedPlan(card, plan) {
  if (plans[card.id]) Object.assign(plans[card.id], { proceeded: true, at: Date.now() });
  keepPlans();
  act("proceed", plan, card);
}

function cancelPlan(card) {
  delete plans[card.id];
  keepPlans();
  act("cancel", "", card);
}

/**
 * The plan above the box: how it stands, its first line, and Proceed while it waits. A tap opens it whole. It is one
 * line on a desktop. On a phone a waiting plan's buttons have a row of their own under its first line.
 */
function planBar(card, plan) {
  const waiting = plan.state === "waiting";
  const owner = ownsProject(card.project_id);
  // A plan its Director answers says who has it, and Proceed stays beside it.
  const held = waiting && heldBy(card);
  return h("div", { class: "send-panel plan-bar", id: "plan-panel", "data-state": held ? "held" : plan.state },
    h("button", { class: "plan-bar-open", "aria-label": "Open the plan", onClick: () => showPlan(card, plan.text) },
      h("span", { class: "pill plan" }, "Plan"),
      h("span", { class: "plan-gist truncate", id: "plan-gist" }, planGist(plan.text)[0] ?? ""),
      // A plan this App can't decide on says whom it waits for beside it instead.
      (waiting && !mayDecide(card)) || held ? null : h("span", { class: `plan-state ${plan.state}`, id: "plan-state" }, PLAN_STATES[plan.state])),
    held ? heldWith(card) : null,
    waiting ? h("div", { class: "plan-bar-acts" },
      h("button", { class: "btn", id: "later-plan", ...decidingLook(card), "data-action": "later", "data-tip": "Puts this plan on the board, in To do, for later", onClick: () => laterPlan(card, plan.text) }, "Later"),
      owner ? scheduleButton(card, plan.text) : null,
      !mayDecide(card) ? waitsFor(card.project_id, false, onlyOwnerWrites(card))
        : h("button", { class: `btn ${card.plan_schedule && owner ? "" : "primary"}`, id: "proceed", ...decidingLook(card), "data-action": "proceed", "data-tip": "Lets it carry out this plan now. To change it, say so in the box.", onClick: () => proceedPlan(card, plan.text) }, "Proceed")) : null);
}

/** Schedule beside a plan's Proceed: the blue one when the plan proposes its times, which it then runs at. */
function scheduleButton(card, plan, tile = false) {
  const proposed = card.plan_schedule;
  return h("button", {
    class: `btn ${proposed ? "primary" : ""}`, id: tile ? null : "schedule-plan", ...decidingLook(card), "data-action": "schedule", "data-project": tile ? targetOf(card).projectName : null,
    "data-tip": proposed ? scheduleWords(proposed) : "Sets when it runs", onClick: () => schedulePlan(card, plan),
  }, "Schedule");
}

/**
 * The plan whole, in the sheet a Home badge opens: with Proceed and Cancel while it waits, else
 * with how it stands. An earlier plan of the conversation shows as it was.
 */
function showPlan(card, text) {
  const plan = currentPlan(card);
  if (plan?.text === text && plan.state === "waiting" && card.ask?.kind === "plan") { openAsk(waitingOn(card)[0]); return; }
  const stands = plan?.text === text ? PLAN_STATES[plan.state] : "An earlier plan";
  openSheet("Plan", h("div", { class: "ask-sheet", id: "plan-sheet", "data-card": card.id },
    h("div", { class: "ask-sheet-title muted truncate" }, `${card.title} · ${stands}`),
    h("div", { class: "plan-whole md selectable" }, markdown(text))),
    h("div", { class: "sheet-actions" }, h("button", { class: "btn", id: "plan-sheet-close", onClick: closeSheet }, "Close")));
}

/** Cancel can't be undone, so it asks first. Keep leaves the plan waiting. */
function confirmCancelPlan(card) {
  openSheet("Cancel this plan?",
    h("div", { class: "sheet-actions" },
      h("button", { class: "btn", id: "keep-plan", onClick: closeSheet }, "Keep"),
      h("button", { class: "btn danger", id: "confirm-cancel-plan", "data-action": "confirm-cancel-plan", onClick: () => { closeSheet(); cancelPlan(card); } }, "Cancel plan")));
}

/** The agent's plan, whole or by its first lines, which open it whole. Proceed signs that plan. */
function planPanel(card, ask, tile = false, whole = false) {
  const project = tile ? targetOf(card).projectName : null;
  const owner = ownsProject(card.project_id);
  return h("div", { class: "send-panel ask-panel", id: tile ? null : "plan-panel", "data-ask": ask.id },
    askHead(card, tile),
    whole ? h("div", { class: "plan-whole md selectable" }, markdown(ask.plan))
      : h("button", { class: "plan-gist", "data-action": "open-plan", "data-project": project, "data-tip": "Opens the whole plan", onClick: () => openAsk(card) }, planGist(ask.plan).map((line) => h("span", {}, line))),
    h("div", { class: "panel-actions plan-actions" },
      heldBy(card) ? heldWith(card, tile) : null,
      h("button", { class: "btn", id: tile ? null : "cancel-plan", ...decidingLook(card), "data-action": "cancel-plan", "data-project": project, "data-tip": "Drops this plan. The agent waits for your next message.", onClick: () => confirmCancelPlan(card) }, "Cancel"),
      h("button", { class: "btn", id: tile ? null : "later-plan", ...decidingLook(card), "data-action": "later", "data-project": project, "data-tip": "Puts this plan on the board, in To do, for later", onClick: () => laterPlan(card, ask.plan) }, "Later"),
      owner ? scheduleButton(card, ask.plan, tile) : null,
      !mayDecide(card) ? waitsFor(card.project_id, tile, onlyOwnerWrites(card))
        : h("button", { class: `btn ${card.plan_schedule && owner ? "" : "primary"}`, id: tile ? null : "proceed", ...decidingLook(card), "data-action": "proceed", "data-project": project, "data-tip": "Lets it carry out this plan. To change it, say so in a message.", onClick: () => proceedPlan(card, ask.plan) }, "Proceed")));
}

/** Something the agent may not run by itself. */
function permissionPanel(card, ask, tile = false) {
  const project = tile ? targetOf(card).projectName : null;
  const trust = asksTrust(ask);
  // Leave to use a secret lasts the turn, or the conversation; the agent never sees a value through it.
  const tips = ask.secret
    ? { always: "Allows it for the rest of this conversation without asking", allow: "Allows it until this turn ends" }
    : { always: "Allows this, and the same kind of thing for the rest of this conversation without asking", allow: null };
  const permit = (allow, always = false) => act("permit", JSON.stringify({ ask: ask.id, allow, ...(always ? { always } : {}) }), card);
  const head = [askHead(card, tile, tile ? [] : turnParts(card)), h("div", { class: "permission-action selectable", id: tile ? null : "permission-action" }, ask.action)];
  if (!mayDecide(card)) return h("div", { class: "send-panel ask-panel", id: tile ? null : "permission-panel", "data-ask": ask.id }, head, h("div", { class: "panel-actions" }, waitsFor(card.project_id, tile, onlyOwnerWrites(card))));
  return h("div", { class: "send-panel ask-panel", id: tile ? null : "permission-panel", "data-ask": ask.id },
    head,
    h("div", { class: "panel-actions" },
      h("button", { class: "btn", id: tile ? null : "deny", ...decidingLook(card), "data-action": "deny", "data-project": project, onClick: () => permit(false) }, trust ? "Leave off" : "Deny"),
      ask.id.startsWith("board-") || trust || !ownsProject(card.project_id) ? null : h("button", { class: "btn", id: tile ? null : "always", ...decidingLook(card), "data-action": "always", "data-project": project, "data-tip": tips.always, onClick: () => permit(true, true) }, "Always"),
      h("button", { class: "btn primary", id: tile ? null : "allow", ...decidingLook(card), "data-action": "allow", "data-project": project, "data-secret": ask.secret ?? null, "data-tip": tips.allow, onClick: () => permit(true) }, trust ? "Trust" : "Allow")));
}

// Keys 1 to 9 pick an option, unless the user is typing.
document.addEventListener("keydown", (event) => {
  if (event.ctrlKey || event.metaKey || event.altKey || /^(INPUT|TEXTAREA|SELECT)$/.test(event.target.tagName)) return;
  if (/^[1-9]$/.test(event.key)) document.getElementById(`question-option-${event.key}`)?.click();
});

boot().then(openTappedCard);
window.__TAURI__.event?.listen("activity", ({ payload }) => {
  if (!state.session?.demo) takeActivity(payload);
});

// A machine says when one of its Cards has changed, so the page looks again at once.
// The timer is only for what no note tells: a machine that has gone quiet, or come back.
// Every look goes through the Task Hub to every machine, so it is not often.
window.__TAURI__.event?.listen("changed", () => { if (inside()) loadAll(); });
// Copies of images arrived on this device, or were cleaned out of it.
window.__TAURI__.event?.listen("files", () => { if (inside()) loadFiles(); });
// A newer version is out, its download goes on, or the switch for it was turned, here or in the Bridge Service.
window.__TAURI__.event?.listen("update", readUpdate);
setInterval(() => { if (inside()) loadAll(); }, 30000);
// What the agents are doing is asked for only while it is shown (see loadActivity).
setInterval(loadActivity, LIVE_EVERY);
setInterval(loadUsage, USAGE_EVERY);
setInterval(tickLive, 1000);
// Whether the screen stays on follows the agents' work too, which no press tells.
setInterval(holdAwake, 1000);
// Back on screen, possibly from a tapped notification: open its Card, and show what is current.
// The Task Hub is given the push token again, as notifications may have been switched on meanwhile.
window.__TAURI__.event?.listen("resumed", () => { openTappedCard(); if (inside()) loadAll(); loadUsage(); if (state.pushAsked) registerAlerts(); });
// Back in front with a room open, what came in it meanwhile is read.
const readOnReturn = () => { if (readOpenRoom()) paint(); };
addEventListener("focus", readOnReturn);
document.addEventListener("visibilitychange", () => {
  if (document.visibilityState !== "visible") {
    watchLive();
    return;
  }
  readOnReturn();
  live.at = 0;
  loadActivity();
  openTappedCard();
  loadUsage();
  readUpdate();
  if (state.pushAsked) registerAlerts();
});
