// ---- the whiteboard ------------------------------------------------------------------------
// One board per conversation, kept on its machine: what the user draws, writes and pastes, and what the agent
// draws back, in violet, with the pictures it shows numbered. It is the board of the conversation the bar talks
// to, and anything sent from the bar while it is on screen takes the page on screen along when it changed. The agent
// looks at it with its whiteboard tool. One canvas draws it, on screen and for the picture the agent sees.
//
// A board has pages. Its machine keeps one of them in front, where the agent looks and draws. The page on screen is
// this App's own: looking back at an earlier one only reads it, and drawing on it or sending it brings it to the front.

const WB_VIOLET = "#7b5cff";
const WB_INKS = ["#1d1d1f", "#0a6de6", "#e0352b", "#1b9a4b"];
const WB_INK_NAMES = ["Black", "Blue", "Red", "Green"];
const WB_TOOLS = [["select", "pointer", "Select. Hold something to move or resize it"], ["pen", "pen", "Pen"], ["text", "type", "Text"], ["arrow", "arrow", "Arrow"],
  ["box", "square", "Box"], ["ellipse", "circle", "Ellipse"], ["eraser", "eraser", "Eraser"]];
// How often an open board asks its machine what changed, so the agent's pieces appear as it draws.
const WB_EVERY = 1500;
// The most changes a machine takes at once.
const WB_OPS = 500;
// The most points a machine takes in one pen stroke.
const WB_POINTS = 5000;
// The picture the agent sees: its long side at most this, and JPEG past this many bytes.
const WB_SNAPSHOT_SIDE = 1600;
const WB_SNAPSHOT_BYTES = 3 * 1024 * 1024;
// A picture pasted in is sent at most this large: a machine keeps 4 MB, and the Task Hub carries 8 MB, which a
// picture fills a third more of as text and again sealed.
const WB_PICTURE_BYTES = 3 * 1024 * 1024;
const WB_PICTURE_SIDE = 2400;
const WB_TEXT_SIZE = 22;
const WB_CAPTION = 16;
// How long a press lasts that picks a piece up, in ms, and how far one may stray and still be a tap or a hold, in pixels.
const WB_HOLD = 400;
const WB_STILL = { finger: 8, mouse: 4 };
// How far the outline runs clear of a piece, how large the handles on its corners are, and how near a press catches one: all
// in pixels on screen.
const WB_OUTLINE = 6;
const WB_HANDLE = 6;
const WB_CATCH = { finger: 22, mouse: 12 };
// How far around a picture what lies there still belongs to it: so many units of the board, or this part of its long side
// where that is more, so a mark that reaches past its edge stays its own when it is made larger.
const WB_AROUND = { least: 20, part: 1 / 16 };
// How short and how long the long side of a piece can be made, and how small and large its words, which is what a machine keeps.
const WB_SIDES = { picture: [80, 1600], other: [16, 1600] };
const WB_TEXT_SIZES = [0.5, 200];
// The App's own type, so words on the board read as the rest of it.
const WB_FONT = '"Inter", "Segoe UI", system-ui, -apple-system, sans-serif';

/**
 * A page of a conversation's board as it is here: its pieces and revision, what Undo and Redo hold, and where it was
 * left. Its `number` is null until its machine has said it, and on a machine from before pages. `loaded` and `fitted`
 * are the conversation's id once it was read, and once it was shown whole. Without `loaded` it is read whole.
 */
const wbPage = (card, number = null) => ({ card, number, rev: 0, pieces: [], loaded: null, undo: [], redo: [], view: { x: 0, y: 0, scale: 1 }, fitted: null });

const wb = {
  root: null, head: null, who: null, stage: null, canvas: null, ctx: null, editor: null, toolbar: null, notice: null, input: null,
  // The heading's right end: the group, its arrows around the page's place, New and DELETE.
  turns: null, previous: null, place: null, next: null, start: null, clear: null,
  cardId: null, error: null,
  // The page on screen, and those seen here so far by number.
  at: wbPage(null), kept: new Map(),
  // How many pages the board has, and which is in front, as its machine last said at revision `seen`. Both are null
  // until it has answered, and one from before pages has none: 0.
  pages: null, front: null, seen: 0,
  // Whether the page on screen is the one in front, and turns with it. Whether a new page is on its way.
  follow: false, starting: false,
  // What this App changed that its machines have not taken yet, in order, each with its page, and whether some of it is
  // on its way. How many pictures are on their way to their machine.
  queue: [], flushing: false, adding: 0,
  tool: "select", color: WB_INKS[0],
  // `picked` is the id of the piece picked up, which a press moves or resizes. `selected` is that of one only outlined.
  pointers: new Map(), gesture: null, active: null, picked: null, selected: null, space: false,
  // Where the mouse was last on the board, or null before there was one.
  mouse: null,
  // What the user changed on each page of each conversation's board, counted, and the count when it last went with a message.
  images: new Map(), changes: new Map(), sent: new Map(), timer: null, focus: null, reading: null,
  // A phone has no bar along the foot of the window: the page has its own box.
  sendRow: null, message: null, sendButton: null,
};
// What belongs to a page goes by its own name for the one on screen.
for (const name of ["rev", "pieces", "loaded", "undo", "redo", "view", "fitted"]) {
  Object.defineProperty(wb, name, { get: () => wb.at[name], set: (value) => { wb.at[name] = value; } });
}
Object.defineProperty(wb, "page", { get: () => wb.at.number });

/** What a page goes by where its changes are counted, which outlasts the board being on screen. */
const wbMark = ({ card, number }) => `${card}/${number ?? ""}`;
/** What a request says of the page it is about: nothing on a machine from before pages. */
const wbNamed = ({ number }) => (number ? { page: number } : {});
/** Whether a change waits for the same page as `at`, also one drawn before its board was last put on screen. */
const ofWbPage = (at) => (entry) => entry.at.card === at.card && entry.at.number === at.number;

/** Whether a conversation has a whiteboard: open, out of rooms, with an agent in it, on a machine that keeps whiteboards. */
const whiteboardable = (card) => Boolean(card?.whiteboard) && card.stage !== "history" && !card.room_id && !isStartup(card) && !isFresh(card.id);

/** Whether a conversation's board is only to look at here: its owner alone writes in it. */
const wbClosed = (cardId = wb.cardId) => onlyOwnerWrites(state.cards.find((one) => one.id === cardId));

/** The conversation the page shows the board of: the bar's first, or the one it showed. */
function whiteboardTarget() {
  const first = selectedIds().map(targetFor).find(Boolean) ?? null;
  return first;
}

/** What the page shows, for the main signature: whose board, and whether its machine answers. */
function whiteboardLook() {
  const card = whiteboardTarget();
  return card ? [card.id, agentName(card), Boolean(card.whiteboard), machineOnline(card.machine_id), card.room_id ?? null, selectedIds().length, onlyOwnerWrites(card)] : null;
}

/**
 * Opens a conversation's board, and the picture numbered `focus` on whichever of its pages that is. `image` is that
 * picture, which opens by itself when it is on none any more.
 */
function openWhiteboard(cardId, { focus = null, image = null } = {}) {
  // On a phone navigate() takes the one step back, over the conversation and the menu this was chosen in together.
  const leaving = state.phone && Boolean(state.openCard);
  if (state.openCard) closeCard(leaving);
  wb.focus = focus ? { card: cardId, number: focus, image } : null;
  selectProject(cardId);
  if (state.view === "whiteboard" && pageShown() && !leaving) followWhiteboard(); else navigate("whiteboard");
  focusWbPicture();
}

/**
 * Binds the page to the board of whom the bar talks to. Several picked: the first alone. A project without a
 * conversation: a new agent at once, as + makes. Returns the conversation shown, or null.
 */
function followWhiteboard() {
  const picked = selectedIds();
  const card = whiteboardTarget();
  if (picked.length > 1 && card) { selectProject(keyOf(card)); return followWhiteboard(); }
  if (card && isFresh(card.id)) {
    const project = state.projects.find((one) => one.id === card.project_id);
    if (project && projectOnline(project) && !unpaired(project.machine_id) && !starting.has(card.id)) newAgent(project);
    bindWhiteboard(null);
    return null;
  }
  bindWhiteboard(card && whiteboardable(card) ? card : null);
  return wb.cardId ? card : null;
}

function bindWhiteboard(card) {
  const id = card?.id ?? null;
  if (wb.cardId === id) return;
  Object.assign(wb, {
    cardId: id, at: wbPage(id), kept: new Map(), pages: null, front: null, seen: 0, follow: false, starting: false, reading: null,
    error: null, picked: null, selected: null, active: null, gesture: null,
  });
  if (wb.focus?.card !== id) wb.focus = null;
  closeWbEditor(false);
  if (id) readWhiteboard(true);
  drawWhiteboard();
  paintWbTools();
  paintWbPages();
  paintWbSend();
}

function whiteboardView() {
  makeWhiteboard();
  const card = followWhiteboard();
  paintWhiteboardHead(card);
  startWhiteboardReads();
  requestAnimationFrame(() => { sizeWhiteboard(); placeWb(); drawWhiteboard(); });
  return wb.root;
}

// ---- the page, made once ---------------------------------------------------------------------

function makeWhiteboard() {
  if (wb.root) return;
  wb.canvas = h("canvas", { class: "wb-canvas", id: "wb-canvas", "aria-label": "Whiteboard", role: "img" });
  wb.ctx = wb.canvas.getContext("2d");
  wb.notice = h("div", { class: "notice wb-notice", id: "wb-notice", role: "alert", hidden: true });
  wb.input = h("input", { type: "file", accept: "image/png,image/jpeg,image/gif,image/webp", hidden: true, onChange: () => {
    const file = wb.input.files?.[0];
    wb.input.value = "";
    if (file) addWbPicture(file, null);
  } });
  wb.toolbar = h("div", { class: "wb-tools", id: "wb-tools", "data-scroll": "wb-tools", role: "toolbar", "aria-label": "Drawing tools" });
  wb.stage = h("div", { class: "wb-stage", id: "wb-stage" }, wb.canvas, wb.toolbar, wb.input);
  wb.who = h("div", { class: "wb-who" });
  const turn = (id, glyph, tip, by) => h("button", { class: "wb-turn", id, "aria-label": tip, "data-tip": tip, onClick: () => turnWb(wb.page + by) }, icon(glyph, 18));
  const word = (id, text, tip, onClick) => h("button", { class: "wb-word", id, "aria-label": tip, "data-tip": tip, onClick }, text);
  wb.previous = turn("wb-previous", "back", "Previous page", -1);
  wb.place = h("span", { class: "wb-place", id: "wb-page", role: "status" });
  wb.next = turn("wb-next", "forward", "Next page", 1);
  wb.start = word("wb-new", "New", "New page", newWbPage);
  wb.clear = word("wb-clear", "DELETE", "Delete everything on this page", clearWb);
  wb.turns = h("div", { class: "wb-pages", id: "wb-pages", role: "group", "aria-label": "Pages" }, wb.previous, wb.place, wb.next, wb.start, wb.clear);
  wb.head = h("div", { class: "heading wb-heading" }, wb.who, wb.turns);
  wb.message = h("textarea", {
    id: "wb-message", rows: "1", placeholder: "Message", "aria-label": "Message",
    onInput: () => { fitBox(wb.message); paintWbSend(); },
    onKeydown: (event) => { if (event.key === "Enter" && !event.shiftKey && !event.isComposing) { event.preventDefault(); sendFromWhiteboard(); } },
  });
  wb.sendButton = h("button", { class: "send", id: "wb-send", onClick: () => sendFromWhiteboard() }, "Send");
  wb.sendRow = h("div", { class: "chatbar wb-send-row", id: "wb-send-row" }, wb.message, wb.sendButton);
  wb.root = h("main", { class: "page whiteboard-page", id: "whiteboard" }, h("div", { class: "wb-phone-bar" }), wb.head, wb.notice, wb.stage, wb.sendRow);
  paintWbTools();
  const canvas = wb.canvas;
  canvas.addEventListener("pointerdown", wbDown);
  canvas.addEventListener("pointermove", wbMove);
  canvas.addEventListener("pointerup", wbUp);
  canvas.addEventListener("pointercancel", wbCancel);
  canvas.addEventListener("wheel", wbWheel, { passive: false });
  canvas.addEventListener("dblclick", wbDouble);
  canvas.addEventListener("contextmenu", (event) => event.preventDefault());
  wb.stage.addEventListener("dragover", (event) => { event.preventDefault(); });
  wb.stage.addEventListener("drop", wbDrop);
  new ResizeObserver(() => { sizeWhiteboard(); placeWb(); showWbEditor(); drawWhiteboard(); }).observe(wb.stage);
  document.addEventListener("paste", wbPaste);
  document.addEventListener("keydown", wbKey);
  document.addEventListener("keyup", (event) => { if (event.code === "Space") wb.space = false; });
}

/** The page's heading: the agent whose board it is, which picks another, or why there is none. */
function paintWhiteboardHead(card) {
  const bar = wb.root.querySelector(".wb-phone-bar");
  replace(bar, phoneBar({ title: "Whiteboard", fixed: true }));
  const target = whiteboardTarget();
  const project = card && state.projects.find((one) => one.id === card.project_id);
  const picker = h("button", {
    class: "picker-button wb-picker", id: "wb-picker", "aria-haspopup": "listbox", "data-tip": "Whose whiteboard",
    disabled: !whiteboardCards().length || null, onClick: (event) => openWbPicker(event.currentTarget),
  }, card && project ? agentOrb(project, card) : null, h("span", { class: "truncate", id: "wb-agent" }, card ? agentName(card) : "Pick an agent"), icon("chooser", 14));
  const offline = card && !machineOnline(card.machine_id);
  replace(wb.who, h("h1", {}, "Whiteboard"), picker, offline ? h("span", { class: "dot offline", "aria-label": "Offline", "data-tip": `${targetOf(card).machineName} is offline` }) : null);
  // Why there is no board to draw on, when that is so: it changes what can be done here.
  let why = null;
  // A Director's card says it has none on a machine from before a Director had one.
  if (target && isDirector(target) && !target.whiteboard) why = `${targetOf(target).machineName} needs a newer Bridge Service for a Director's whiteboard`;
  else if (target && !isFresh(target.id) && !target.whiteboard) why = `${targetOf(target).machineName} needs Bridge Service 0.7.0 for whiteboards`;
  else if (target?.room_id) why = "Rooms have no whiteboard";
  else if (wb.error) why = wb.error;
  else if (onlyOwnerWrites(target)) why = `Only ${ownerOf(target.project_id)} can draw here`;
  showWbNotice(why);
  wb.stage.classList.toggle("off", !wb.cardId || Boolean(offline));
  wb.message.placeholder = card ? `Message ${agentName(card)}` : "Message";
  wb.message.setAttribute("aria-label", wb.message.placeholder);
  wb.message.readOnly = !wb.cardId || Boolean(offline);
  wb.sendRow.hidden = wbClosed();
  paintWbTools();
  paintWbPages();
}

/**
 * Where the page on screen is among the board's, and what can be done with it now. Painted in place, so an arrow in use
 * keeps its focus.
 */
function paintWbPages() {
  if (!wb.turns) return;
  const { page, pages, front } = wb;
  const card = state.cards.find((one) => one.id === wb.cardId);
  const off = !card || !machineOnline(card.machine_id);
  const blank = !wb.pieces.some((piece) => !piece.local);
  for (const node of [wb.previous, wb.place, wb.next]) node.hidden = !(pages > 1);
  wb.start.hidden = pages === 0 || wbClosed();
  wb.clear.hidden = wbClosed();
  wb.previous.disabled = off || !(page > 1);
  wb.next.disabled = off || !(page < pages);
  wb.start.disabled = off || !pages || wb.starting || (blank && page === pages);
  wb.clear.disabled = off || wb.starting || blank;
  const place = pages ? `${page} / ${pages}` : "";
  if (wb.place.textContent !== place) {
    wb.place.textContent = place;
    wb.place.setAttribute("aria-label", pages ? `Page ${page} of ${pages}` : "");
  }
  Object.assign(wb.turns.dataset, { page: page ?? "", pages: pages || "", front: front ?? "" });
}

function showWbNotice(text) {
  if (!wb.notice) return;
  wb.notice.hidden = !text;
  wb.notice.textContent = text ?? "";
}

/** Every conversation with a whiteboard, by project, to pick whose board shows. */
function whiteboardCards() {
  return state.cards.filter(whiteboardable).sort((a, b) => a.project_name.localeCompare(b.project_name) || byNumber(a, b));
}

function openWbPicker(anchor) {
  openMenu(anchor, whiteboardCards().map((card) => ({
    label: [h("span", { class: "grow" }, agentName(card)), h("span", { class: "menu-column" }, stageWord(card))],
    selected: card.id === wb.cardId, attributes: { "data-card": card.id }, onSelect: () => { selectProject(card.id); followWhiteboard(); paintWhiteboardHead(whiteboardTarget()); },
  })), { listbox: true, label: "Whiteboards", wide: true });
}

function paintWbTools() {
  const tool = ([name, glyph, tip]) => h("button", {
    class: `wb-tool ${wb.tool === name ? "active" : ""}`, id: `wb-${name}`, "data-tool": name, "data-tip": tip, "aria-label": tip,
    "aria-pressed": wb.tool === name ? "true" : "false", onClick: () => {
      if (wb.tool !== name) wb.picked = null;
      wb.tool = name;
      closeWbEditor(true);
      paintWbTools();
      drawWhiteboard();
    },
  }, icon(glyph, 20));
  const ink = (color, index) => h("button", {
    class: `wb-ink ${wb.color === color ? "active" : ""}`, id: `wb-ink-${index}`, "data-tip": WB_INK_NAMES[index], "aria-label": WB_INK_NAMES[index],
    "aria-pressed": wb.color === color ? "true" : "false", style: `--ink: ${color}`,
    onClick: () => { wb.color = color; recolourPicked(color); paintWbTools(); },
  });
  const fit = h("button", { class: "wb-word", id: "wb-fit", "data-tip": "Everything on the board in view", onClick: () => { fitWhiteboard(); drawWhiteboard(); } }, "Fit");
  const closed = wbClosed();
  wb.canvas.dataset.tool = closed ? "select" : wb.tool;
  if (closed) { replace(wb.toolbar, fit); return; }
  replace(wb.toolbar,
    WB_TOOLS.map(tool),
    h("span", { class: "wb-rule" }),
    WB_INKS.map(ink),
    h("span", { class: "wb-rule" }),
    h("button", { class: "wb-tool", id: "wb-picture", "data-tip": "Add a picture", "aria-label": "Add a picture", onClick: () => wb.input.click() }, icon("image", 20)),
    h("button", { class: "wb-tool", id: "wb-undo", "data-tip": "Undo", "aria-label": "Undo", disabled: !wb.undo.length || null, onClick: undoWb }, icon("undo", 20)),
    h("button", { class: "wb-tool", id: "wb-redo", "data-tip": "Redo", "aria-label": "Redo", disabled: !wb.redo.length || null, onClick: redoWb }, icon("redo", 20)),
    fit);
}

// ---- reading and writing the board on its machine --------------------------------------------

function startWhiteboardReads() {
  if (wb.timer) return;
  wb.timer = setInterval(() => {
    if (state.view !== "whiteboard" || state.openCard || !wb.root?.isConnected) { clearInterval(wb.timer); Object.assign(wb, { timer: null, focus: null }); return; }
    if (wb.cardId && !document.hidden) readWhiteboard(false);
  }, WB_EVERY);
}

/**
 * Reads the page on screen from its machine: whole the first time or when asked to, else only when the board changed
 * since. A picture a number asked for is read with the page it is on. One read at a time: a page turned to, a picture
 * and a whole page go ahead of what is on its way, whose answer is then dropped.
 */
async function readWhiteboard(whole) {
  const { cardId: id, at, reading: before } = wb;
  if (!id) return;
  const card = state.cards.find((one) => one.id === id);
  if (!whole && card && !machineOnline(card.machine_id)) return;
  const first = at.loaded !== id;
  const focus = wb.focus && !wb.focus.asked ? wb.focus : null;
  whole ||= first || Boolean(focus);
  if (!focus && before?.at === at && (before.whole || !whole)) return;
  const reading = wb.reading = { at, whole };
  if (focus) focus.asked = true;
  const asked = focus ? { picture: focus.number } : { ...(whole ? {} : { since: at.rev }), ...wbNamed(at) };
  try {
    const answer = await api("GET", `/v1/cards/${id}/whiteboard`, Object.keys(asked).length ? asked : null);
    if (wb.reading !== reading) return;
    const failed = Boolean(wb.error);
    wb.error = null;
    if (focus) focus.answered = true;
    if (Array.isArray(answer?.pieces)) takeWbRead(answer, focus);
    placeWb();
    if (first || failed) paintWhiteboardHead(whiteboardTarget());
    followWbFront();
  } catch (error) {
    if (wb.reading !== reading) return;
    if (focus) wb.focus = null;
    // What was read last stays, with why it could not be read again.
    wb.error = sentence(error);
    paintWhiteboardHead(whiteboardTarget());
  } finally {
    if (wb.reading === reading) wb.reading = null;
    paintWbPages();
    paintWbSend();
  }
}

/** A page as it was read, put on screen when a picture asked for is on it. */
function takeWbRead(answer, focus) {
  nameWbPage(wb.at, answer.page);
  noteWbPages(answer);
  // A picture on no page leaves the page on screen as it is.
  if (focus && wb.loaded && !answer.pieces.some((piece) => piece.kind === "picture" && piece.number === focus.number)) return;
  if (answer.page !== undefined && answer.page !== wb.page) {
    if (!focus) return;
    showWbPage(answer.page);
  }
  takeWhiteboard(answer);
}

/** A page has its number once its machine has said it, and so has what was drawn on it before. */
function nameWbPage(at, number) {
  if (!number || at.number) return;
  const from = wbMark(at);
  at.number = number;
  if (at.card === wb.cardId && !wb.kept.has(number)) wb.kept.set(number, at);
  for (const counts of [wb.changes, wb.sent]) {
    if (counts.has(from)) counts.set(wbMark(at), (counts.get(wbMark(at)) ?? 0) + counts.get(from));
    counts.delete(from);
  }
}

/**
 * How many pages the board has and which is in front, as its machine answered, unless that is older than what is known.
 * A page brought to the front elsewhere is followed from the one that was in front; one this App's own change or message
 * brought there, `own`, is not.
 */
function noteWbPages({ rev, pages, front }, own = false) {
  if (pages === undefined) { wb.pages = 0; return; }
  if (rev < wb.seen) return;
  Object.assign(wb, { seen: rev, pages, front });
  if (own || front === wb.page) wb.follow = front === wb.page;
}

/** Turns to the page that came to the front elsewhere, once nothing here is in the user's hand or on its way, and no picture open. */
function followWbFront() {
  if (!wb.follow || !wb.front || wb.front === wb.page) return;
  if (viewer || wb.active || wb.gesture || wb.editor || wb.queue.length || wb.flushing || wb.starting) return;
  turnWb(wb.front);
}

/** A page as its machine has it, with what this App has not sent yet on top. */
function takeWhiteboard(answer, at = wb.at) {
  // Older than what is here, such as a read that set out before a change was taken.
  if (answer.rev < at.rev) return;
  const waiting = wb.queue.filter(ofWbPage(at));
  const first = at.loaded !== at.card;
  if (answer.rev === at.rev && !waiting.length && !first) return;
  at.loaded = at.card;
  const shown = at === wb.at;
  const before = JSON.stringify(at.pieces);
  let pieces = answer.pieces;
  for (const { op } of waiting) pieces = applyWbOp(pieces, op);
  at.rev = answer.rev;
  // What is in the user's hand stays as it is under the pointer.
  if (shown && wb.active?.now) pieces = withWbPieces(pieces, wb.active.now);
  else if (shown && wb.active?.piece) pieces = withWbPieces(pieces, [wb.active.piece]);
  at.pieces = pieces;
  // What the agent drew is not the user's change: it does not make the board go again. What it put out of view is
  // brought into it, unless the user is moving the board or drawing, or has something picked up.
  if (!shown || JSON.stringify(pieces) === before) return;
  const known = new Set(JSON.parse(before).map((piece) => piece.id));
  const added = pieces.filter((piece) => !known.has(piece.id) && piece.by === "agent");
  if (added.length && !first && !wb.active && !wb.gesture && !wb.editor && !pickedWb() && !added.every(inView)) fitWhiteboard();
  drawWhiteboard();
}

// ---- turning pages ---------------------------------------------------------------------------

/** Turns to a page, which shows at once as it was last seen here, or blank, and is then read. */
function turnWb(number) {
  if (!(number >= 1 && number <= wb.pages) || number === wb.page) return;
  wb.focus = null;
  showWbPage(number);
  readWhiteboard(false);
}

/** Puts a page on screen: what is being written on the one before is kept, and what is in the user's hand there is dropped. */
function showWbPage(number) {
  if (number === wb.page) return;
  closeWbEditor(true);
  dropWbHand();
  wb.pointers.clear();
  const at = wb.kept.get(number) ?? wbPage(wb.cardId, number);
  wb.kept.set(number, at);
  // What is on its way for the page before is overtaken.
  Object.assign(wb, { at, gesture: null, picked: null, selected: null, reading: null, follow: number === wb.front });
  drawWhiteboard();
  paintWbTools();
  paintWbPages();
  paintWbSend();
}

/**
 * Once the board is on screen and has its size: a page where it was left, or whole the first time it is seen, and the
 * picture a number asked for.
 */
function placeWb() {
  if (!wb.stage?.getBoundingClientRect().width) return;
  if (wb.loaded && !wb.fitted) { fitWhiteboard(); wb.fitted = wb.loaded; drawWhiteboard(); }
  focusWbPicture();
}

/** Starts a blank page, in front, and turns to it once its machine has made it. */
async function newWbPage() {
  const id = wb.cardId;
  if (!id || wb.starting || wbClosed()) return;
  closeWbEditor(true);
  dropWbHand();
  Object.assign(wb, { starting: true, focus: null, picked: null, selected: null });
  drawWhiteboard();
  paintWbPages();
  try {
    // What was drawn reaches its page first: taken after, it would bring that page to the front again.
    await settledWb(() => wb.adding || wb.queue.some(({ at }) => at.card === id));
    const answer = await api("POST", `/v1/cards/${id}/whiteboard`, { new: true });
    if (wb.cardId !== id) return;
    noteWbPages(answer, true);
    showWbPage(answer.page);
    takeWhiteboard(answer);
    placeWb();
  } catch (error) {
    if (wb.cardId === id) showError(error);
  } finally {
    if (wb.cardId === id) wb.starting = false;
    paintWbPages();
    paintWbSend();
  }
}

/** Empties the page on screen at once, as one change, so one Undo brings everything back. */
function clearWb() {
  if (wb.starting) return;
  closeWbEditor(true);
  dropWbHand();
  Object.assign(wb, { picked: null, selected: null });
  changeWb(takeOffWb(wb.pieces.filter((piece) => !piece.local)));
}

/** What takes pieces off, the topmost first: an undo goes the other way around, and lays them down in the order they were in. */
const takeOffWb = (pieces) => pieces.map(({ id }) => ({ op: "remove", id })).reverse();

/** Whether a piece is wholly on screen. */
function inView(piece) {
  const rect = wb.canvas?.getBoundingClientRect();
  if (!rect?.width) return true;
  const box = pieceBounds(piece);
  const { x, y, scale } = wb.view;
  return box.x >= x && box.y >= y && box.x + box.w <= x + rect.width / scale && box.y + box.h <= y + rect.height / scale;
}

function applyWbOp(pieces, op) {
  if (op.op === "remove") return pieces.filter((piece) => piece.id !== op.id);
  if (op.op === "put") {
    const at = pieces.findIndex((piece) => piece.id === op.piece.id);
    if (at < 0) return [...pieces, op.piece];
    const next = pieces.slice();
    next[at] = op.piece;
    return next;
  }
  return pieces;
}

/** Pieces with `these` as they are given: each in its place, or on top when it is not among them. */
const withWbPieces = (pieces, these) => these.reduce((all, piece) => applyWbOp(all, { op: "put", piece }), pieces);

/**
 * Changes a page here at once, the one on screen unless another is named, and sends the change after whatever is on its way.
 * Says whether there was anything to change.
 */
function changeWb(asked, { undoable = true, at = wb.at } = {}) {
  if (!at.card || wbClosed(at.card)) return false;
  const ops = [], inverse = [];
  for (const op of asked) {
    const was = at.pieces.find((piece) => piece.id === (op.op === "remove" ? op.id : op.piece.id));
    // Taken off already, such as in another App.
    if (op.op === "remove" && !was) continue;
    ops.push(op);
    inverse.unshift(was ? { op: "put", piece: was } : { op: "remove", id: op.piece.id });
    at.pieces = applyWbOp(at.pieces, op);
  }
  if (!ops.length) return false;
  if (undoable) { at.undo.push({ ops, inverse }); at.redo = []; }
  wb.queue.push(...ops.map((op) => ({ at, op })));
  wb.changes.set(wbMark(at), (wb.changes.get(wbMark(at)) ?? 0) + 1);
  drawWhiteboard();
  paintWbTools();
  paintWbPages();
  paintWbSend();
  flushWb();
  return true;
}

/** Sends what waits: the first changes to one page, as many as its machine takes at once, then the next. */
async function flushWb() {
  if (wb.flushing || !wb.queue.length) return;
  wb.flushing = true;
  const { at } = wb.queue[0];
  const other = wb.queue.findIndex((entry) => entry.at !== at);
  const run = wb.queue.slice(0, Math.min(WB_OPS, other < 0 ? wb.queue.length : other));
  try {
    const answer = await api("POST", `/v1/cards/${at.card}/whiteboard`, { base: at.rev, ops: run.map(({ op }) => op), ...wbNamed(at) });
    wb.queue = wb.queue.slice(run.length);
    if (Array.isArray(answer?.pieces)) {
      nameWbPage(at, answer.page);
      if (at.card === wb.cardId) noteWbPages(answer, true);
      if (answer.page === undefined || answer.page === at.number) takeWhiteboard(answer, at);
    }
  } catch (error) {
    // Refused: what waits for that page goes, and the page is read again as its machine has it.
    const same = ofWbPage(at);
    wb.queue = wb.queue.filter((entry) => !same(entry));
    at.loaded = null;
    showError(error);
    // The board may have been put on screen again since it was drawn on.
    if (same(wb)) { wb.loaded = null; wb.error = null; readWhiteboard(true); }
  } finally {
    wb.flushing = false;
    paintWbPages();
    paintWbSend();
    if (wb.queue.length) flushWb(); else followWbFront();
  }
}

/** Waits for as long as `busy` says so, ten seconds at most. */
async function settledWb(busy) {
  for (let tries = 0; tries < 200 && busy(); tries++) await new Promise((done) => setTimeout(done, 50));
}

function undoWb() {
  takeBackWb(wb.at, wb.undo.at(-1));
}

/** Takes back one of the changes a page's Undo holds, and keeps it for Redo. One with nothing left to take back is gone. */
function takeBackWb(at, step) {
  if (!step || wb.starting || wbClosed(at.card)) return;
  at.undo = at.undo.filter((one) => one !== step);
  if (changeWb(step.inverse, { undoable: false, at })) at.redo.push(step);
  paintWbTools();
}

function redoWb() {
  const step = wb.starting || wbClosed() ? null : wb.redo.pop();
  if (!step) return;
  if (changeWb(step.ops, { undoable: false })) wb.undo.push(step);
  paintWbTools();
}

const wbId = () => (crypto.randomUUID?.() ?? `${Date.now().toString(36)}-${Math.random().toString(36).slice(2)}`);

// ---- what goes with a message ------------------------------------------------------------------

/** Whether a message to this conversation takes the page on screen along: changed since it was sent, or not the one in front. */
function whiteboardGoesWith(cardId) {
  if (state.view !== "whiteboard" || state.openCard || !pageShown() || wb.cardId !== cardId || !wb.pieces.length) return false;
  const mark = wbMark(wb.at);
  return (Boolean(wb.front) && wb.page !== wb.front) || (wb.changes.get(mark) ?? 0) !== (wb.sent.get(mark) ?? 0);
}

/** The page on screen as it is now, and how often it was changed. */
const heldWbPage = () => ({ at: wb.at, pieces: wb.pieces, changes: wb.changes.get(wbMark(wb.at)) ?? 0 });

/** The page that goes with a message to this conversation, as it is when the message is sent, or null when none does. */
function whiteboardToSend(cardId) {
  if (!whiteboardGoesWith(cardId)) return null;
  const held = heldWbPage();
  const mark = wbMark(held.at);
  // An earlier page with nothing new on it is in front once it was kept to go. It counts as changed until a message has
  // gone with it, so it goes again if that one could not be sent.
  if (held.changes === (wb.sent.get(mark) ?? 0)) wb.changes.set(mark, ++held.changes);
  return held;
}

/** What Send says when the box is empty and the board goes alone. */
const WB_LOOK = "Look at the whiteboard.";

/**
 * A page as the agent sees it, kept on its machine to go with the next message: drawn once more, the long side at most
 * 1600 px, as PNG, or JPEG when that is large. Its hash is signed with the message.
 */
async function whiteboardSnapshot({ at, pieces: held, changes } = heldWbPage()) {
  await settledWb(() => wb.queue.some(ofWbPage(at)));
  const { rev } = at;
  await picturesReady(held, at.card);
  const box = boardBounds(held, 40);
  const scale = Math.min(2, WB_SNAPSHOT_SIDE / Math.max(box.w, box.h));
  const picture = (pieces) => {
    const canvas = document.createElement("canvas");
    canvas.width = Math.max(1, Math.round(box.w * scale));
    canvas.height = Math.max(1, Math.round(box.h * scale));
    const g = canvas.getContext("2d");
    g.fillStyle = "#ffffff";
    g.fillRect(0, 0, canvas.width, canvas.height);
    g.setTransform(scale, 0, 0, scale, -box.x * scale, -box.y * scale);
    for (const piece of pieces) drawPiece(g, piece, scale);
    const url = canvas.toDataURL("image/png");
    return url.length * 0.75 > WB_SNAPSHOT_BYTES ? canvas.toDataURL("image/jpeg", 0.9) : url;
  };
  // An agent's SVG drawing a browser will not let out of a canvas, such as one with HTML in it, is left out of the
  // picture; the agent still reads it among the pieces.
  let url;
  try { url = picture(held); } catch { url = picture(held.filter((piece) => piece.kind !== "svg")); }
  const [head, data] = url.split(",");
  const kept = await api("POST", `/v1/cards/${at.card}/whiteboard/snapshot`, { rev, ...wbNamed(at), media_type: head.slice(5).split(";")[0], data });
  // Its machine brought that page to the front.
  if (at.card === wb.cardId) noteWbPages(kept, true);
  paintWbPages();
  return { sha256: kept.sha256, mark: wbMark(at), changes };
}

/** The page's own box, on a phone: words to the board's agent, and the board when it changed. */
async function sendFromWhiteboard() {
  const card = state.cards.find((one) => one.id === wb.cardId);
  const text = wb.message.value.trim();
  if (!card || wb.sendButton.disabled || (!text && !whiteboardGoesWith(card.id))) return;
  wb.message.value = "";
  wb.message.style.height = "";
  wb.sendButton.disabled = true;
  wb.sendButton.setAttribute("aria-busy", "true");
  try {
    if (!(await sendToAll([card], text || WB_LOOK, wb.sendButton)) && !wb.message.value.trim()) {
      wb.message.value = text;
      fitBox(wb.message);
    }
  } finally {
    wb.sendButton.disabled = false;
    wb.sendButton.removeAttribute("aria-busy");
    paintWbSend();
  }
}

/** Every picture among `pieces` drawn, or given up on after a while, so the snapshot shows what is there. */
async function picturesReady(pieces, card) {
  const wanted = pieces.filter((piece) => piece.kind === "picture" || piece.kind === "svg");
  for (const piece of wanted) pictureOf(piece, card);
  for (let tries = 0; tries < 60 && wanted.some((piece) => wb.images.get(imageKey(piece)) === "loading"); tries++) await new Promise((done) => setTimeout(done, 100));
}

// ---- drawing ---------------------------------------------------------------------------------

function sizeWhiteboard() {
  if (!wb.canvas?.isConnected) return;
  const rect = wb.stage.getBoundingClientRect();
  const ratio = window.devicePixelRatio || 1;
  const [width, height] = [Math.max(1, Math.round(rect.width * ratio)), Math.max(1, Math.round(rect.height * ratio))];
  if (wb.canvas.width !== width || wb.canvas.height !== height) {
    wb.canvas.width = width;
    wb.canvas.height = height;
  }
}

function drawWhiteboard() {
  refreshDrawing();
  const canvas = wb.canvas;
  if (!canvas?.isConnected) return;
  const g = wb.ctx;
  const ratio = window.devicePixelRatio || 1;
  const { x, y, scale } = wb.view;
  g.setTransform(1, 0, 0, 1, 0, 0);
  g.fillStyle = "#ffffff";
  g.fillRect(0, 0, canvas.width, canvas.height);
  // A faint grid of dots, so moving the board is seen.
  const step = 32 * scale * ratio;
  if (step > 10) {
    g.fillStyle = "#d9d9de";
    const offX = (-x * scale * ratio) % step, offY = (-y * scale * ratio) % step;
    for (let gx = offX; gx < canvas.width; gx += step) for (let gy = offY; gy < canvas.height; gy += step) g.fillRect(gx, gy, 1.5 * ratio, 1.5 * ratio);
  }
  g.setTransform(scale * ratio, 0, 0, scale * ratio, -x * scale * ratio, -y * scale * ratio);
  for (const piece of wb.pieces) drawPiece(g, piece, scale);
  const picked = pickedWb();
  const outlined = picked ?? wb.pieces.find((piece) => piece.id === wb.selected);
  if (outlined) {
    const box = pieceBounds(outlined, WB_OUTLINE / scale);
    g.setLineDash([6 / scale, 4 / scale]);
    g.strokeStyle = "#0a6de6";
    g.lineWidth = 1.5 / scale;
    g.strokeRect(box.x, box.y, box.w, box.h);
    g.setLineDash([]);
    if (picked) for (const [right, down] of WB_CORNERS) {
      g.fillStyle = "#ffffff";
      g.beginPath();
      g.arc(box.x + right * box.w, box.y + down * box.h, WB_HANDLE / scale, 0, Math.PI * 2);
      g.fill();
      g.stroke();
    }
  }
  canvas.dataset.pieces = String(wb.pieces.length);
  canvas.dataset.picked = picked?.id ?? "";
  showWbPress();
}

/** With the mouse, the pointer over the board shows what a press there does, or what the one under way is doing. */
function showWbPress() {
  let takes = null;
  if (wb.active?.press) ({ takes } = wb.active);
  else if (wb.mouse && wb.tool === "select" && !wbClosed()) takes = takenWb(toBoard(wb.mouse), "mouse");
  wb.canvas.dataset.press = !takes ? "" : takes === "move" ? "move" : takes[0] === takes[1] ? "nwse" : "nesw";
}

/** The colour a piece is drawn in: the agent's always violet, so who drew what shows. */
const pieceColour = (piece) => (piece.by === "agent" ? WB_VIOLET : piece.color || WB_INKS[0]);

function drawPiece(g, piece, scale) {
  const colour = pieceColour(piece);
  g.strokeStyle = colour;
  g.fillStyle = colour;
  g.lineCap = "round";
  g.lineJoin = "round";
  g.lineWidth = piece.size || 3;
  switch (piece.kind) {
    case "ink": {
      const points = piece.points ?? [];
      if (points.length === 1) { g.beginPath(); g.arc(points[0][0], points[0][1], (piece.size || 3) / 2, 0, Math.PI * 2); g.fill(); break; }
      g.beginPath();
      g.moveTo(points[0][0], points[0][1]);
      for (let index = 1; index < points.length - 1; index++) {
        const [px, py] = points[index], [nx, ny] = points[index + 1];
        g.quadraticCurveTo(px, py, (px + nx) / 2, (py + ny) / 2);
      }
      const last = points.at(-1);
      if (last) g.lineTo(last[0], last[1]);
      g.stroke();
      break;
    }
    case "line":
    case "arrow": {
      const [[x1, y1], [x2, y2]] = piece.points ?? [[0, 0], [0, 0]];
      g.beginPath();
      g.moveTo(x1, y1);
      g.lineTo(x2, y2);
      g.stroke();
      if (piece.kind === "arrow") {
        const angle = Math.atan2(y2 - y1, x2 - x1), head = 10 + (piece.size || 3) * 2;
        g.beginPath();
        g.moveTo(x2 - head * Math.cos(angle - 0.45), y2 - head * Math.sin(angle - 0.45));
        g.lineTo(x2, y2);
        g.lineTo(x2 - head * Math.cos(angle + 0.45), y2 - head * Math.sin(angle + 0.45));
        g.stroke();
      }
      break;
    }
    case "box":
      g.beginPath();
      g.roundRect(piece.x, piece.y, piece.w, piece.h, Math.min(10, Math.abs(piece.w) / 4, Math.abs(piece.h) / 4));
      g.stroke();
      break;
    case "ellipse":
      g.beginPath();
      g.ellipse(piece.x + piece.w / 2, piece.y + piece.h / 2, Math.abs(piece.w / 2), Math.abs(piece.h / 2), 0, 0, Math.PI * 2);
      g.stroke();
      break;
    case "text": {
      if (wb.active?.editing === piece.id) break;
      const size = piece.size || WB_TEXT_SIZE;
      g.font = `500 ${size}px ${WB_FONT}`;
      g.textBaseline = "top";
      String(piece.text ?? "").split("\n").forEach((line, index) => g.fillText(line, piece.x, piece.y + index * size * 1.3));
      break;
    }
    case "picture":
    case "svg": {
      const picture = pictureOf(piece);
      if (picture instanceof HTMLImageElement) g.drawImage(picture, piece.x, piece.y, piece.w, piece.h);
      else {
        g.fillStyle = "#f2f2f5";
        g.fillRect(piece.x, piece.y, piece.w, piece.h);
      }
      if (piece.kind === "picture") {
        g.lineWidth = 1;
        g.strokeStyle = piece.choice ? WB_VIOLET : "#d2d2d7";
        g.strokeRect(piece.x, piece.y, piece.w, piece.h);
        // Its number on its corner, over nothing in the picture.
        if (piece.number) {
          const radius = 14;
          g.fillStyle = "#ffffff";
          g.beginPath();
          g.arc(piece.x, piece.y, radius + 2.5, 0, Math.PI * 2);
          g.fill();
          g.fillStyle = piece.by === "agent" ? WB_VIOLET : "#1d1d1f";
          g.beginPath();
          g.arc(piece.x, piece.y, radius, 0, Math.PI * 2);
          g.fill();
          g.fillStyle = "#ffffff";
          g.font = `600 15px ${WB_FONT}`;
          g.textAlign = "center";
          g.textBaseline = "middle";
          g.fillText(String(piece.number), piece.x, piece.y + 1);
          g.textAlign = "left";
        }
        if (piece.caption) {
          g.fillStyle = "#6e6e73";
          g.font = `500 ${WB_CAPTION}px ${WB_FONT}`;
          g.textBaseline = "top";
          g.fillText(clipText(g, piece.caption, piece.w), piece.x, piece.y + piece.h + 8);
        }
      }
      break;
    }
  }
}

function clipText(g, text, width) {
  if (g.measureText(text).width <= width) return text;
  let cut = text;
  while (cut.length > 1 && g.measureText(`${cut}…`).width > width) cut = cut.slice(0, -1);
  return `${cut}…`;
}

const imageKey = (piece) => (piece.kind === "svg" ? `svg:${piece.id}:${fingerprint(piece.svg ?? "")}` : piece.local ?? piece.image);

/** A picture piece's image once it has come, else null while it is on its way or could not be had. */
function pictureOf(piece, card = wb.cardId) {
  const key = imageKey(piece);
  if (!key) return null;
  const known = wb.images.get(key);
  if (known) return known instanceof HTMLImageElement ? known : null;
  wb.images.set(key, "loading");
  const shown = (source) => {
    const image = new Image();
    image.onload = () => { wb.images.set(key, image); drawWhiteboard(); };
    image.onerror = () => wb.images.set(key, "failed");
    image.src = source;
  };
  if (piece.kind === "svg") {
    // An agent's drawing is only ever an image: nothing in it runs, and nothing it names is fetched.
    try { shown(`data:image/svg+xml;base64,${btoa(unescape(encodeURIComponent(piece.svg ?? "")))}`); } catch { wb.images.set(key, "failed"); }
  } else {
    imageSource({ id: piece.image, card_id: card, caption: piece.caption ?? "", name: piece.caption ?? "" }, "display")
      .then((found) => shown(found.source), () => wb.images.set(key, "failed"));
  }
  return null;
}

// ---- where things are -------------------------------------------------------------------------

function pieceBounds(piece, pad = 0) {
  let box;
  if (["ink", "line", "arrow"].includes(piece.kind)) {
    const xs = (piece.points ?? []).map((point) => point[0]), ys = (piece.points ?? []).map((point) => point[1]);
    const half = (piece.size || 3) / 2 + (piece.kind === "arrow" ? 14 : 0);
    box = { x: Math.min(...xs) - half, y: Math.min(...ys) - half, w: Math.max(...xs) - Math.min(...xs) + half * 2, h: Math.max(...ys) - Math.min(...ys) + half * 2 };
  } else {
    box = { x: Math.min(piece.x, piece.x + piece.w), y: Math.min(piece.y, piece.y + piece.h), w: Math.abs(piece.w), h: Math.abs(piece.h) };
    if (piece.kind === "picture" && piece.caption) box.h += WB_CAPTION + 10;
    if (piece.kind === "picture" && piece.number) { box.x -= 17; box.y -= 17; box.w += 17; box.h += 17; }
  }
  return { x: box.x - pad, y: box.y - pad, w: box.w + pad * 2, h: box.h + pad * 2 };
}

function boardBounds(pieces, pad = 0) {
  if (!pieces.length) return { x: 0, y: 0, w: 800, h: 500 };
  const boxes = pieces.map((piece) => pieceBounds(piece));
  const x = Math.min(...boxes.map((box) => box.x)), y = Math.min(...boxes.map((box) => box.y));
  const right = Math.max(...boxes.map((box) => box.x + box.w)), bottom = Math.max(...boxes.map((box) => box.y + box.h));
  return { x: x - pad, y: y - pad, w: right - x + pad * 2, h: bottom - y + pad * 2 };
}

function fitWhiteboard() {
  const rect = wb.stage?.getBoundingClientRect();
  if (!rect?.width) return;
  const box = boardBounds(wb.pieces, 60);
  // Everything in view under the tools, never larger than it is.
  const top = wbToolsHeight();
  const scale = Math.max(0.2, Math.min(1, rect.width / box.w, (rect.height - top) / box.h));
  wb.view = { scale, x: box.x + box.w / 2 - rect.width / scale / 2, y: box.y + box.h / 2 - (rect.height + top) / scale / 2 };
}

/** How much of the top of the board the tools cover. */
const wbToolsHeight = () => (wb.toolbar?.offsetHeight ?? 48) + 16;

/** Brings the picture a number in the conversation named into view, on whichever page it is, once the board has its size. */
function focusWbPicture() {
  const { focus } = wb;
  const rect = wb.stage?.getBoundingClientRect();
  if (!focus || focus.card !== wb.cardId || !rect?.width) return;
  const piece = wb.pieces.find((one) => one.kind === "picture" && one.number === focus.number);
  if (!piece) {
    // Its machine knows which page it is on. Cleared or erased it is on none, and opens by itself.
    if (!focus.asked) readWhiteboard(true);
    else if (focus.answered) {
      wb.focus = null;
      if (focus.image) openImage({ ...focus.image, number: focus.number });
    }
    return;
  }
  wb.focus = null;
  const box = pieceBounds(piece, 40);
  const top = wbToolsHeight();
  const scale = Math.max(0.2, Math.min(2, rect.width / box.w, (rect.height - top) / box.h));
  wb.view = { scale, x: box.x + box.w / 2 - rect.width / scale / 2, y: box.y + box.h / 2 - (rect.height + top) / scale / 2 };
  // Outlined and no more: a drag there moves the board.
  Object.assign(wb, { picked: null, selected: piece.id });
  drawWhiteboard();
}

function toBoard(event) {
  const rect = wb.canvas.getBoundingClientRect();
  return [wb.view.x + (event.clientX - rect.left) / wb.view.scale, wb.view.y + (event.clientY - rect.top) / wb.view.scale];
}

function nearSegment([px, py], [x1, y1], [x2, y2]) {
  const dx = x2 - x1, dy = y2 - y1;
  const t = dx || dy ? Math.max(0, Math.min(1, ((px - x1) * dx + (py - y1) * dy) / (dx * dx + dy * dy))) : 0;
  return Math.hypot(px - (x1 + t * dx), py - (y1 + t * dy));
}

/** The piece under a point, the topmost first. */
function pieceAt(point) {
  const slack = 8 / wb.view.scale;
  for (let index = wb.pieces.length - 1; index >= 0; index--) {
    const piece = wb.pieces[index];
    if (["ink", "line", "arrow"].includes(piece.kind)) {
      const points = piece.points ?? [];
      const reach = slack + (piece.size || 3) / 2;
      if (points.length === 1 && Math.hypot(point[0] - points[0][0], point[1] - points[0][1]) < reach) return piece;
      for (let at = 1; at < points.length; at++) if (nearSegment(point, points[at - 1], points[at]) < reach) return piece;
    } else {
      const box = pieceBounds(piece, slack);
      if (point[0] >= box.x && point[0] <= box.x + box.w && point[1] >= box.y && point[1] <= box.y + box.h) return piece;
    }
  }
  return null;
}

/** Whether one box, as `pieceBounds` gives it, lies wholly in another, and whether two of them overlap. */
const boxWithin = (box, around) => box.x >= around.x && box.y >= around.y && box.x + box.w <= around.x + around.w && box.y + box.h <= around.y + around.h;
const boxesOverlap = (a, b) => a.x < b.x + b.w && b.x < a.x + a.w && a.y < b.y + b.h && b.y < a.y + a.h;

/** The place of a picture itself, without its number and caption. */
const pictureBox = (picture, pad = 0) => pieceBounds({ ...picture, kind: "box" }, pad);

/**
 * What belongs to a picture, in the board's order: what lies on it wholly, or just around it. With several pictures under
 * a mark it is the topmost one's, and one it only lies beside comes after those it touches. A mark goes by its place
 * alone, so nothing is kept of it.
 */
function marksOn(picture, pieces = wb.pieces) {
  const under = [], marks = [];
  for (const piece of pieces) {
    if (piece.kind === "picture") {
      const around = Math.max(WB_AROUND.least, Math.max(Math.abs(piece.w), Math.abs(piece.h)) * WB_AROUND.part);
      under.unshift({ id: piece.id, box: pictureBox(piece), around: pictureBox(piece, around) });
      continue;
    }
    if (!under.length) continue;
    const box = pieceBounds(piece);
    const near = under.filter((one) => boxWithin(box, one.around));
    if ((near.find((one) => boxesOverlap(box, one.box)) ?? near[0])?.id === picture.id) marks.push(piece);
  }
  return marks;
}

/** A piece with all that goes where it goes: a picture's marks. */
const wbGroup = (piece) => (piece.kind === "picture" ? [piece, ...marksOn(piece)] : [piece]);

/** The piece that is picked up, or null. */
const pickedWb = () => (wb.picked ? wb.pieces.find((piece) => piece.id === wb.picked) ?? null : null);

// The corners of what is picked up, each as whether it is the right one and the lower one.
const WB_CORNERS = [[0, 0], [1, 0], [0, 1], [1, 1]];

/**
 * What a press at a point has hold of, `by` a finger or the mouse: a corner of what is picked up, "move" for the rest of
 * it, or null for the board.
 */
function takenWb([x, y], by) {
  const picked = pickedWb();
  if (!picked) return null;
  const box = pieceBounds(picked, WB_OUTLINE / wb.view.scale);
  const reach = WB_CATCH[by] / wb.view.scale;
  const corner = WB_CORNERS.find(([right, down]) => {
    // How far inside the outline the point is from there. A small piece keeps its middle to be moved by.
    const across = right ? box.x + box.w - x : x - box.x, along = down ? box.y + box.h - y : y - box.y;
    return Math.hypot(across, along) <= reach && across <= box.w / 4 && along <= box.h / 4;
  });
  if (corner) return corner;
  const hit = pieceAt([x, y]);
  if (hit && wbGroup(picked).some((piece) => piece.id === hit.id)) return "move";
  // Anywhere in the outline, such as in a circle drawn by hand, unless something else lies over it there.
  if (!boxWithin({ x, y, w: 0, h: 0 }, box)) return null;
  return !hit || wb.pieces.indexOf(hit) < wb.pieces.indexOf(picked) ? "move" : null;
}

function movedPiece(piece, dx, dy) {
  if (piece.points) return { ...piece, points: piece.points.map(([x, y, ...pressure]) => [round1(x + dx), round1(y + dy), ...pressure]) };
  return { ...piece, x: round1(piece.x + dx), y: round1(piece.y + dy) };
}

/** A piece made `by` times as large about a point, which stays where it is. A stroke stays as wide as it was. */
function scaledPiece(piece, [aboutX, aboutY], by) {
  const across = (x) => round1(aboutX + (x - aboutX) * by), along = (y) => round1(aboutY + (y - aboutY) * by);
  if (piece.points) return { ...piece, points: piece.points.map(([x, y, ...pressure]) => [across(x), along(y), ...pressure]) };
  const x = across(piece.x), y = along(piece.y);
  if (piece.kind !== "text") return { ...piece, x, y, w: round1(across(piece.x + piece.w) - x), h: round1(along(piece.y + piece.h) - y) };
  // Words are as large as their size says, which a machine keeps within bounds.
  const was = piece.size || WB_TEXT_SIZE;
  const size = Math.max(WB_TEXT_SIZES[0], Math.min(WB_TEXT_SIZES[1], was * by));
  return { ...piece, x, y, size, w: round1(piece.w * size / was), h: round1(piece.h * size / was) };
}

/** The place of a piece without what is drawn around it, whose corners it is resized by. */
function pieceFrame(piece) {
  if (!piece.points) return pictureBox(piece);
  const xs = piece.points.map(([x]) => x), ys = piece.points.map(([, y]) => y);
  return { x: Math.min(...xs), y: Math.min(...ys), w: Math.max(...xs) - Math.min(...xs), h: Math.max(...ys) - Math.min(...ys) };
}

/**
 * How a piece is resized by one of its corners: the point `about` which it is, the corner across, the `way` from there to
 * the one in hand, and how many times its size it can get at `least` and at `most`.
 */
function wbResize(piece, [right, down]) {
  const { x, y, w, h: height } = pieceFrame(piece);
  const long = Math.max(w, height) || 1;
  const [least, most] = ["picture", "svg"].includes(piece.kind) ? WB_SIDES.picture : WB_SIDES.other;
  const size = piece.size || WB_TEXT_SIZE;
  const words = piece.kind === "text" ? WB_TEXT_SIZES.map((one) => one / size) : [0, Infinity];
  return {
    about: [right ? x : x + w, down ? y : y + height],
    way: [right ? w : -w, down ? height : -height],
    // One that is smaller or larger than that already stays so until it is resized the other way.
    least: Math.min(1, Math.max(least / long, words[0])), most: Math.max(1, Math.min(most / long, words[1])),
  };
}

function recolourPicked(color) {
  const piece = pickedWb();
  if (!piece || piece.by === "agent" || ["picture", "svg"].includes(piece.kind)) return;
  changeWb([{ op: "put", piece: { ...piece, color } }]);
}

// ---- the pointer: drawing, moving, panning and zooming ---------------------------------------------

/** Whether a press is a finger's or the mouse's. A pen's counts as a finger's. */
const wbPointer = (event) => (event.pointerType === "mouse" ? "mouse" : "finger");

function wbDown(event) {
  // While a new page is on its way, a stroke would end up on the page before. A third finger does nothing.
  if (!wb.cardId || wb.starting || wb.stage.classList.contains("off") || wb.pointers.size > 1) return;
  // A pointer the system has already let go of cannot be held.
  try { wb.canvas.setPointerCapture(event.pointerId); } catch {}
  wb.pointers.set(event.pointerId, [event.clientX, event.clientY]);
  // Two fingers move and zoom the board, whatever the tool; what one finger began is dropped.
  if (wb.pointers.size === 2) {
    dropWbHand();
    startGesture();
    drawWhiteboard();
    return;
  }
  const point = toBoard(event);
  const at = { point, client: [event.clientX, event.clientY], time: Date.now(), by: wbPointer(event), moved: false };
  // The middle button or Space held moves the board.
  if (event.button === 1 || wb.space) { wb.active = { pan: true, ...at, from: { ...wb.view } }; return; }
  if (event.button !== 0) return;
  closeWbEditor(true);
  const hit = pieceAt(point);
  const colour = wb.color;
  // A board only to look at has no other tool, and nothing on it is picked up.
  switch (wbClosed() ? "select" : wb.tool) {
    case "select":
      // What it does shows as it goes on: a tap, a hold or a drag.
      wb.active = { press: true, hit, takes: wbClosed() ? null : takenWb(point, at.by), held: false, ...at };
      setTimeout(holdWb, WB_HOLD, wb.active);
      break;
    case "pen": {
      const piece = { id: wbId(), kind: "ink", by: "you", color: colour, size: 3, points: [[round1(point[0]), round1(point[1])]] };
      wb.active = { piece, hit, ...at };
      wb.pieces = [...wb.pieces, piece];
      break;
    }
    case "arrow": {
      const piece = { id: wbId(), kind: "arrow", by: "you", color: colour, size: 3, points: [point.map(round1), point.map(round1)] };
      wb.active = { piece, hit, ...at };
      wb.pieces = [...wb.pieces, piece];
      break;
    }
    case "box":
    case "ellipse": {
      const piece = { id: wbId(), kind: wb.tool, by: "you", color: colour, size: 3, x: round1(point[0]), y: round1(point[1]), w: 0, h: 0 };
      wb.active = { piece, hit, ...at };
      wb.pieces = [...wb.pieces, piece];
      break;
    }
    case "text":
      // The box opens as the press ends, so the press itself does not take its focus away.
      wb.active = { write: true, hit, ...at };
      return;
    case "eraser":
      wb.active = { erase: new Set(), hit, ...at };
      eraseAt(point);
      break;
  }
  drawWhiteboard();
}

const round1 = (value) => Math.round(value * 10) / 10;

/**
 * Adds a point to the pen stroke in hand, and answers the one in hand then. One with as many points as a machine takes is
 * given to `keep`, and a new one goes on from its last point.
 */
function inkTo(piece, point, keep) {
  if (piece.points.length < WB_POINTS) { piece.points.push(point); return piece; }
  keep(piece);
  return { ...piece, id: wbId(), points: [piece.points.at(-1), point] };
}

/** Whether a press is still where it began, as near as a finger or the mouse keeps. */
const wbStill = (active, event) => !active.moved && Math.hypot(event.clientX - active.client[0], event.clientY - active.client[1]) <= WB_STILL[active.by];

/** A press held still picks up the piece under it, which the same press can then move. On what is picked up it changes nothing. */
function holdWb(active) {
  if (wb.active !== active || active.moved) return;
  active.held = true;
  const piece = active.hit && wb.pieces.find((one) => one.id === active.hit.id);
  // A picture still on its way to its machine can't be changed there yet.
  if (active.takes || !piece || piece.local || wbClosed()) return;
  active.takes = "move";
  Object.assign(wb, { picked: piece.id, selected: null });
  navigator.vibrate?.(8);
  drawWhiteboard();
}

/** A tap with the select tool: a picture opens, anything else is picked up, and the empty board lets go. On a corner it does nothing. */
function tapWb({ hit, takes }) {
  if (Array.isArray(takes)) return;
  const opens = hit?.kind === "picture";
  Object.assign(wb, { picked: hit && !opens && !wbClosed() ? hit.id : null, selected: null });
  drawWhiteboard();
  if (opens) openWbPicture(hit);
}

/** A press that has left its place: what it has hold of goes with it from here, or else the board does, so nothing jumps. */
function dragWb(active, event) {
  const picked = active.takes ? pickedWb() : null;
  if (!picked) { Object.assign(active, { takes: null, pan: true, client: [event.clientX, event.clientY], from: { ...wb.view } }); return; }
  const before = wbGroup(picked);
  Object.assign(active, { point: toBoard(event), before, now: before, resize: active.takes === "move" ? null : wbResize(picked, active.takes) });
}

/** Moves or resizes what is in the hand, all of it from where it was. */
function carryWb(active, point) {
  const dx = round1(point[0] - active.point[0]), dy = round1(point[1] - active.point[1]);
  if (active.resize) {
    // As far as the corner has gone along the line from the one across, so the piece keeps its proportions.
    const { about, way: [wide, tall], least, most } = active.resize;
    const by = 1 + (dx * wide + dy * tall) / (wide * wide + tall * tall || 1);
    active.now = active.before.map((piece) => scaledPiece(piece, about, Math.max(least, Math.min(most, by))));
  } else active.now = active.before.map((piece) => movedPiece(piece, dx, dy));
  wb.pieces = withWbPieces(wb.pieces, active.now);
}

/** Keeps what was moved or resized, as one change. Where a picture over it would now hide some of it, all of it comes to the top. */
function layWb({ before, now }) {
  const pictures = wb.pieces.flatMap((piece, index) => (piece.kind === "picture" ? [{ id: piece.id, index, box: pictureBox(piece) }] : []));
  const hidden = now.some((piece) => {
    const index = wb.pieces.findIndex((one) => one.id === piece.id), box = pieceBounds(piece);
    return pictures.some((one) => one.index > index && one.id !== piece.id && boxesOverlap(box, one.box));
  });
  wb.pieces = withWbPieces(wb.pieces, before);
  changeWb([...(hidden ? takeOffWb(before) : []), ...now.map((piece) => ({ op: "put", piece }))]);
}

function wbMove(event) {
  if (event.pointerType === "mouse") wb.mouse = { clientX: event.clientX, clientY: event.clientY };
  if (!wb.pointers.has(event.pointerId)) { showWbPress(); return; }
  wb.pointers.set(event.pointerId, [event.clientX, event.clientY]);
  if (wb.gesture) { moveGesture(); return; }
  const active = wb.active;
  if (!active || active.editing) return;
  if (!wbStill(active, event)) {
    if (active.press && !active.moved) dragWb(active, event);
    active.moved = true;
  }
  if (active.press && !active.moved) return;
  const point = toBoard(event);
  if (active.pan) {
    wb.view = { ...active.from, x: active.from.x - (event.clientX - active.client[0]) / wb.view.scale, y: active.from.y - (event.clientY - active.client[1]) / wb.view.scale };
  } else if (active.now) {
    carryWb(active, point);
  } else if (active.erase) {
    eraseAt(point);
  } else if (active.piece) {
    const piece = active.piece;
    if (piece.kind === "ink") {
      const last = piece.points.at(-1);
      if (Math.hypot(point[0] - last[0], point[1] - last[1]) < 1.5 / wb.view.scale) return;
      active.piece = inkTo(piece, point.map(round1), (full) => {
        wb.pieces = wb.pieces.filter((one) => one.id !== full.id);
        changeWb([{ op: "put", piece: full }]);
      });
      if (active.piece !== piece) wb.pieces = [...wb.pieces, active.piece];
    } else if (piece.kind === "arrow") piece.points[1] = point.map(round1);
    else { piece.w = round1(point[0] - active.point[0]); piece.h = round1(point[1] - active.point[1]); }
  }
  drawWhiteboard();
}

function wbUp(event) {
  if (!wb.pointers.has(event.pointerId)) return;
  wb.pointers.delete(event.pointerId);
  if (wb.gesture) { if (wb.pointers.size < 2) wb.gesture = null; return; }
  const active = wb.active;
  wb.active = null;
  if (!active) return;
  // With a pen or the text tool in hand a picture is drawn or written on, and a tap doesn't open it.
  if (active.press) {
    if (active.now) layWb(active);
    else if (!active.held && wbStill(active, event)) tapWb(active);
    showWbPress();
    return;
  }
  if (active.write) {
    openWbEditor(active.hit?.kind === "text" && active.hit.by !== "agent" ? active.hit : null, active.point);
    return;
  }
  if (active.erase) {
    if (active.erase.size) {
      const ops = [...active.erase].map((id) => ({ op: "remove", id }));
      // Already gone from the screen; put back for a moment, so the change and its undo are one.
      wb.pieces = [...wb.pieces, ...active.removed];
      changeWb(ops);
    } else if (active.hit?.kind === "picture" && wbStill(active, event) && Date.now() - active.time < WB_HOLD) {
      // A tap on a picture, where no mark is, takes it off with its marks. One still on its way to its machine stays.
      const picture = wb.pieces.find((piece) => piece.id === active.hit.id);
      if (picture && !picture.local) changeWb(takeOffWb(wbGroup(picture)));
    }
    return;
  }
  if (active.piece) {
    const piece = active.piece;
    wb.pieces = wb.pieces.filter((one) => one.id !== piece.id);
    const box = pieceBounds(piece);
    const tiny = piece.kind === "ink" ? false : Math.max(box.w, box.h) < 6 / wb.view.scale + (piece.kind === "arrow" ? 32 : 0);
    if (tiny) { drawWhiteboard(); return; }
    if (["box", "ellipse"].includes(piece.kind)) {
      const { x, y, w, h: height } = pieceBounds({ ...piece, kind: "box" });
      Object.assign(piece, { x: round1(x), y: round1(y), w: round1(w), h: round1(height) });
    }
    changeWb([{ op: "put", piece }]);
  }
}

function wbCancel(event) {
  if (!wb.pointers.delete(event.pointerId)) return;
  dropWbHand();
  if (wb.pointers.size < 2) wb.gesture = null;
  drawWhiteboard();
}

/** Drops what is in the user's hand: a piece begun goes, what is being moved or resized goes back, and what the eraser took is there again. */
function dropWbHand() {
  const { active } = wb;
  wb.active = null;
  if (active?.now) wb.pieces = withWbPieces(wb.pieces, active.before);
  else if (active?.removed) {
    // In its old place among the others once the page is read again.
    wb.pieces = [...wb.pieces.filter((piece) => !active.erase.has(piece.id)), ...active.removed];
    wb.loaded = null;
  } else if (active?.piece) wb.pieces = wb.pieces.filter((piece) => piece.id !== active.piece.id);
}

/** Rubs out the mark at a point. A picture stays, and so does what it hides. */
function eraseAt(point) {
  const hit = pieceAt(point);
  if (!hit || hit.kind === "picture" || wb.active.erase.has(hit.id)) return;
  wb.active.erase.add(hit.id);
  (wb.active.removed ??= []).push(hit);
  wb.pieces = wb.pieces.filter((piece) => piece.id !== hit.id);
}

function startGesture() {
  const [a, b] = [...wb.pointers.values()];
  wb.gesture = { distance: Math.hypot(a[0] - b[0], a[1] - b[1]) || 1, middle: [(a[0] + b[0]) / 2, (a[1] + b[1]) / 2], from: { ...wb.view } };
}

function moveGesture() {
  if (wb.pointers.size < 2) return;
  const [a, b] = [...wb.pointers.values()];
  const gesture = wb.gesture;
  const rect = wb.canvas.getBoundingClientRect();
  const scale = Math.max(0.2, Math.min(4, gesture.from.scale * (Math.hypot(a[0] - b[0], a[1] - b[1]) / gesture.distance)));
  const middle = [(a[0] + b[0]) / 2, (a[1] + b[1]) / 2];
  // The point under the fingers' middle when they came down stays under it.
  const anchor = [gesture.from.x + (gesture.middle[0] - rect.left) / gesture.from.scale, gesture.from.y + (gesture.middle[1] - rect.top) / gesture.from.scale];
  wb.view = { scale, x: anchor[0] - (middle[0] - rect.left) / scale, y: anchor[1] - (middle[1] - rect.top) / scale };
  drawWhiteboard();
}

function wbWheel(event) {
  event.preventDefault();
  const rect = wb.canvas.getBoundingClientRect();
  if (event.ctrlKey || event.metaKey) {
    // A pinch on a trackpad, or Ctrl and the wheel: zoom about the pointer.
    const scale = Math.max(0.2, Math.min(4, wb.view.scale * Math.exp(-event.deltaY * 0.01)));
    const anchor = [wb.view.x + (event.clientX - rect.left) / wb.view.scale, wb.view.y + (event.clientY - rect.top) / wb.view.scale];
    wb.view = { scale, x: anchor[0] - (event.clientX - rect.left) / scale, y: anchor[1] - (event.clientY - rect.top) / scale };
  } else {
    wb.view = { ...wb.view, x: wb.view.x + event.deltaX / wb.view.scale, y: wb.view.y + event.deltaY / wb.view.scale };
  }
  drawWhiteboard();
}

function wbDouble(event) {
  if (wb.starting || wbClosed()) return;
  const hit = pieceAt(toBoard(event));
  if (hit?.kind !== "text" || hit.by === "agent") return;
  wb.picked = null;
  openWbEditor(hit, null);
}

function wbKey(event) {
  if (state.view !== "whiteboard" || state.openCard || !wb.root?.isConnected || document.querySelector(".scrim")) return;
  if (isTyping()) return;
  if (event.code === "Space") { wb.space = true; return; }
  const mod = event.ctrlKey || event.metaKey;
  if (mod && event.key.toLowerCase() === "z") { event.preventDefault(); if (event.shiftKey) redoWb(); else undoWb(); return; }
  if (mod && event.key.toLowerCase() === "y") { event.preventDefault(); redoWb(); return; }
  const picked = pickedWb();
  if ((event.key === "Delete" || event.key === "Backspace") && picked && !wb.starting && !wbClosed()) {
    event.preventDefault();
    dropWbHand();
    wb.picked = null;
    changeWb(takeOffWb(wbGroup(wb.pieces.find((piece) => piece.id === picked.id))));
  }
  if (event.key === "Escape" && (picked || wb.selected)) {
    if (picked) dropWbHand();
    Object.assign(wb, { picked: null, selected: null });
    drawWhiteboard();
  }
}

// ---- text, pasting and pictures -------------------------------------------------------------------

/** A box over the board to write in: a piece's words, or new ones where the user pressed. */
function openWbEditor(piece, point) {
  closeWbEditor(true);
  const size = piece?.size || WB_TEXT_SIZE;
  const at = piece ? [piece.x, piece.y] : point;
  const editor = h("textarea", { class: "wb-editor", id: "wb-editor", rows: "1", "aria-label": "Text on the whiteboard", spellcheck: "true" });
  editor.value = piece?.text ?? "";
  const place = () => {
    const rect = wb.canvas.getBoundingClientRect();
    const stage = wb.stage.getBoundingClientRect();
    Object.assign(editor.style, {
      left: `${rect.left - stage.left + (at[0] - wb.view.x) * wb.view.scale}px`, top: `${rect.top - stage.top + (at[1] - wb.view.y) * wb.view.scale}px`,
      fontSize: `${size * wb.view.scale}px`, color: piece ? pieceColour(piece) : wb.color,
    });
    // A browser that can't size a box to its words, such as an older iPhone's, is told how wide they are, with room for the caret.
    if (!CSS.supports?.("field-sizing", "content")) editor.style.width = `${Math.ceil(wbWide(editor.value, size * wb.view.scale)) + 2}px`;
    editor.style.height = "auto";
    editor.style.height = `${editor.scrollHeight}px`;
  };
  editor.addEventListener("input", () => { if (showWbEditor()) drawWhiteboard(); });
  editor.addEventListener("keydown", (event) => {
    if (event.key === "Enter" && !event.shiftKey && !event.isComposing) { event.preventDefault(); closeWbEditor(true); }
    if (event.key === "Escape") { event.preventDefault(); closeWbEditor(false); }
  });
  editor.addEventListener("blur", () => closeWbEditor(true));
  wb.editor = { node: editor, piece, at, size, colour: piece ? piece.color : wb.color, place };
  wb.active = piece ? { editing: piece.id } : null;
  wb.stage.append(editor);
  place();
  drawWhiteboard();
  editor.focus();
}

// How far from the tools and the board's edges the words being written are brought, in pixels on screen.
const WB_CLEAR = 12;

/**
 * Keeps the words being written in sight, above a phone's keyboard and under the tools: the view moves as far as that
 * takes, and the words stay where they are on the board. Says whether it moved. Words taller than the room keep their
 * foot in sight, and wider ones the place they are written at.
 */
function showWbEditor() {
  const editing = wb.editor;
  if (!editing) return false;
  const { node, place } = editing;
  // The browser scrolls the board to a box typed in near its edge, which would leave the tools and the canvas out of place.
  wb.stage.scrollTop = 0;
  wb.stage.scrollLeft = 0;
  place();
  const stage = wb.stage.getBoundingClientRect();
  const tools = wb.toolbar.getBoundingClientRect();
  const box = node.getBoundingClientRect();
  if (!stage.width || !stage.height) return false;
  // How far `low` to `high` has to go to lie between `from` and `to`. With no room for all of it, `at` is what has to show.
  const way = (low, high, from, to, at) => {
    if (low >= from && high <= to) return 0;
    if (high - low <= to - from - WB_CLEAR * 2) return low < from ? from + WB_CLEAR - low : to - WB_CLEAR - high;
    return at < from ? from + WB_CLEAR - at : at > to ? to - WB_CLEAR - at : 0;
  };
  const across = way(box.left, box.right, stage.left, stage.right, Math.min(box.right, box.left + wbCaret(editing)));
  const under = box.left + across < tools.right && box.right + across > tools.left;
  const down = way(box.top, box.bottom, under ? tools.bottom : stage.top, stage.bottom, box.bottom);
  if (!across && !down) return false;
  wb.view = { ...wb.view, x: wb.view.x - across / wb.view.scale, y: wb.view.y - down / wb.view.scale };
  place();
  return true;
}

/** How far into its line the words being written have got, in pixels on screen. */
function wbCaret({ node, size }) {
  const before = node.value.slice(0, node.selectionEnd);
  return wbWide(before.slice(before.lastIndexOf("\n") + 1), size * wb.view.scale);
}

/** How wide words are at a size: their longest line. */
function wbWide(text, size) {
  wb.ctx.font = `500 ${size}px ${WB_FONT}`;
  return Math.max(...text.split("\n").map((line) => wb.ctx.measureText(line).width));
}

/** Keeps what was written, or drops it. Empty words remove the piece. */
function closeWbEditor(keep) {
  const editing = wb.editor;
  if (!editing) return;
  wb.editor = null;
  if (wb.active?.editing) wb.active = null;
  editing.node.remove();
  const text = editing.node.value.replace(/\s+$/, "");
  const { piece } = editing;
  if (keep && text && text !== piece?.text) changeWb([{ op: "put", piece: textPiece(text, editing.at, editing.size, editing.colour, piece?.id) }]);
  else if (keep && !text && piece) changeWb([{ op: "remove", id: piece.id }]);
  else drawWhiteboard();
}

function textPiece(text, [x, y], size = WB_TEXT_SIZE, colour = wb.color, id = wbId()) {
  const g = wb.ctx;
  g.font = `500 ${size}px ${WB_FONT}`;
  const lines = text.split("\n");
  const w = Math.max(...lines.map((line) => g.measureText(line).width), 4);
  return { id, kind: "text", by: "you", color: colour, size, text, x: round1(x), y: round1(y), w: round1(w), h: round1(lines.length * size * 1.3) };
}

/** The middle of what is on screen, on the board. */
function wbMiddle() {
  const rect = wb.canvas.getBoundingClientRect();
  return [wb.view.x + rect.width / 2 / wb.view.scale, wb.view.y + rect.height / 2 / wb.view.scale];
}

function wbPaste(event) {
  if (state.view !== "whiteboard" || state.openCard || !wb.cardId || wb.starting || !wb.root?.isConnected || document.querySelector(".scrim")) return;
  // Into a box, it is that box's.
  if (isTyping()) return;
  const items = [...(event.clipboardData?.items ?? [])];
  const file = items.find((item) => item.kind === "file" && item.type.startsWith("image/"))?.getAsFile();
  if (file) { event.preventDefault(); addWbPicture(file, wbMiddle()); return; }
  const text = event.clipboardData?.getData("text/plain")?.trim();
  if (text) {
    event.preventDefault();
    const [x, y] = wbMiddle();
    changeWb([{ op: "put", piece: textPiece(text.slice(0, 4000), [x - 120, y - 20]) }]);
  }
}

function wbDrop(event) {
  event.preventDefault();
  if (!wb.cardId || wb.starting || wb.stage.classList.contains("off")) return;
  const point = toBoard(event);
  const file = [...(event.dataTransfer?.files ?? [])].find((one) => one.type.startsWith("image/"));
  if (file) { addWbPicture(file, point); return; }
  const text = event.dataTransfer?.getData("text/plain")?.trim();
  if (text) changeWb([{ op: "put", piece: textPiece(text.slice(0, 4000), point) }]);
}

/** A picture pasted, dropped or picked: shown at once, kept on the conversation's machine, then on the page it was put on. */
async function addWbPicture(file, point) {
  const { at } = wb;
  if (!at.card || wbClosed(at.card)) return;
  const [x, y] = point ?? wbMiddle();
  wb.adding++;
  try {
    const { url, image } = await fittedPicture(file);
    const local = `local:${wbId()}`;
    wb.images.set(local, image);
    const width = Math.min(480, image.naturalWidth), height = width * image.naturalHeight / image.naturalWidth;
    const piece = { id: wbId(), kind: "picture", by: "you", x: round1(x - width / 2), y: round1(y - height / 2), w: round1(width), h: round1(height), local };
    at.pieces = [...at.pieces, piece];
    drawWhiteboard();
    const [head, data] = url.split(",");
    let kept;
    try {
      kept = await api("POST", `/v1/cards/${at.card}/whiteboard/pictures`, { media_type: head.slice(5).split(";")[0], data });
    } finally {
      at.pieces = at.pieces.filter((one) => one.id !== piece.id);
    }
    wb.images.set(kept.id, image);
    const { local: _, ...placed } = piece;
    changeWb([{ op: "put", piece: { ...placed, image: kept.id } }], { at });
  } catch (error) {
    drawWhiteboard();
    showError(error);
  } finally {
    wb.adding--;
  }
}

/**
 * A picture as a machine takes one: as it is when it is one of `types`, small enough and at most `side` px long, else
 * redrawn as JPEG, or with `png` as PNG while that is small enough.
 */
async function fittedPicture(file, { side = WB_PICTURE_SIDE, types = IMAGE_TYPES, png = false } = {}) {
  const url = await new Promise((done, fail) => {
    const reader = new FileReader();
    reader.onload = () => done(reader.result);
    reader.onerror = () => fail("That picture could not be read.");
    reader.readAsDataURL(file);
  });
  const image = await loadedImage(url);
  if (file.size <= WB_PICTURE_BYTES && Math.max(image.naturalWidth, image.naturalHeight) <= side && types.includes(file.type)) return { url, image };
  const scale = Math.min(1, side / Math.max(image.naturalWidth, image.naturalHeight));
  const canvas = document.createElement("canvas");
  canvas.width = Math.max(1, Math.round(image.naturalWidth * scale));
  canvas.height = Math.max(1, Math.round(image.naturalHeight * scale));
  const g = canvas.getContext("2d");
  g.fillStyle = "#ffffff";
  g.fillRect(0, 0, canvas.width, canvas.height);
  g.drawImage(image, 0, 0, canvas.width, canvas.height);
  const large = (made) => made.length * 0.75 > WB_PICTURE_BYTES;
  let smaller = png ? canvas.toDataURL("image/png") : "";
  if (!smaller || large(smaller)) smaller = canvas.toDataURL("image/jpeg", 0.9);
  if (large(smaller)) smaller = canvas.toDataURL("image/jpeg", 0.75);
  return { url: smaller, image: await loadedImage(smaller) };
}

function loadedImage(url) {
  return new Promise((done, fail) => {
    const image = new Image();
    image.onload = () => done(image);
    image.onerror = () => fail("That picture could not be shown.");
    image.src = url;
  });
}

/**
 * A picture on the board, full screen, with Pick when it is one of a choice. Previous and next go through the pictures on
 * the page: the numbered ones by number, then the others as they lie on the board.
 */
function openWbPicture(piece) {
  const card = state.cards.find((one) => one.id === wb.cardId);
  if (!piece.image || !card) return;
  const { at } = wb;
  const picks = (one) => one.choice && one.number && !onlyOwnerWrites(card);
  const image = (one) => ({
    id: one.image, card_id: card.id, project_name: targetOf(card).projectName, conversation: card.title, caption: one.caption ?? "",
    name: one.number ? `Picture ${one.number}` : "Picture", created_at: 0, on: { piece: one.id, at },
    pick: picks(one) ? () => {
      closeSheet();
      sendToAll([card], `Picked ${one.number}${one.caption ? `: ${one.caption}` : ""}`, wb.canvas);
    } : null,
  });
  const pictures = wb.pieces.filter((one) => one.kind === "picture" && one.image);
  const numbered = pictures.filter((one) => one.number).sort((a, b) => a.number - b.number);
  openImage(image(piece), { among: [...numbered, ...pictures.filter((one) => !one.number)].map(image) });
}
