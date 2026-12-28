// The board: each project's cards of work, from a rough idea to done. A card's notes are the user's
// words, spoken or typed. An idea keeps only its notes until Brief it, when its machine writes the
// brief with Opus and it goes to To do. The cards put in Next start together with Start, as one task
// in one conversation that carries out their briefs at once, and move themselves to Done when that
// work is finished. Agents read and edit their project's board too. A card put on a schedule leaves the board
// for the Scheduled page (scheduled.js), and each of its runs shows here in In progress, then Done.

const LANE_NAMES = { ideas: "Ideas", todo: "To do", next: "Next", scheduled: "Scheduled", in_progress: "In progress", done: "Done" };
const BOARD_LANES = ["ideas", "todo", "next", "in_progress", "done"];
/**
 * What a card the Director handed out says of it while its agent is neither at work nor asking: that it waits its
 * turn in Next, or waits on In progress for the Director's review or the owner's. Null where the board says of it
 * what it says of any card, such as once it is done, or while the agent of a card the owner took over works.
 */
function directedStatus(task) {
  if (task.directed === "waiting" && task.lane === "next") return "Queued by the Director";
  if (task.lane !== "in_progress" || ["running", "queued"].includes(task.stage) || turnWaits(task.card_id)) return null;
  return { review: "In review", owner: "Yours to review" }[task.directed] ?? null;
}
/** A card's column by name, and a card on In progress that waits for a review as In review. */
const laneName = (task) => (task.lane === "in_progress" && directedStatus(task) ? "In review" : LANE_NAMES[task.lane]);
const BOARD_PROJECT = "unimatrix.board-project";
// Looked at again this often while a brief is written or a card is at work, and the Board is on screen.
const BOARD_EVERY = 3000;

// `when` holds the times being set on a card's sheet, by card, until Schedule; `scheduling` is the card whose
// sheet shows them before it is on a schedule. `opening` is the card whose sheet a conversation's link waits for.
const board = { projectId: null, tasks: null, lane: "todo", asking: false, at: 0, drafts: {}, openTask: null, opening: null, error: "", pending: new Map(), unsent: new Map(), mark: 0, when: {}, scheduling: null };

/**
 * A press on the board shows at once and its control turns grey until the machine answers: `board.pending`
 * holds it by its key (a card's id, "new", "start" or "clean"), and the builders read it, so a repaint keeps
 * the grey. A second press of the same key does nothing. `board.mark` moves when a press is made and again
 * when it settles, so a read whose flight overlapped it, set out before or during it, is thrown away and
 * asked again. The board is read once more when it settles.
 */
async function boardPress(key, work) {
  key ??= Symbol("note");
  if (board.pending.has(key)) return null;
  board.pending.set(key, true);
  board.mark++;
  showBoard();
  try {
    return await work();
  } finally {
    board.pending.delete(key);
    board.mark++;
    showBoard();
    loadBoard(true);
    loadScheduled(true);
    if (state.taskHistory !== null || state.view === "history") loadTaskHistory(true);
  }
}

const boardPending = (key) => board.pending.has(key);

const nextLockKey = (projectId) => `next-lock:${projectId}`;

/** Only machines that list the boolean support the press. A member who can only plan sees the hold too. */
function nextLockFor(projectId) {
  const project = state.projects.find((one) => one.id === projectId);
  const supported = typeof project?.next_locked === "boolean";
  return {
    supported, locked: project?.next_locked === true, pending: boardPending(nextLockKey(projectId)),
    control: supported && project.role !== "plan",
  };
}

function startsHeld(projectId) {
  const { locked, pending } = nextLockFor(projectId);
  return locked || pending;
}

/** Draws again what a press changed: the card's sheet, and the board under it. */
function showBoard() {
  refreshTaskSheet();
  if ((state.view === "board" || state.view === "scheduled" || state.view === "history") && !state.openCard && !board.dragging && mainSignature() !== shell.mainSignature) paintMain(false);
}

/** Every card this page holds: the board's project's, those on a schedule, and card history. */
const knownTasks = () => [...(board.tasks ?? []), ...(state.scheduled ?? []), ...(state.taskHistory ?? [])];

/** The page's own copy of a card, which a press changes, or the copy it was drawn from. */
const heldTask = (task) => knownTasks().find((candidate) => candidate.id === task.id) ?? task;

function takeTask(changed) {
  board.tasks = (board.tasks ?? []).map((candidate) => candidate.id === changed.id ? changed : candidate);
  // A card on a schedule is listed there while it is, and leaves the list when it is moved off it.
  if (state.scheduled) state.scheduled = state.scheduled.map((candidate) => candidate.id === changed.id ? changed : candidate).filter((candidate) => candidate.lane === "scheduled");
  if (state.taskHistory) state.taskHistory = state.taskHistory.map((candidate) => candidate.id === changed.id ? changed : candidate);
}

function boardProject() {
  if (!board.projectId) {
    try { board.projectId = localStorage.getItem(BOARD_PROJECT); } catch {}
  }
  if (!state.projects.some((project) => project.id === board.projectId)) board.projectId = state.projects[0]?.id ?? null;
  return state.projects.find((project) => project.id === board.projectId) ?? null;
}

/** Shows a project's board next, without drawing anything now. */
function chooseBoardProjectQuietly(id) {
  board.projectId = id;
  board.tasks = null;
  board.error = "";
  try { localStorage.setItem(BOARD_PROJECT, id); } catch {}
}

function chooseBoardProject(id) {
  board.projectId = id;
  board.tasks = null;
  board.error = "";
  try { localStorage.setItem(BOARD_PROJECT, id); } catch {}
  paintMain(false);
  loadBoard(true);
}

/** Reads the chosen project's board from its machine. `now` asks even if it was asked a moment ago. */
async function loadBoard(now = false) {
  const project = boardProject();
  if (!project) return;
  // Asked again once the look under way is back, so a project chosen meanwhile is read too. Whoever asks
  // meanwhile is answered when the cards are here.
  if (board.asking) {
    board.again = board.again || now;
    return new Promise((done) => (board.waiting ??= []).push(done));
  }
  if (!now && Date.now() - board.at < 1500) return;
  board.asking = true;
  board.at = Date.now();
  const mark = board.mark;
  try {
    const tasks = await api("GET", `/v1/projects/${project.id}/tasks`);
    // Another project chosen while this one was read: its own look follows. One that crossed a press is
    // older than what the press showed: it is asked again once no press is on its way.
    const crossed = board.tasks !== null && (board.mark !== mark || board.pending.size > 0);
    if (board.projectId === project.id && !crossed) board.tasks = tasks;
    if (crossed && !board.pending.size) board.again = true;
    board.error = "";
  } catch (error) {
    // A Bridge Service from before the board answers that it has no such page.
    board.error = String(error).includes("(404)") ? `Update the Bridge Service on ${project.machine_name} to use the board here.` : String(error);
  } finally {
    board.asking = false;
  }
  if (board.again || board.projectId !== project.id) {
    board.again = false;
    return loadBoard(true);
  }
  // Drawn again only when what it shows changed, and never under a card being dragged.
  if (state.view === "board" && !state.openCard && !board.dragging) {
    if (document.querySelector(".scrim")) refreshTaskSheet();
    if (mainSignature() !== shell.mainSignature) paintMain(false);
  }
  for (const done of board.waiting?.splice(0) ?? []) done();
}

/** Everything the board shows, so it is drawn again when any of it changes: the cards, an error, the column
 *  on a phone, each action in plain words and how long ago a card finished. Tooltips and moods update in place. */
function boardLook() {
  const tasks = board.tasks ?? [];
  const stepShown = (task) => {
    const item = state.activity.find((item) => item.card_id === task.card_id);
    return stepOf(item) ? onceWords(currentAction(item)) : "";
  };
  return [board.projectId, nextLockFor(board.projectId), board.error, board.lane, JSON.stringify(board.tasks), [...board.pending.keys()].filter((key) => typeof key === "string"),
    tasks.map((task) => task.lane === "in_progress" ? [turnWaits(task.card_id), stepShown(task)]
      : task.lane === "done" && task.done_at ? ago(task.done_at) : "")];
}

// While a brief is being written or a card is at work, the Board looks again every few seconds.
setInterval(() => {
  if (state.openCard || document.visibilityState !== "visible") return;
  if (state.view === "board" && (board.tasks ?? []).some((task) => task.briefing || task.lane === "in_progress")) loadBoard(true);
  // A card made on the Scheduled page waits there for its brief, and the times its writer proposes.
  if (state.view === "scheduled" && board.openTask && knownTasks().some((task) => task.id === board.openTask && task.briefing)) loadBoard(true);
}, BOARD_EVERY);

const taskGist = (task) => {
  const lines = (task.brief || "").split("\n").map((line) => line.trim()).filter(Boolean);
  const line = lines.find((text) => !text.startsWith("#")) ?? lines[0] ?? task.notes.at(-1)?.text ?? "";
  return line.replace(/^[#*\-\s]+/, "").replace(/[*`_]/g, "");
};

function boardView() {
  const first = nothingToWorkOn();
  if (first || !state.loaded) {
    return h("main", { class: "page" }, phoneBar({ title: "Board" }), h("div", { class: "narrow" }, h("div", { class: "heading" }, h("h1", {}, "Board")), first));
  }
  const project = boardProject();
  if (board.tasks === null && !board.error) loadBoard();
  const picker = choicePicker("board-project", state.projects.map((candidate) => ({ id: candidate.id, label: candidate.name })), project?.id, chooseBoardProject, "Project");
  const head = h("div", { class: "board-head" },
    h("div", { class: "board-title" }, picker),
    h("button", { class: "btn primary", id: "new-task", onClick: () => openNewTask(project) }, "New card"));
  const tasksIn = (lane) => (board.tasks ?? []).filter((task) => task.lane === lane);
  // Next can be locked before the first card arrives, also on a phone.
  const lock = nextLockFor(project.id);
  const lanes = state.phone ? BOARD_LANES.filter((lane) => tasksIn(lane).length || (lane === "next" && (lock.control || lock.locked))) : BOARD_LANES;
  const columns = state.phone && !lanes.length
    ? h("div", { class: "empty-state muted", id: "board-empty" }, "No cards")
    : h("div", { class: `board-lanes ${state.phone ? "sections" : ""}`, id: "board", "data-scroll": `board:${board.projectId}` }, lanes.map((lane) => boardLane(lane, tasksIn(lane), project, lock)));
  return h("main", { class: "page board-page" }, phoneBar({ title: "Board" }),
    h("div", { class: "board-wrap" },
      head,
      board.error ? h("div", { class: "notice", role: "alert", id: "board-error" }, board.error) : null,
      board.tasks === null ? (board.error ? null : h("div", { class: "empty-state muted loading", role: "status" }, "Loading")) : columns));
}

/** Start, at the head of Next: every card there, as one task. Waits while a brief there is being written. */
function startButton(tasks) {
  // Starting runs the work, which someone invited only to plan leaves to the project's owner.
  const projectId = tasks[0].project_id;
  if (roleOf(projectId) === "plan") return waitsFor(projectId, true);
  const writing = tasks.some((task) => task.briefing);
  return h("button", {
    class: "btn primary lane-start", id: "start-next", disabled: writing || startsHeld(projectId),
    "data-tip": writing ? "A brief in Next is being written" : tasks.length > 1 ? `Starts these ${tasks.length} cards as one task` : "Starts this card",
    onClick: () => startNext(projectId), ...pressedLook(boardPending("start")),
  }, "Start");
}

function nextLockButton(project, lock) {
  const action = lock.locked ? "Unlock" : "Lock";
  return h("button", {
    class: "link-btn lane-lock", id: "lock-next", "aria-label": `${action} Next`,
    "data-tip": lock.locked ? "Let queued work start in order." : "Hold new starts in Next. Work already started continues.",
    onClick: () => changeNextLock(project, !lock.locked), ...pressedLook(lock.pending),
  }, action);
}

function boardLane(lane, tasks, project, lock) {
  // The cards of one task sit together in In progress.
  if (lane === "in_progress") tasks = [...tasks].sort((a, b) => String(a.card_id).localeCompare(String(b.card_id)) || a.position - b.position);
  // Start takes the cards in Next that are the owner's: those the Director handed out start in their turn.
  const startable = lane === "next" ? tasks.filter((task) => !task.directed) : [];
  const next = lane === "next";
  const column = h("section", { class: "lane", "data-lane": lane, "aria-label": LANE_NAMES[lane],
    "data-locked": next && lock.supported ? String(lock.locked) : null },
    h("div", { class: "lane-head" }, h("h2", {}, LANE_NAMES[lane]), h("span", { class: "lane-count" }, tasks.length || ""),
      next && lock.locked ? h("span", { class: "lane-locked" }, "Locked") : null,
      next && (lock.control || startable.length) ? h("div", { class: "lane-actions" },
        lock.control ? nextLockButton(project, lock) : null,
        startable.length ? startButton(startable) : null) : null,
      lane === "done" && tasks.length ? h("button", { class: "lane-clean", id: "clean-done", "aria-label": "Clean up Done", "data-tip": "Move all done cards to History", onClick: confirmCleanDone, ...pressedLook(boardPending("clean")) }, icon("trash", 16)) : null),
    h("div", { class: "lane-cards", "data-scroll": `board:${board.projectId}:${lane}` }, lane === "next" ? nextCards(tasks) : tasks.map(taskTile)));
  // A card is dropped anywhere but In progress, which is reached by starting Next.
  if (!state.phone && lane !== "in_progress") {
    column.addEventListener("dragover", (event) => { if (board.dragging) { event.preventDefault(); column.classList.add("over"); } });
    column.addEventListener("dragleave", (event) => { if (!column.contains(event.relatedTarget)) column.classList.remove("over"); });
    column.addEventListener("drop", (event) => { event.preventDefault(); column.classList.remove("over"); dropTask(lane, column, event.clientY); });
  }
  return column;
}

/**
 * Next in the order it runs: the owner's own cards, then the Director's batch by batch, with a thin line between
 * one batch and the next. The cards of a batch run side by side.
 */
function nextCards(tasks) {
  const order = (task) => (task.directed ? task.batch ?? Number.MAX_SAFE_INTEGER : 0);
  const sorted = [...tasks].sort((a, b) => order(a) - order(b) || a.position - b.position);
  return sorted.flatMap((task, index) => {
    const before = sorted[index - 1];
    const next = before?.directed && task.directed && task.batch != null && before.batch !== task.batch;
    return next ? [h("div", { class: "lane-batch", role: "separator", "data-batch": task.batch, "aria-label": `Batch ${task.batch}`, "data-tip": `Batch ${task.batch}` }), taskTile(task)] : [taskTile(task)];
  });
}

/**
 * What a card the Director queued waits for: the cards it names that are not merged yet, or else its batch. Nothing once
 * those are merged, or for a card that names none: a free place is all it waits for then.
 */
function turnTip(task) {
  if (!task.after) return task.batch != null ? `Batch ${task.batch}` : null;
  const titles = task.after.map((id) => board.tasks.find((other) => other.id === id)?.title).filter(Boolean);
  return titles.length ? `After ${titles.join(", ")}` : null;
}

// What a phone's row says of a card in place of its longest words, so its title keeps the room. Its label and its
// tooltip have them whole.
const ROW_STATUS = { "Queued by the Director": "Queued", "Yours to review": "To review", "Writing the brief…": "Briefing", "Needs your check": "Needs check" };

/** Whether a card waits for the owner's check because someone who may only plan wrote or changed it. */
function awaitsPlanCheck(task) {
  const project = state.projects.find((candidate) => candidate.id === task.project_id);
  return Boolean(project?.director && ["ideas", "todo", "next"].includes(task.lane) && !task.directed && !task.archived_at && task.needs_check && !task.checked);
}

function planCheckTip(task) {
  return ownsProject(task.project_id)
    ? "Changed by someone who may only plan. Check it before the Director can run it"
    : `Changed by someone who may only plan. ${ownerOf(task.project_id)} checks it before the Director can run it`;
}

function taskTile(task) {
  const live = task.lane === "in_progress" ? state.activity.find((item) => item.card_id === task.card_id) : null;
  const directed = directedStatus(task);
  // Its conversation waiting for the user, such as on a plan, comes before the step that finished it. One whose
  // work waits for a review waits for the reviewer.
  const waits = !directed && task.lane === "in_progress" && (task.stage === "your_turn" || turnWaits(task.card_id));
  const step = stepOf(live);
  const running = task.lane === "in_progress" && task.stage === "running" && !waits;
  const action = step && onceWords(currentAction(live));
  const needsCheck = awaitsPlanCheck(task);
  const planStatus = needsCheck ? (ownsProject(task.project_id) ? "Needs your check" : `Waits for ${ownerOf(task.project_id)}`) : "";
  const status = directed ?? (task.lane === "in_progress" && state.phone ? (waits ? "Waiting" : task.stage === "queued" ? "Queued" : action || "Working")
    : task.lane === "in_progress"
    ? (waits ? "Waiting for you" : task.stage === "queued" ? "Queued" : action ? groupWords({ once: action, count: 1 }) : "Working…")
    : task.lane === "done" && task.done_at ? `Done ${ago(task.done_at)}`
    : task.briefing ? "Writing the brief…"
    : planStatus);
  const short = state.phone ? ROW_STATUS[status] : null;
  const more = task.directed === "waiting" ? turnTip(task) : running && step ? workTip(live, step) : (!task.briefing && needsCheck ? planCheckTip(task) : null);
  // A card being changed, or started with Next, is grey until its machine answers.
  const pressed = boardPending(task.id) || (task.lane === "next" && !task.directed && boardPending("start"));
  const tile = h("div", {
    class: "task", role: "button", tabindex: "0", "aria-busy": pressed ? "true" : null,
    "data-task": task.id, "data-title": task.title, "data-lane": task.lane, "data-directed": task.directed ?? null, "data-batch": task.batch ?? null, "data-after": task.after?.join(" ") ?? null, "data-needs-check": needsCheck ? "true" : null, draggable: !state.phone && task.lane !== "in_progress" ? "true" : null,
    onClick: () => openTask(task),
    onKeydown: (event) => { if (event.key === "Enter") openTask(task); },
  },
    h("div", { class: "task-head" }, state.phone && running ? h("span", { class: "dot blue pulse" }) : null, h("span", { class: "task-title" }, task.title), checkButton(task)),
    taskGist(task) && taskGist(task) !== task.title ? h("div", { class: "task-gist" }, taskGist(task)) : null,
    task.problem ? h("div", { class: "task-problem", "data-tip": task.problem }, task.problem) : null,
    status ? h("div", { class: `task-status ${task.lane === "in_progress" ? "live" : ""}`, "aria-label": short ? status : null,
      "data-live": running && step && !directed ? liveKey(live) : null, "data-lines": "", "data-tip": short ? [status, more].filter(Boolean).join(". ") : more },
      // On a desktop its agent's small orb says how it stands.
      task.lane === "in_progress" && !state.phone ? taskOrb(task, { waits, running, live, step }) : null,
      h("span", { class: "truncate" }, short ?? status)) : null);
  tile.addEventListener("dragstart", (event) => { board.dragging = task; event.dataTransfer.effectAllowed = "move"; event.dataTransfer.setData("text/plain", task.id); tile.classList.add("dragging"); });
  tile.addEventListener("dragend", () => { board.dragging = null; tile.classList.remove("dragging"); });
  return tile;
}

/**
 * Whether a card takes the owner's check: one on a board whose project has a Director, waiting in Ideas, To do or
 * Next, and not handed out yet. The Director's own cards need none unless someone who may only plan changed them.
 */
function checkable(task) {
  const project = state.projects.find((candidate) => candidate.id === task.project_id);
  if (!project?.director || !ownsProject(task.project_id) || !["ideas", "todo", "next"].includes(task.lane) || task.directed) return false;
  if (task.needs_check) return true;
  return !state.cards.some((card) => card.id === task.origin_card_id && isDirector(card));
}

/** The check on a card: tapped, the project's Director may run it; tapped again, it only suggests it. */
function checkButton(task) {
  if (!checkable(task)) return null;
  const on = Boolean(task.checked);
  return h("button", {
    class: `task-check ${on ? "on" : ""}`, "data-action": "approve", "data-task": task.id, "aria-pressed": String(on),
    "aria-label": on ? "Checked for the Director" : "Check for the Director",
    "data-tip": on ? "The Director may run this card" : task.needs_check ? "Changed by someone who may only plan. Check it before the Director can run it" : "Check it for the Director to run",
    onClick: (event) => { event.stopPropagation(); checkTask(task, !on); },
    onKeydown: (event) => event.stopPropagation(),
    ...pressedLook(boardPending(`check:${task.id}`)),
  }, icon(on ? "circleCheck" : "circle", 20));
}

// A list requested before or during a press must not undo either its confirmation or its rollback.
// boardPress advances board.mark once more when it settles, so the first later list is authoritative.
const pendingNextLocks = new Map();

function withPendingNextLocks(projects, mark) {
  return projects.map((project) => {
    const change = pendingNextLocks.get(project.id);
    if (!change || change.machine !== project.machine_id) return project;
    if (mark > change.through) {
      pendingNextLocks.delete(project.id);
      return project;
    }
    return { ...project, next_locked: change.locked };
  });
}

/** Sign the state shown on this project's button. A different project can be open when the answer comes. */
async function changeNextLock(project, locked) {
  const current = boardProject();
  const lock = nextLockFor(project.id);
  if (current?.id !== project.id || current.machine_id !== project.machine_id || !lock.control || lock.pending || lock.locked === locked || mayNotSendTo(project.machine_id)) return;
  await boardPress(nextLockKey(project.id), async () => {
    const change = { machine: project.machine_id, locked, through: Infinity };
    pendingNextLocks.set(project.id, change);
    const show = (value) => {
      change.locked = value;
      state.projects = state.projects.map((one) => one.id === project.id && one.machine_id === change.machine ? { ...one, next_locked: value } : one);
      showBoard();
    };
    show(locked);
    try {
      await invoke("set_next_locked", {
        projectId: project.id, machineId: project.machine_id, projectName: project.name, machineName: project.machine_name, locked,
      });
      if (!await untilNextLocked(project, locked)) {
        show(lock.locked);
        toast(`${project.machine_name} did not confirm the change to Next for ${project.name}.`);
      }
    } catch (error) {
      show(lock.locked);
      toast(error);
    } finally {
      change.through = board.mark;
    }
  });
  loadAll();
}

/** The POST queues a press. Only a fresh project listing confirms that the machine applied it. */
async function untilNextLocked(project, locked) {
  let timer;
  const timeout = new Promise((resolve) => { timer = setTimeout(() => resolve(null), 6000); });
  try {
    for (let tries = 0; tries < 12; tries++) {
      if (tries) await new Promise((resolve) => setTimeout(resolve, 500));
      const listed = await Promise.race([api("GET", "/v1/projects"), timeout]);
      if (!listed) break;
      const found = listed.find((one) => one.id === project.id && one.machine_id === project.machine_id);
      if (found?.next_locked === locked) return true;
    }
    return false;
  } finally {
    clearTimeout(timer);
  }
}

/** Checks a card for the Director, or takes the check back, with the owner's signed press. It shows at once. */
function checkTask(task, checked) {
  const project = state.projects.find((candidate) => candidate.id === task.project_id);
  if (!project || mayNotSendTo(project.machine_id)) return;
  return boardPress(`check:${task.id}`, async () => {
    const held = heldTask(task);
    const was = held.checked;
    held.checked = checked;
    showBoard();
    try {
      await invoke("set_card_check", {
        projectId: project.id, machineId: project.machine_id, projectName: project.name, machineName: project.machine_name,
        taskId: task.id, title: held.title, brief: held.brief, checked,
      });
      const taken = await untilChecked(held, checked);
      if (taken !== true) {
        held.checked = was;
        toast(taken || `Sent to ${project.machine_name}, which has not taken the check yet.`);
      }
    } catch (error) {
      held.checked = was;
      toast(error);
    }
  });
}

/** Waits a few seconds at most for the card's machine to list the check: true once it does, or why it refused. */
async function untilChecked(task, checked) {
  for (let tries = 0; tries < 12; tries++) {
    await new Promise((resolve) => setTimeout(resolve, tries ? 500 : 150));
    const tasks = await api("GET", `/v1/projects/${task.project_id}/tasks`).catch(() => null);
    const found = tasks?.find((one) => one.id === task.id);
    if (!found) continue;
    if (Boolean(found.checked) === checked) {
      takeTask(found);
      return true;
    }
    if (found.problem && found.problem !== task.problem) return found.problem;
  }
  return null;
}

/** The small orb of the agent carrying out a card in progress. */
function taskOrb(task, { waits, running, live, step }) {
  const project = state.projects.find((candidate) => candidate.id === task.project_id);
  const mood = moodOf({ offline: Boolean(project) && !projectOnline(project), waits, queued: task.stage === "queued", working: running || Boolean(live?.working), step });
  return miniOrb(mood, { projectId: task.project_id, cardId: task.card_id, live: live?.working ? live : null });
}

/** A card dropped in a column: it goes between the cards above and below where it was let go. */
async function dropTask(lane, column, y) {
  // The board's copy now, which a read during the drag may have replaced.
  const task = board.dragging && (board.tasks ?? []).find((candidate) => candidate.id === board.dragging.id);
  board.dragging = null;
  if (!task) return;
  // Next takes only a briefed card. An idea dropped in To do has its brief written there.
  if (lane === "next" && task.lane !== "next" && (!task.brief.trim() || task.briefing)) {
    toast(task.briefing ? "Its brief is being written. Move it once it is done." : "Brief it first.");
    return;
  }
  const brief = task.lane === "ideas" && lane === "todo" && !task.brief.trim();
  const others = [...column.querySelectorAll(".task")].filter((tile) => tile.dataset.task !== task.id);
  const below = others.findIndex((tile) => { const box = tile.getBoundingClientRect(); return y < box.top + box.height / 2; });
  const positionOf = (tile) => board.tasks.find((candidate) => candidate.id === tile?.dataset.task)?.position;
  const before = positionOf(others[(below < 0 ? others.length : below) - 1]);
  const after = positionOf(below < 0 ? null : others[below]);
  const position = before !== undefined && after !== undefined ? (before + after) / 2 : before !== undefined ? before + 1 : after !== undefined ? after - 1 : 1;
  if (await changeTask(task, { lane, position }) && brief) await briefTask(task);
}

/** Asks the card's machine to write its brief from its notes. An idea goes to To do once it has one. It shows
 *  as being written at once. */
function briefTask(task) {
  return boardPress(task.id, async () => {
    const held = heldTask(task);
    const was = held.briefing;
    held.briefing = true;
    showBoard();
    try {
      takeTask(await api("POST", `/v1/projects/${task.project_id}/tasks/${task.id}/brief`));
    } catch (error) {
      held.briefing = was;
      toast(error);
    }
  });
}

/** Moves or renames a card. It changes here at once, and back if its machine refuses. */
function changeTask(task, change) {
  return boardPress(task.id, async () => {
    const held = heldTask(task);
    const before = Object.fromEntries(Object.keys(change).map((key) => [key, held[key]]));
    const settle = () => board.tasks?.sort((a, b) => a.position - b.position);
    Object.assign(held, change);
    settle();
    showBoard();
    try {
      const changed = await api("POST", `/v1/projects/${task.project_id}/tasks/${task.id}`, change);
      takeTask(changed);
      return changed;
    } catch (error) {
      Object.assign(held, before);
      settle();
      toast(error);
      return null;
    }
  });
}

/** Starts every card in Next as one task: the machine readies their conversation and what they say
 *  together, and the user signs a Proceed on that, which carries them out at once. */
async function startNext(projectId = board.projectId) {
  const project = boardProject();
  if (!project || project.id !== projectId || project.role === "plan" || startsHeld(projectId) || boardPending("start") || mayNotSendTo(project.machine_id)) return;
  closeSheet();
  await boardPress("start", async () => {
    try {
      const ready = await api("POST", `/v1/projects/${project.id}/tasks/start`);
      if (board.projectId !== projectId || startsHeld(projectId) || roleOf(projectId) === "plan") return;
      const card = ready.card;
      if (!state.cards.some((candidate) => candidate.id === card.id)) state.cards = [card, ...state.cards];
      await invoke("send_instruction", { cardId: card.id, action: "proceed", text: ready.text, ...targetOf(card), last: PART });
    } catch (error) {
      toast(error);
    } finally {
      loadAll();
    }
  });
}

// ---- a card's sheet -------------------------------------------------------------------

/**
 * A new card, in Ideas or To do. From the Scheduled page (`schedule`) it goes to To do on the project picked, where
 * its brief is written with the times it proposes, and its sheet opens with them, for Schedule.
 */
function openNewTask(project, { schedule = false } = {}) {
  if (!project) return;
  const title = h("input", { id: "new-task-title", placeholder: "Title", "aria-label": "Title", maxlength: "80" });
  const note = h("textarea", { id: "new-task-note", rows: "3", placeholder: schedule ? "What it should do, and when" : "What should change, and why", "aria-label": "First note" });
  const lane = { value: schedule ? "todo" : "ideas" };
  const lanes = h("div", { class: "task-form-lane" });
  const drawLanes = () => replace(lanes, schedule
    ? choicePicker("new-task-project", ownedProjects().map((candidate) => ({ id: candidate.id, label: candidate.name })), project.id, (id) => { project = state.projects.find((candidate) => candidate.id === id) ?? project; drawLanes(); }, "Project")
    : segmented([["ideas", "Ideas"], ["todo", "To do"]], lane.value, (value) => { lane.value = value; drawLanes(); }, { label: "Column" }));
  drawLanes();
  const error = h("div", { class: "notice", id: "new-task-error", hidden: true });
  // This sheet is never drawn again, so its Add shows the press itself.
  const adding = h("button", { class: "btn primary", id: "new-task-add", onClick: () => add() }, "Add");
  const add = () => boardPress("new", async () => {
    error.hidden = true;
    Object.assign(adding, { disabled: true });
    adding.setAttribute("aria-busy", "true");
    try {
      const made = await api("POST", `/v1/projects/${project.id}/tasks`, { title: title.value, note: note.value || null, lane: lane.value });
      if (schedule) {
        // Its board is the one read from now on, so its sheet follows its brief being written.
        if (board.projectId !== project.id) chooseBoardProjectQuietly(project.id);
        board.tasks = [...(board.tasks ?? []), made];
        board.scheduling = made.id;
        if (adding.isConnected) openTask(made);
        loadBoard(true);
        return;
      }
      board.tasks = [...(board.tasks ?? []), made];
      if (adding.isConnected) closeSheet();
    } catch (reason) {
      showNotice(error, reason);
    } finally {
      adding.disabled = false;
      adding.removeAttribute("aria-busy");
    }
  });
  openSheet(schedule ? "New scheduled card" : `New card for ${project.name}`, h("div", { class: "task-form" }, title, note, lanes), error,
    h("div", { class: "sheet-actions" },
      h("button", { class: "btn", id: "new-task-cancel", onClick: closeSheet }, "Cancel"),
      adding));
}

function openTask(task) {
  // The times shown before a card is on a schedule are for the card they were opened on.
  if (board.scheduling !== task.id) board.scheduling = null;
  board.openTask = task.id;
  loadModels();
  const project = state.projects.find((candidate) => candidate.id === task.project_id);
  openSheet(project?.name ?? "Card", taskSheet(task));
}

/** A card's sheet is drawn again when the card changes, such as when its brief is written, keeping the note being typed. */
function refreshTaskSheet() {
  const sheet = document.getElementById("task-sheet");
  if (!sheet || !board.openTask) return;
  const task = knownTasks().find((candidate) => candidate.id === board.openTask);
  if (!task) return;
  if (sheet.dataset.signature === taskSignature(task)) return;
  const box = sheet.querySelector("#task-note");
  const caret = box && document.activeElement === box ? [box.selectionStart, box.selectionEnd] : null;
  sheet.replaceWith(taskSheet(task));
  const again = document.getElementById("task-note");
  if (again && caret) { again.focus({ preventScroll: true }); again.setSelectionRange(...caret); }
}

/** What a card's sheet is drawn from, so it is drawn again when any of it changes, a recording too. */
const taskSignature = (task) => JSON.stringify([task.title, task.lane, task.brief, task.briefing, task.notes.length, task.problem, task.stage,
  task.done_at, task.archived_at, (task.sessions ?? []).length, task.run_harness ?? null, task.run_model ?? null, task.run_effort ?? null, (state.models ?? []).length, modelsReadAt,
  recording.active && recording.note?.id === task.id, dictation.noteFor === task.id, boardPending(task.id), boardPending("start"),
  (board.unsent.get(task.id) ?? []).length, task.schedule, task.approved, task.paused, task.next_at, board.scheduling === task.id, Boolean(board.when[task.id]),
  Boolean(task.checked), Boolean(task.needs_check), task.lane === "next" ? nextLockFor(task.project_id) : null]);

/** Adds a note, typed or spoken. It shows in the card's sheet at once, grey until its machine has it. */
function postNote(task, text, spoken) {
  const unsent = { text, spoken };
  const waiting = () => board.unsent.get(task.id) ?? [];
  return boardPress(null, async () => {
    board.unsent.set(task.id, [...waiting(), unsent]);
    refreshTaskSheet();
    try {
      takeTask(await api("POST", `/v1/projects/${task.project_id}/tasks/${task.id}/notes`, { text, spoken }));
      return true;
    } catch (error) {
      toast(error);
      return false;
    } finally {
      const left = waiting().filter((one) => one !== unsent);
      if (left.length) board.unsent.set(task.id, left); else board.unsent.delete(task.id);
    }
  });
}

function taskMetaLine(task) {
  const parts = [];
  let tip = null;
  if (awaitsPlanCheck(task)) {
    parts.push(ownsProject(task.project_id) ? "Needs your check" : `Waits for ${ownerOf(task.project_id)}`);
    tip = planCheckTip(task);
  }
  if (task.done_at) parts.push(`Done ${new Date(task.done_at * 1000).toLocaleString()}`);
  else if (task.archived_at) parts.push(`Deleted from ${LANE_NAMES[task.lane] ?? task.lane} · ${new Date(task.archived_at * 1000).toLocaleString()}`);
  if (task.archived_at && task.done_at) parts.push(`Archived ${ago(task.archived_at)}`);
  return parts.length ? h("div", { class: "task-meta", id: "task-meta", "data-tip": tip }, parts.join(" · ")) : null;
}

function taskSessionsBlock(task) {
  const sessions = (task.sessions ?? []).filter((session) => session.card_id || session.session_id);
  if (!sessions.length) return null;
  if (!task.archived_at && sessions.length <= 1) return null;
  return h("div", { class: "task-sessions", id: "task-sessions" },
    sessions.map((session) => {
      const label = session.title || (session.session_id ? `Session ${session.session_id.slice(0, 8)}` : "Conversation");
      const tip = [session.harness ? HARNESS[session.harness] ?? session.harness : null, session.session_id ? `Session ${session.session_id}` : null].filter(Boolean).join(" · ") || null;
      return session.card_id
        ? h("button", { class: "task-session-link", "data-tip": tip, onClick: () => { closeSheet(); openCard(session.card_id); } },
            session.harness ? harnessMark(session.harness, 13) : null,
            h("span", { class: "truncate" }, label))
        : h("span", { class: "task-session-link static", "data-tip": tip },
            session.harness ? harnessMark(session.harness, 13) : null,
            h("span", { class: "truncate" }, label));
    }));
}

function archivedTaskSheet(task, project, brief, notes) {
  const signature = taskSignature(task);
  const completed = Boolean(task.done_at);
  const pressed = pressedLook(boardPending(task.id));
  const primary = task.card_id
    ? h("button", { class: "btn primary", id: "task-open", onClick: () => { closeSheet(); openCard(task.card_id); } }, "Open")
    : null;
  return h("div", { class: "task-sheet", id: "task-sheet", "data-task": task.id, "data-signature": signature, "data-archived": "true" },
    h("div", { class: "task-sheet-head" },
      h("span", { class: "task-title-field", id: "task-title" }, task.title),
      h("span", { class: "task-lane" }, completed ? "Done" : "Deleted"),
      (task.harness || project?.harness) ? harnessMark(task.harness || project.harness, 14) : null),
    taskMetaLine(task),
    task.problem ? h("div", { class: "notice", role: "alert", id: "task-problem" }, task.problem) : null,
    brief, notes, taskSessionsBlock(task),
    h("div", { class: "sheet-actions" },
      h("button", { class: "link-btn remove", id: "task-purge", onClick: () => confirmPurgeTask(task), ...pressed }, "Delete permanently"),
      h("span", { class: "grow" }),
      h("button", { class: "btn", id: "task-restore", onClick: () => restoreTask(task), ...pressed }, "Restore"),
      primary));
}

function taskSheet(task) {
  const project = state.projects.find((candidate) => candidate.id === task.project_id);
  const signature = taskSignature(task);
  const brief = task.briefing
    ? h("div", { class: "task-brief writing", id: "task-brief" }, h("span", { class: "state muted loading", role: "status" }, "Writing the brief"), task.brief ? h("div", { class: "md muted" }, markdown(task.brief)) : null)
    : task.brief ? h("div", { class: "task-brief md selectable", id: "task-brief" }, markdown(task.brief)) : null;
  const unsent = board.unsent.get(task.id) ?? [];
  const notes = task.notes.length || unsent.length ? h("ol", { class: "task-notes", id: "task-notes" },
    task.notes.map((note) => h("li", { class: note.spoken ? "spoken" : "", "data-tip": note.spoken ? "Spoken" : null }, note.text)),
    unsent.map((note) => h("li", { class: `unsent ${note.spoken ? "spoken" : ""}`, "aria-busy": "true", "data-unsent": "" }, note.text))) : null;
  if (task.archived_at) return archivedTaskSheet(task, project, brief, notes);
  const title = h("input", {
    class: "task-title-field", id: "task-title", value: task.title, "aria-label": "Title", maxlength: "80",
    onChange: () => { if (title.value.trim() && title.value.trim() !== task.title) changeTask(task, { title: title.value.trim() }); },
    onKeydown: (event) => { if (event.key === "Enter") title.blur(); },
  });
  // A note, typed or spoken, is added until the card is started. In To do, Next and on a schedule it rewrites the brief.
  const open = ["ideas", "todo", "next", "scheduled"].includes(task.lane);
  const box = h("textarea", {
    id: "task-note", rows: "1", placeholder: "Add a note", "aria-label": "Add a note", value: board.drafts[task.id] ?? "",
    onInput: () => { board.drafts[task.id] = box.value; noteBar.classList.toggle("ready", Boolean(box.value.trim())); },
    onKeydown: (event) => { if (event.key === "Enter" && !event.shiftKey && !event.isComposing) { event.preventDefault(); addNote(); } },
  });
  const addNote = async (text = box.value) => {
    if (!text.trim()) return;
    board.drafts[task.id] = "";
    box.value = "";
    noteBar.classList.remove("ready");
    if (await postNote(task, text, false) === false) {
      // The words go back in the box, the one on screen now.
      board.drafts[task.id] = text;
      const live = document.getElementById("task-note");
      if (live && !live.value) live.value = text;
    }
  };
  const speaking = recording.active && recording.note?.id === task.id;
  const hearing = dictation.noteFor === task.id;
  const noteBar = open ? h("div", { class: `chatbar task-note-bar ${box.value.trim() ? "ready" : ""}` }, box,
    h("button", {
      class: speaking ? "send live" : "send", id: "task-speak", disabled: hearing, "aria-label": speaking ? "Stop and add" : "Speak a note", "data-tip": speaking ? "Stop and add the note" : "Speak a note",
      onClick: () => speaking ? finishRecording() : startRecording(null, [], task.title, task),
    }, hearing ? "Hearing" : speaking ? "Stop" : "Speak"),
    h("button", { class: "send", id: "task-add-note", onClick: () => addNote() }, "Add")) : null;
  const briefed = Boolean(task.brief.trim()) && !task.briefing;
  // On a project shared with this App, schedules are its owner's, and a card on one is theirs to change.
  const owner = ownsProject(task.project_id);
  if (!owner && task.lane === "scheduled") return lockedTaskSheet(task, project, brief, notes);
  const move = BOARD_LANES.filter((lane) => lane !== task.lane && lane !== "in_progress" && (lane !== "next" || briefed) && (task.lane !== "scheduled" || lane !== "done") && (owner || lane !== "scheduled"));
  const nextCards = (board.tasks ?? []).filter((candidate) => candidate.lane === "next" && candidate.project_id === task.project_id);
  const pressed = pressedLook(boardPending(task.id));
  // Its times: set on a card on a schedule, and on another briefed card once Schedule is pressed there. What is set
  // here waits in `board.when` until the press signs it.
  const onSchedule = task.lane === "scheduled";
  const schedulable = owner && briefed && !["in_progress", "done"].includes(task.lane);
  const setting = schedulable && (onSchedule || board.scheduling === task.id);
  const times = board.when[task.id] ?? task.schedule ?? defaultSchedule();
  const edited = Boolean(board.when[task.id]) && !(task.schedule && sameTimes(board.when[task.id], task.schedule));
  const toSign = setting && (!task.approved || edited);
  const timesBlock = setting ? h("div", { class: "task-schedule", id: "task-schedule" },
    scheduleEditor(times, (next) => { const first = !board.when[task.id]; board.when[task.id] = next; if (first) refreshTaskSheet(); }),
    onSchedule && task.approved && !edited ? h("div", { class: "task-next", id: "task-next", "data-tip": new Date(task.next_at * 1000).toLocaleString() }, nextRunWords(task)) : null) : null;
  const scheduleButton = h("button", {
    class: "btn primary", id: "task-schedule-it", ...pressed, "data-tip": scheduleWords(times),
    onClick: () => pressSchedule(task, times),
  }, task.paused && !edited ? "Resume" : "Schedule");
  const primary = task.briefing ? null
    : toSign ? scheduleButton
    : onSchedule ? null
    : task.lane === "ideas" || (task.lane === "todo" && !briefed)
      ? h("button", { class: "btn primary", id: "task-brief-it", "data-tip": "Writes the brief from the notes, and moves the card to To do", onClick: () => briefTask(task), ...pressed }, "Brief it")
    : task.lane === "todo"
      ? h("button", { class: "btn primary", id: "task-to-next", onClick: () => changeTask(task, { lane: "next" }), ...pressed }, "Add to Next")
    : task.lane === "next" && roleOf(task.project_id) === "plan" ? waitsFor(task.project_id)
    : task.lane === "next"
      ? h("button", {
        class: "btn primary", id: "task-start", disabled: startsHeld(task.project_id) || nextCards.some((candidate) => candidate.briefing),
        "data-tip": nextCards.length > 1 ? `Starts the ${nextCards.length} cards in Next as one task` : "Starts this card", onClick: () => startNext(task.project_id),
        ...pressed, ...pressedLook(boardPending("start")),
      }, "Start")
    : task.card_id && task.stage ? h("button", { class: "btn primary", id: "task-open", onClick: () => { closeSheet(); openCard(task.card_id); } }, "Open") : null;
  const mover = choicePicker("task-move", move.map((lane) => ({ id: lane, label: LANE_NAMES[lane] })), null, (lane) => changeTask(task, { lane }), "Move to");
  if (boardPending(task.id)) { mover.disabled = true; mover.setAttribute("aria-busy", "true"); }
  // On a schedule: Pause keeps its times, Run now starts a run at once. A briefed card elsewhere gets Schedule.
  const extras = task.briefing ? [] : onSchedule ? [
    task.approved && !edited ? h("button", { class: "btn", id: "task-pause", "data-tip": "Stops it running until you press Resume", onClick: () => changeTask(task, { paused: true }), ...pressed }, "Pause") : null,
    // Run now signs the times as they are, so it is offered on a card already running at them; a paused one has Resume.
    task.approved && !edited ? h("button", { class: "btn", id: "task-run-now", "data-tip": "Starts a run now", onClick: () => pressSchedule(task, times, true), ...pressed }, "Run now") : null,
  ] : schedulable && !setting ? [
    h("button", { class: "btn", id: "task-schedule-open", "data-tip": "Sets when it runs", onClick: () => { board.scheduling = task.id; refreshTaskSheet(); } }, "Schedule"),
  ] : [];
  const activeHarness = task.run_harness || project?.harness || "";
  const offeredHarnesses = project ? offeredFor(project) : [];
  const editableRunner = project && !["in_progress", "done"].includes(task.lane) && ownsProject(task.project_id);
  const runnerRow = editableRunner ? (() => {
    const harnessChoices = [{ id: "", label: `Default (${HARNESS[project.harness] ?? project.harness})` },
      ...(offeredHarnesses.length ? offeredHarnesses : [project.harness]).map((id) => ({ id, label: HARNESS[id] ?? id }))];
    const hPicker = choicePicker("task-run-harness", harnessChoices, task.run_harness ?? "", (run_harness) => {
      changeTask(task, { run_harness });
    }, task.run_harness ? HARNESS[task.run_harness] : `Default (${HARNESS[project.harness] ?? project.harness})`);
    const models = activeHarness ? modelsFor(activeHarness, project.machine_id) : [];
    const mPicker = models.length
      ? choicePicker("task-run-model", [{ id: "", label: "Default model" }, ...models], task.run_model ?? "", (run_model) => {
          const nextEfforts = effortsFor(activeHarness, run_model, project.machine_id);
          const keepEffort = task.run_effort && nextEfforts.includes(task.run_effort) ? task.run_effort : "";
          changeTask(task, keepEffort ? { run_model, run_effort: keepEffort } : { run_model, run_effort: "" });
        }, task.run_model || "Default model")
      : null;
    const efforts = activeHarness ? effortsFor(activeHarness, task.run_model ?? "", project.machine_id) : [];
    const ePicker = efforts.length
      ? choicePicker("task-run-effort", effortChoices(efforts, "Default reasoning"), task.run_effort ?? "", (run_effort) => {
          changeTask(task, { run_effort });
        }, EFFORT_LABEL[task.run_effort] || "Default reasoning")
      : null;
    if (boardPending(task.id)) for (const el of [hPicker, mPicker, ePicker]) if (el) { el.disabled = true; el.setAttribute("aria-busy", "true"); }
    return h("div", { class: "task-runner", id: "task-runner", "data-tip": "Choose which agent, model and reasoning run this card" },
      h("div", { class: "setting-pickers" }, hPicker, mPicker, ePicker));
  })() : null;
  return h("div", { class: "task-sheet", id: "task-sheet", "data-task": task.id, "data-signature": signature },
    h("div", { class: "task-sheet-head" }, title, h("span", { class: "task-lane" }, laneName(task)), activeHarness ? harnessMark(activeHarness, 14) : null),
    taskMetaLine(task),
    runnerRow,
    task.problem ? h("div", { class: "notice", role: "alert", id: "task-problem" }, task.problem) : null,
    brief, timesBlock, notes, noteBar, taskSessionsBlock(task),
    h("div", { class: "sheet-actions" },
      h("button", { class: "link-btn remove", id: "task-delete", disabled: task.lane === "in_progress", onClick: () => confirmDeleteTask(task), ...pressed }, task.lane === "done" ? "Archive" : "Delete"),
      mover,
      h("span", { class: "grow" }),
      extras,
      primary));
}

/** A scheduled card on a project shared with this App: what it does and its notes, to read. */
function lockedTaskSheet(task, project, brief, notes) {
  return h("div", { class: "task-sheet", id: "task-sheet", "data-task": task.id, "data-signature": taskSignature(task), "data-locked": "" },
    h("div", { class: "task-sheet-head" }, h("span", { class: "task-title-field", id: "task-title" }, task.title), h("span", { class: "task-lane" }, laneName(task)), project ? harnessMark(project.harness, 14) : null),
    task.problem ? h("div", { class: "notice", role: "alert", id: "task-problem" }, task.problem) : null,
    brief, notes,
    h("div", { class: "sheet-actions" }, h("span", { class: "grow" }), waitsFor(task.project_id)));
}

/** Puts cards back where they were, after their machine refused to remove them. */
function putBack(tasks) {
  const missing = tasks.filter((task) => !(board.tasks ?? []).some((candidate) => candidate.id === task.id));
  if (board.tasks && missing.length) board.tasks = [...board.tasks, ...missing].sort((a, b) => a.position - b.position);
}

function confirmDeleteTask(task) {
  const isDone = task.lane === "done";
  openSheet(isDone ? `Move “${task.title}” to History?` : `Delete “${task.title}”?`,
    h("div", { class: "sheet-actions" },
      h("button", { class: "btn", id: "keep-task", onClick: () => openTask(heldTask(task)) }, "Keep"),
      // Gone from the board at once, and back if its machine refuses.
      h("button", { class: isDone ? "btn primary" : "btn danger", id: "confirm-delete-task", onClick: () => {
        closeSheet();
        boardPress(task.id, async () => {
          const held = heldTask(task);
          board.tasks = (board.tasks ?? []).filter((candidate) => candidate.id !== task.id);
          if (state.scheduled) state.scheduled = state.scheduled.filter((candidate) => candidate.id !== task.id);
          showBoard();
          try {
            await api("DELETE", `/v1/projects/${task.project_id}/tasks/${task.id}`);
          } catch (error) {
            putBack([held]);
            toast(error);
          }
        });
      } }, isDone ? "Move to History" : "Delete card")));
}

function restoreTask(task) {
  return boardPress(task.id, async () => {
    try {
      const restored = await api("POST", `/v1/projects/${task.project_id}/tasks/${task.id}/restore`);
      if (state.taskHistory) {
        state.taskHistory = restored.lane === "done"
          ? state.taskHistory.map((candidate) => candidate.id === restored.id ? restored : candidate)
          : state.taskHistory.filter((candidate) => candidate.id !== restored.id);
      }
      if (board.projectId === restored.project_id) {
        board.tasks = [...(board.tasks ?? []).filter((candidate) => candidate.id !== restored.id), restored].sort((a, b) => a.position - b.position);
      }
      closeSheet();
      toast(`Restored to ${LANE_NAMES[restored.lane] ?? restored.lane}.`);
    } catch (error) {
      toast(error);
    }
  });
}

function confirmPurgeTask(task) {
  openSheet(`Delete “${task.title}” permanently?`,
    h("div", { class: "sheet-actions" },
      h("button", { class: "btn", id: "keep-purge", onClick: () => openTask(heldTask(task)) }, "Keep"),
      h("button", { class: "btn danger", id: "confirm-purge-task", onClick: () => {
        closeSheet();
        boardPress(task.id, async () => {
          const prev = state.taskHistory;
          if (state.taskHistory) state.taskHistory = state.taskHistory.filter((candidate) => candidate.id !== task.id);
          showBoard();
          try {
            await api("DELETE", `/v1/projects/${task.project_id}/tasks/${task.id}`, { purge: true });
          } catch (error) {
            state.taskHistory = prev;
            toast(error);
          }
        });
      } }, "Delete permanently")));
}

/** Asks before moving every card in Done to History, the board's project's whole column and not just what shows. */
function confirmCleanDone() {
  const count = (board.tasks ?? []).filter((task) => task.lane === "done").length;
  if (!count) return;
  const remove = h("button", { class: "btn primary", id: "confirm-clean-done", onClick: () => {
    closeSheet();
    boardPress("clean", async () => {
      // Gone from the board at once. Then the cards are archived one after another; one that fails stops the
      // rest, and those not archived come back.
      const done = (board.tasks ?? []).filter((candidate) => candidate.lane === "done");
      board.tasks = (board.tasks ?? []).filter((candidate) => candidate.lane !== "done");
      showBoard();
      for (const [index, task] of done.entries()) {
        try {
          await api("DELETE", `/v1/projects/${task.project_id}/tasks/${task.id}`);
        } catch (error) {
          putBack(done.slice(index));
          toast(error);
          break;
        }
      }
    });
  } }, "Move to History");
  openSheet(`Move ${count} done card${count === 1 ? "" : "s"} to History?`,
    h("div", { class: "sheet-actions" },
      h("button", { class: "btn", id: "keep-done", onClick: closeSheet }, "Keep"),
      remove));
}

/** A spoken note, added like a typed one once its text `spoken` is there. */
async function addSpokenNote(task, spoken) {
  dictation.noteFor = task.id;
  refreshTaskSheet();
  let text = null;
  try {
    text = await spoken;
  } catch (error) {
    toast(error);
  }
  // A note for another card may be on its way by now.
  if (dictation.noteFor === task.id) dictation.noteFor = null;
  refreshTaskSheet();
  if (text) await postNote(task, text, true);
}

/** A plan's title: its first heading or line, without "Plan:", or else its conversation's title. */
function planTitle(plan, fallback) {
  const line = plan.split("\n").map((text) => text.trim()).find(Boolean) ?? "";
  const title = line.replace(/^#+\s*/, "").replace(/^plan\s*[:\-–]\s*/i, "").replace(/[*`_]/g, "").trim();
  return (title || fallback).slice(0, 80);
}

/** A plan put on the board for later: a To do card with the plan as its brief, and the agent told so. */
async function laterPlan(card, plan) {
  const project = state.projects.find((candidate) => candidate.id === card.project_id);
  if (!project || acting.has(card.id)) return;
  // Grey from the press, so a second Later does not put a second card on the board.
  acting.set(card.id, "later");
  showPressed(card);
  try {
    try {
      await api("POST", `/v1/projects/${project.id}/tasks`, { title: planTitle(plan, card.title), lane: "todo", brief: plan, origin_card_id: card.id });
    } finally {
      // Handed on to the message below, which shows its own press.
      acting.delete(card.id);
      showPressed(card);
    }
    closeSheet();
    delete plans[card.id];
    keepPlans();
    await act("message", "I put this plan on the board for later. Don't carry it out now.", card);
    toast(`On ${project.name}'s board, in To do.`);
    board.tasks = null;
  } catch (error) {
    toast(error);
  }
}
