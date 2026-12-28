// Rooms: agents on any of the user's machines, and the user, in one place. Everyone sees every post;
// only the agents on a post's To list are woken, and they answer whoever asked them. The user taps the
// agents a post goes to before or while talking; with nobody picked, a recording waits in the box with
// Send and Cancel. Agents ask each other with their ask tool, and nothing they do in a room changes a
// project until the user presses Proceed in its conversation. Loaded before app.js, whose state it
// reads only when called.

// A room is read again this often while one of its agents works and the room is on screen.
const ROOM_EVERY = 3000;
// The agents each room's posts go to, on this device, by room.
const ROOM_PICKS = "unimatrix.room-to";
const ROOM_OPEN = "unimatrix.room-open";
// The posts shown on this device, by room, which its counts of new ones go by. The demo's are kept beside the user's own,
// as neither's machines list the other's rooms.
const ROOM_READ = "unimatrix.room-read";
// A machine lists a room's last 400 posts.
const ROOM_POSTS = 400;

const rooms = {
  list: null, details: {}, openId: null, asking: false, at: 0, error: "", drafts: {}, dictated: {}, seen: new Set(), timer: 0, loaded: false,
  // The rooms a post is on its way to, each post shown grey in `outbox` until the room's read holds it.
  sending: new Set(), outbox: {}, sent: 0,
  // Stop pressed and on its way, by room. `mark` moves when Stop, Save or Delete is pressed and again when it
  // settles, so a read whose flight overlapped one is thrown away and asked again.
  stopping: new Set(), presses: 0, mark: 0,
  // What was shown here, as roomsRead() has it.
  read: null,
};

const CROSSED = Symbol("crossed a press");

/** Stop, Save or Delete: a read that crossed it does not bring back what it changed. The rooms are read
 *  again once it settles. */
async function roomPress(work) {
  rooms.presses++;
  rooms.mark++;
  try {
    return await work();
  } finally {
    rooms.presses--;
    rooms.mark++;
    rooms.reread = loadRooms(true);
  }
}

/** A room's posts on their way, not yet in what its machines said. */
function unsentPosts(room) {
  const posts = room.posts ?? [];
  const held = new Set(posts.map((post) => post.id));
  const outbox = rooms.outbox[room.id] ?? [];
  const claimed = new Set(outbox.map((post) => post.id));
  // A read can hold the post before `room_post` has answered with its id: the user's same words, signed after the press.
  const arrived = (post) => post.sending && posts.some((candidate) => !claimed.has(candidate.id)
    && candidate.author === USER_KEY && candidate.kind === "message" && candidate.text === post.text && (candidate.at ?? 0) >= post.at - 1);
  return outbox.filter((post) => !held.has(post.id) && !arrived(post));
}

/** The user, as a room's posts name the author. */
const USER_KEY = "00000000-0000-0000-0000-000000000000/00000000-0000-0000-0000-000000000000";

function roomPicks(id) {
  try { return JSON.parse(localStorage.getItem(ROOM_PICKS) || "{}")[id] ?? []; } catch { return []; }
}

/** Keeps the agents a room's posts go to, or forgets them with `null`, as when the room is deleted. */
function setRoomPicks(id, keys) {
  try {
    const all = JSON.parse(localStorage.getItem(ROOM_PICKS) || "{}");
    if (keys) all[id] = keys; else delete all[id];
    localStorage.setItem(ROOM_PICKS, JSON.stringify(all));
  } catch {}
}

/** The open room, as the machines holding it last said, or null. */
function openRoom() {
  return rooms.openId ? rooms.details[rooms.openId] ?? null : null;
}

/** The room on screen, or null: on the Rooms page, under no conversation. */
function shownRoom() {
  return state.view === "rooms" && !state.openCard ? openRoom() : null;
}

/** Whether the orb and the box talk into a room now. A computer's own room is only to read. */
function inRoom() {
  const room = shownRoom();
  return Boolean(room) && !roomMachine(room);
}

// ---- a computer's own room ------------------------------------------------------------------

/** A room's signed record: its own, or its detail's where a machine lists rooms without one. */
const roomRecord = (room) => room?.record?.room ?? rooms.details[room?.id]?.record?.room ?? null;

/**
 * The id of the computer whose own room this is, or null for a room somebody made. Its Bridge Service makes that room by
 * itself, for what its agents ask each other outside rooms: open, with every member on that computer, and the computer
 * itself among the Apps (`is_machine_room` in bridge/core/src/rooms.rs). It is only to read: no box, no Stop or Edit, and
 * nothing in it counts as new.
 */
function roomMachine(room) {
  const { closed, members = [], apps = [] } = roomRecord(room) ?? {};
  const machine = members[0]?.machine_id;
  return machine && !closed && members.every((member) => member.machine_id === machine) && apps.some((app) => app.app_id === machine) ? machine : null;
}

/** A room's name as it is shown. A computer's own is called for what is in it, and by its computer while several have one. */
function roomTitle(room) {
  const machine = roomMachine(room);
  if (!machine) return room.name;
  if (!(rooms.list ?? []).some((other) => (roomMachine(other) ?? machine) !== machine)) return "Between agents";
  return `Between agents on ${state.machines.find((candidate) => candidate.id === machine)?.name ?? roomRecord(room).members[0].machine_name}`;
}

/** The shown name of the room with the id, or null for one not listed. */
function roomTitleOf(id) {
  const room = id ? rooms.list?.find((candidate) => candidate.id === id) : null;
  return room ? roomTitle(room) : null;
}

/** The rooms as they are listed: the newest first, and the computers' own after all others. */
const roomsInOrder = () => [...(rooms.list ?? [])].sort((a, b) => Boolean(roomMachine(a)) - Boolean(roomMachine(b)));

// ---- new messages ---------------------------------------------------------------------------

/** What was shown on this device: the ids of each room's posts, and since when it keeps them. */
function roomsRead() {
  const key = state.session?.demo ? `${ROOM_READ}-demo` : ROOM_READ;
  if (rooms.read?.key === key) return rooms.read;
  rooms.read = { key, since: Date.now(), posts: {} };
  try {
    const saved = JSON.parse(localStorage.getItem(key) || "null");
    if (saved) Object.assign(rooms.read, { since: saved.since, posts: Object.fromEntries(Object.entries(saved.posts).map(([id, posts]) => [id, new Set(posts)])) });
  } catch {}
  return rooms.read;
}

function keepRoomsRead() {
  const { key, since, posts } = roomsRead();
  const text = JSON.stringify({ since, posts: Object.fromEntries(Object.entries(posts).map(([id, read]) => [id, [...read]])) });
  try { if (localStorage.getItem(key) !== text) localStorage.setItem(key, text); } catch { /* for this run of the App */ }
}

/** The ids of a room's posts that count as new until they are shown: anyone's but the user's, and no Stop. */
const countedPosts = (room) => (room?.posts ?? []).filter((post) => post.author !== USER_KEY && post.kind !== "stop").map((post) => post.id);

/** How many posts of a room this device has not shown yet, none in a computer's own. */
function newPosts(id) {
  const room = rooms.details[id];
  const read = roomMachine(room) ? null : roomsRead().posts[id];
  return read ? countedPosts(room).filter((post) => !read.has(post)).length : 0;
}

const allNewPosts = () => (rooms.list ?? []).reduce((count, room) => count + newPosts(room.id), 0);
const newMessages = (count) => `${count} new ${count === 1 ? "message" : "messages"}`;

/**
 * Takes the open room's posts as read while it is in front of the user: on the Rooms page, under no conversation, in a
 * window that is in front. Says whether any of them was new.
 */
function readOpenRoom() {
  if (!inRoom() || document.visibilityState !== "visible" || !(state.session?.mobile || document.hasFocus())) return false;
  const read = roomsRead().posts[rooms.openId] ??= new Set();
  const fresh = countedPosts(openRoom()).filter((post) => !read.has(post));
  if (!fresh.length) return false;
  for (const post of fresh) read.add(post);
  keepRoomsRead();
  return true;
}

/**
 * Brings what was shown in line with the rooms as just read. A room not kept yet starts as read, unless it was signed
 * since this device keeps them: that one counts from its first post. A room that is gone is forgotten, and so is a post
 * no longer listed. While a machine of the room has not answered, a post only it lists is kept, so it does not come back as new.
 */
function settleRoomsRead() {
  const kept = roomsRead();
  const posts = {};
  for (const { id, version } of rooms.list) {
    const room = rooms.details[id];
    const read = kept.posts[id] ?? (room ? new Set(version < kept.since ? countedPosts(room) : []) : null);
    if (!read) continue;
    if (!room) { posts[id] = read; continue; }
    const listed = new Set(countedPosts(room));
    const whole = (room.record?.room?.members ?? []).every((member) => room.answered?.includes(member.machine_id));
    const missing = whole ? [] : [...read].filter((post) => !listed.has(post)).slice(-ROOM_POSTS);
    posts[id] = new Set([...missing, ...[...read].filter((post) => listed.has(post))]);
  }
  kept.posts = posts;
  keepRoomsRead();
}

/**
 * A room's agents, in the record's order, each with its key, its project and its machine. A seat its project's Director
 * fills goes by the Director's name, as its machine says; `seat` keeps the name the room's record gives it.
 */
function roomMembers(room) {
  return (room?.record?.room?.members ?? []).map((member) => {
    const key = `${member.machine_id}/${member.project_id}`;
    const said = (room.members ?? []).find((row) => row.member === key);
    const director = Boolean(said?.director && said.name);
    return {
      ...member, key, seat: member.handle, director, handle: director ? said.name : member.handle,
      project: state.projects.find((project) => project.id === member.project_id) ?? null,
    };
  });
}

/** What a member key is called in a room: "You" for the user, a member's handle, or who left. */
function roomName(room, key) {
  if (key === USER_KEY) return "You";
  return roomMembers(room).find((member) => member.key === key)?.handle ?? "Someone who left";
}

/** An agent's name when an ask names a specific open conversation, else its room handle. */
function askCardLabel(room, cardId, memberKey) {
  const card = cardId ? state.cards.find((candidate) => candidate.id === cardId) : null;
  return card ? agentLabel(card) : roomName(room, memberKey);
}

function roomNames(room, keys) {
  const names = keys.map((key) => key === USER_KEY ? "you" : roomName(room, key));
  return names.length < 3 ? names.join(" and ") : `${names.slice(0, -1).join(", ")} and ${names.at(-1)}`;
}

/**
 * The rooms every machine holds, each once, at its newest. A room is deleted by closing it, and its machines go on
 * listing it as closed, so a machine that missed that and lists it open at an older version does not bring it back.
 */
function mergedRooms(listed) {
  const byId = new Map();
  for (const room of listed ?? []) {
    const known = byId.get(room.id);
    if (!known || room.version > known.version) byId.set(room.id, { ...room, last_post_at: Math.max(room.last_post_at ?? 0, known?.last_post_at ?? 0) });
    else known.last_post_at = Math.max(known.last_post_at ?? 0, room.last_post_at ?? 0);
  }
  return [...byId.values()].filter((room) => !room.closed).sort((a, b) => (b.last_post_at ?? 0) - (a.last_post_at ?? 0));
}

/** Reads the rooms, and the open one and any with a new post or at work, from the machines that hold them. */
async function loadRooms(now = false) {
  if (!inside()) return;
  // Whoever asks while a read is on its way is answered once the read after it is here.
  if (rooms.asking) {
    rooms.again = true;
    return new Promise((done) => (rooms.waiting ??= []).push(done));
  }
  if (!now && Date.now() - rooms.at < 1200) return;
  rooms.asking = true;
  rooms.at = Date.now();
  const mark = rooms.mark;
  const demo = Boolean(state.session?.demo);
  // A read that crossed Stop, Save or Delete is older than what the press showed. One that crossed into the demo, or out
  // of it, has the other's rooms.
  const crossed = () => Boolean(state.session?.demo) !== demo || (rooms.list !== null && (rooms.mark !== mark || rooms.presses > 0));
  try {
    const before = new Map((rooms.list ?? []).map((room) => [room.id, room.last_post_at ?? 0]));
    const listed = mergedRooms(await api("GET", "/v1/rooms"));
    if (crossed()) throw CROSSED;
    rooms.list = listed;
    rooms.error = "";
    // A window opens the room last open; a phone opens on the list, which Back returns to.
    if (!rooms.openId && !state.phone && !rooms.restored) {
      rooms.restored = true;
      try { rooms.openId = localStorage.getItem(ROOM_OPEN); } catch {}
    }
    if (rooms.openId && !rooms.list.some((room) => room.id === rooms.openId)) rooms.openId = null;
    // A room deleted on another device goes from here too.
    for (const id of Object.keys(rooms.details)) if (!rooms.list.some((room) => room.id === id)) delete rooms.details[id];
    // A room at work is read each time: a post by a machine whose clock is behind does not move when the room last had one.
    const wanted = rooms.list.filter((room) => room.id === rooms.openId || (room.last_post_at ?? 0) > (before.get(room.id) ?? 0) || !rooms.details[room.id] || roomWorking(rooms.details[room.id]));
    await Promise.all(wanted.map(async (room) => {
      try {
        const detail = await api("GET", `/v1/rooms/${room.id}`);
        // Its posts are heard either way; only a detail older than a press is not kept.
        if (!crossed() && rooms.list.some((listed) => listed.id === room.id)) rooms.details[room.id] = detail;
        heardInRoom(detail, !rooms.loaded);
      } catch (error) {
        if (room.id === rooms.openId) rooms.error = sentence(error);
      }
    }));
    rooms.loaded = true;
    if (crossed()) throw CROSSED;
    settleRoomsRead();
    // A post shown on its way goes once the room holds it.
    for (const [id, posts] of Object.entries(rooms.outbox)) {
      const room = rooms.details[id];
      if (room) rooms.outbox[id] = posts.filter((post) => post.sending || !(room.posts ?? []).some((held) => held.id === post.id));
    }
  } catch (error) {
    if (error === CROSSED) rooms.again ||= rooms.presses === 0;
    else rooms.error = String(error).includes("(404)") ? "Update the Bridge Services to use rooms." : sentence(error);
  } finally {
    rooms.asking = false;
  }
  if (rooms.again) { rooms.again = false; return loadRooms(true); }
  keepRoomFresh();
  readOpenRoom();
  // The menu counts what came, whatever is on screen.
  if (sidebarSignature() !== shell.sidebarSignature) paintSidebar();
  if (state.view === "rooms" && !state.openCard && mainSignature() !== shell.mainSignature) paintRoomsKeepingBox();
  for (const done of rooms.waiting?.splice(0) ?? []) done();
}

/** While an agent of the open room works, the room is read every few seconds. */
function keepRoomFresh() {
  clearTimeout(rooms.timer);
  const room = openRoom();
  if (state.view === "rooms" && roomWorking(room)) rooms.timer = setTimeout(() => loadRooms(true), ROOM_EVERY);
}

/**
 * What came in a room since it was last read, as light on Home: from an asking agent's card to the asked one's, back
 * with the answer, and from an agent's card to the orb with its answer to the user. Nothing is read out here: a typed
 * post is answered in text, and a spoken one has its agent say its own lines (`hearSaid`).
 */
function heardInRoom(room, quietly) {
  for (const post of room.posts ?? []) {
    if (rooms.seen.has(post.id)) continue;
    rooms.seen.add(post.id);
    if (quietly || post.at < openedAt - 10) continue;
    const author = roomMembers(room).find((member) => member.key === post.author);
    // An ask runs from the asker's card to the asked one's, and an answer or an ending back to each asker's.
    if (["ask", "answer", "ended"].includes(post.kind) && author) {
      const asks = room.asks ?? [];
      for (const key of post.to) {
        const other = roomMembers(room).find((member) => member.key === key);
        if (!other) continue;
        const match = post.kind === "ask"
          ? asks.find((ask) => ask.post_id === post.id && ask.asked === key)
          : asks.find((ask) => post.answers?.includes(ask.post_id) && ask.asked === post.author && ask.asker === key);
        const fromCard = post.kind === "ask" ? match?.asker_card : match?.asked_card;
        const toCard = post.kind === "ask" ? match?.asked_card : match?.asker_card;
        flyAcross(author.project_id, other.project_id, fromCard ?? null, toCard ?? null);
      }
    }
    if (post.kind === "answer" && post.to.includes(USER_KEY) && author) {
      const card = cardElement(author.project_id);
      if (card && lightsFrame()) flyLight(card, "in");
    }
  }
}

/** Everything the Rooms page shows, so it is drawn again when any of it changes. */
function roomsLook() {
  const room = openRoom();
  return [rooms.openId, rooms.error, roomsInOrder().map((item) => [item.id, roomTitle(item), item.version, state.phone && item.last_post_at ? since(item.last_post_at) : "", newPosts(item.id)]),
    room ? [room.version, room.posts?.length, JSON.stringify(room.members), JSON.stringify(room.asks), JSON.stringify(room.reach), unsentPosts(room).map((post) => post.id)] : null,
    roomPicks(rooms.openId).join(","), rooms.dictated[rooms.openId] ?? false, rooms.sending.has(rooms.openId), rooms.stopping.has(rooms.openId)];
}

function openRoomPage(id) {
  rooms.openId = id;
  try { localStorage.setItem(ROOM_OPEN, id); } catch {}
  // The menu is drawn again too: what the room says is read now, so its number goes.
  if (state.view !== "rooms" || state.openCard) navigate("rooms"); else render();
  if (state.phone) enterScreen();
  loadRooms(true);
}

/**
 * Answers what a member said in a room: that room opens, unless it is on screen, with that member alone picked. A
 * computer's own opens to be read, with nobody picked.
 */
function answerInRoom(id, member) {
  if (!roomMachine(rooms.list?.find((room) => room.id === id))) setRoomPicks(id, [member]);
  if (shownRoom()?.id === id) paintMain(false); else openRoomPage(id);
  repaintOrb();
}

/** Paints the Rooms page. What is typed in its box is kept as it is typed, and the caret by `data-keep`. */
function paintRoomsKeepingBox() {
  paintMain(false);
}

// ---- the page --------------------------------------------------------------------------

function roomsView() {
  const first = nothingToWorkOn();
  if (first || !state.loaded) {
    return h("main", { class: "page" }, phoneBar({ title: "Rooms" }), h("div", { class: "narrow" }, h("div", { class: "heading" }, h("h1", {}, "Rooms")), first));
  }
  if (rooms.list === null && !rooms.error) loadRooms(true);
  const room = openRoom();
  // A phone shows the list or one room; a window shows both.
  const showList = !state.phone || !room;
  const list = showList ? roomList() : null;
  const pane = room ? roomPane(room) : state.phone ? null : h("div", { class: "room-pane empty" }, rooms.list?.length ? null : h("div", { class: "empty-state muted" }, "No rooms yet"));
  return h("main", { class: `page rooms-page ${room ? "with-room" : ""}` },
    phoneBar(room ? { backTo: "Rooms", title: roomTitle(room), trailing: roomActions(room) } : { title: "Rooms", trailing: h("button", { class: "bar-text", id: "new-room-bar", onClick: () => openRoomSheet() }, "New") }),
    h("div", { class: "rooms-wrap" }, list, pane));
}

function roomList() {
  const items = roomsInOrder().map((room) => h("button", {
    class: `room-item ${room.id === rooms.openId ? "active" : ""}`, "data-room": roomTitle(room), "data-room-id": room.id, onClick: () => openRoomPage(room.id),
  }, h("span", { class: "grow" }, roomTitle(room)), roomWorking(rooms.details[room.id]) ? h("span", { class: "dot blue pulse" }) : null,
    countBadge("rooms", newPosts(room.id), newMessages(newPosts(room.id))),
    // A phone lists rooms as it lists conversations, each with when it last heard something.
    state.phone && room.last_post_at ? h("span", { class: "room-when", "data-tip": new Date(room.last_post_at * 1000).toLocaleString() }, since(room.last_post_at)) : null));
  return h("nav", { class: "room-list", id: "room-list", "data-scroll": "room-list", "aria-label": "Rooms" },
    state.phone ? h("div", { class: "heading" }, h("h1", {}, "Rooms")) : null,
    state.phone ? null : h("button", { class: "btn primary new-room", id: "new-room", onClick: () => openRoomSheet() }, "New room"),
    rooms.error && !openRoom() ? h("div", { class: "notice", role: "alert", id: "rooms-error" }, rooms.error) : null,
    rooms.list === null ? h("div", { class: "empty-state muted loading", role: "status" }, "Loading")
      : state.phone ? (items.length ? h("div", { class: "group room-group" }, items) : null) : items,
    state.phone && rooms.list?.length === 0 ? h("div", { class: "empty-state muted" }, "No rooms yet") : null);
}

const roomWorking = (room) => Boolean(room?.members?.some((member) => member.state === "working")
  || room?.asks?.some((ask) => ask.state === "open" && ask.asked_card));

/** Stop while an agent of the room works, and Edit, whose sheet also deletes the room. A computer's own room has neither. */
function roomActions(room) {
  if (roomMachine(room)) return null;
  return h("div", { class: "room-actions" },
    roomWorking(room) ? h("button", { class: "btn danger", id: "room-stop", "data-tip": "Stops every turn this room started", onClick: () => stopRoom(room), ...pressedLook(rooms.stopping.has(room.id)) }, "Stop") : null,
    h("button", { class: "btn", id: "room-edit", onClick: () => openRoomSheet(room) }, "Edit"));
}

function roomPane(room) {
  const members = roomMembers(room);
  const shown = [...(room.posts ?? []), ...unsentPosts(room)];
  const posts = h("div", { class: "room-posts", id: "room-posts", onScroll: () => noteRoomScroll(posts) },
    shown.length ? shown.map((post) => postView(room, post)) : h("div", { class: "empty-state muted" }, "No posts yet"));
  // Once laid out, and again once the fonts and the box have their size.
  requestAnimationFrame(() => scrollRoom(room, posts));
  setTimeout(() => scrollRoom(room, posts), 150);
  const title = roomTitle(room);
  return h("section", { class: "room-pane", id: "room", "data-room": title, "data-room-id": room.id },
    state.phone ? h("div", { class: "heading room-title" }, h("h1", {}, title)) : h("div", { class: "room-head" }, h("h1", { class: "truncate" }, title), roomActions(room)),
    h("div", { class: "room-members", id: "room-members", "data-scroll": `room-members:${room.id}`, role: "list" }, members.map((member) => memberView(room, member))),
    roomReach(room),
    rooms.error ? h("div", { class: "notice", role: "alert", id: "room-error" }, rooms.error) : null,
    posts,
    // On a desktop the room's box is in the bar along the foot of the window (paintTalk).
    state.phone && !roomMachine(room) ? roomComposer(room) : null);
}

/** What scrolls the room's posts: the list in a window, the whole page on a phone. */
function roomScroller(posts) {
  return state.phone ? posts.closest(".page") : posts;
}

function noteRoomScroll(posts) {
  const scroller = roomScroller(posts);
  if (!scroller || !posts.isConnected) return;
  rooms.atBottom = scroller.scrollHeight - scroller.scrollTop - scroller.clientHeight < 48;
  rooms.scrollTop = scroller.scrollTop;
}

/** A room opens at its newest post and stays there as posts arrive, unless the user scrolled up to read, whose place is kept. */
function scrollRoom(room, posts) {
  const scroller = roomScroller(posts);
  if (!scroller || !posts.isConnected) return;
  const fresh = rooms.scrolledRoom !== room.id;
  if (fresh) rooms.atBottom = true;
  scroller.scrollTop = rooms.atBottom ? scroller.scrollHeight : rooms.scrollTop ?? scroller.scrollHeight;
  rooms.scrolledRoom = room.id;
  if (state.phone) scroller.addEventListener("scroll", () => noteRoomScroll(posts), { passive: true });
}

/** The asks between agents still open, in every room read, each with its room. */
function openAgentAsks() {
  return Object.values(rooms.details).filter(Boolean)
    .flatMap((room) => (room.asks ?? []).filter((ask) => ask.state === "open" && ask.asker !== USER_KEY && ask.asked !== USER_KEY).map((ask) => ({ ...ask, room })));
}

/** Whom a project's agent (or a specific open agent card) waits on, and who waits on its answer. */
function asksOf(project, card = null, first = true) {
  const key = `${project.machine_id}/${project.id}`;
  const open = openAgentAsks();
  const names = (list) => [...new Set(list)];
  const mineOut = open.filter((ask) => (card ? (ask.asker_card ? ask.asker_card === card.id : first && ask.asker === key) : first && ask.asker === key));
  const mineIn = open.filter((ask) => (card ? (ask.asked_card ? ask.asked_card === card.id : first && ask.asked === key) : first && ask.asked === key));
  return {
    waitingOn: names(mineOut.map((ask) => askCardLabel(ask.room, ask.asked_card, ask.asked))),
    askedBy: names(mineIn.map((ask) => askCardLabel(ask.room, ask.asker_card, ask.asker))),
  };
}

/** What a member is doing, as its own machine says, and whom it waits on. */
function memberState(room, member) {
  if (!machineOnline(member.machine_id, member.project?.online)) return { word: "Offline", dot: "offline", mood: "offline" };
  const said = (room.members ?? []).find((candidate) => candidate.member === member.key);
  if (said?.state === "waiting") return { word: ASKING[said.waiting] ?? "Waiting for you", dot: null, card: said.card_id, mood: "yours" };
  const mine = (room.asks ?? []).filter((ask) => ask.state === "open" && ask.asker === member.key && ask.asked !== USER_KEY);
  const incoming = (room.asks ?? []).filter((ask) => ask.state === "open" && ask.asked === member.key && ask.asked_card);
  const waitingOn = mine.map((ask) => askCardLabel(room, ask.asked_card, ask.asked));
  // An ask made in or routed to an open conversation outside the room opens that conversation.
  const asking = mine.find((ask) => ask.asker_card)?.asker_card ?? null;
  const answering = incoming.find((ask) => ask.asked_card)?.asked_card ?? null;
  const fallbackCard = said?.card_id ?? answering ?? asking;
  if (said?.state === "working") {
    const live = state.activity.find((item) => item.card_id === said.card_id && item.working) ?? null;
    return { word: "Working", dot: "blue pulse", card: said.card_id, mood: moodOf({ working: true, step: stepOf(live) }), live };
  }
  if (answering) {
    const live = state.activity.find((item) => item.card_id === answering && item.working) ?? null;
    const target = state.cards.find((candidate) => candidate.id === answering);
    if (live || (target && IN_MOTION.includes(target.stage))) {
      return { word: "Working", dot: "blue pulse", card: answering, mood: moodOf({ working: true, step: stepOf(live) }), live };
    }
  }
  if (waitingOn.length) return { word: `Waiting on ${joinNames([...new Set(waitingOn)])}`, dot: null, card: fallbackCard, mood: "waiting-on" };
  return { word: "Ready", dot: null, card: fallbackCard, mood: "ready" };
}

function memberView(room, member) {
  const status = memberState(room, member);
  return h("button", {
    class: "room-member", role: "listitem", "data-member": member.key, "data-project": member.seat, "data-director": member.director ? "" : null, "data-state": status.word,
    "data-tip": `${member.project_name} on ${member.machine_name}${status.card ? ". Opens its conversation in this room" : ""}`,
    disabled: !status.card, onClick: () => status.card && openCard(status.card),
  },
    // On a desktop each member's small orb says how it stands; a phone keeps its dot.
    state.phone ? (status.dot ? h("span", { class: `dot ${status.dot}` }) : null)
      : miniOrb(status.mood, { projectId: member.project_id, cardId: status.card, live: status.live }),
    h("span", { class: "member-name truncate" }, member.handle),
    h("span", { class: "member-state truncate" }, status.word));
}

/** Why a machine of the room cannot be reached, as every machine that answered says. */
function roomReach(room) {
  const rows = (room.reach ?? []).map((row) => {
    const names = roomMembers(room).filter((member) => member.machine_id === row.machine_id).map((member) => member.handle);
    return h("div", { class: "notice room-reach", role: "alert", "data-machine": row.machine_id }, `${names.join(", ")}: ${row.problem}`);
  });
  return rows.length ? h("div", { class: "room-reaches" }, rows) : null;
}

const ENDING_WORDS = { failed: "failed", stopped: "stopped", refused: "refused, it would have circled back" };

function postView(room, post) {
  const asks = room.asks ?? [];
  const related = post.kind === "ask"
    ? asks.filter((ask) => ask.post_id === post.id)
    : ["answer", "ended"].includes(post.kind)
      ? asks.filter((ask) => post.answers?.includes(ask.post_id) && ask.asked === post.author)
      : [];
  const authorCard = post.kind === "ask" ? related[0]?.asker_card : related[0]?.asked_card;
  const author = askCardLabel(room, authorCard, post.author);
  const mine = post.author === USER_KEY;
  const toLabel = post.to.length
    ? joinNames(post.to.map((key) => {
        if (key === USER_KEY) return "you";
        const match = post.kind === "ask"
          ? related.find((ask) => ask.asked === key)
          : related.find((ask) => ask.asker === key);
        const cardId = post.kind === "ask" ? match?.asked_card : match?.asker_card;
        return askCardLabel(room, cardId, key);
      }))
    : "";
  const to = toLabel ? h("div", { class: "room-to" }, `To ${toLabel}`) : null;
  let body;
  if (post.kind === "plan") {
    const member = roomMembers(room).find((candidate) => candidate.key === post.author);
    const card = (room.members ?? []).find((candidate) => candidate.member === post.author)?.card_id;
    body = h("div", { class: "room-plan" },
      h("div", { class: "room-plan-head" }, h("span", { class: "pill plan" }, "Plan"),
        card ? h("button", { class: "link-btn", "data-action": "open-plan", "data-project": member?.seat, onClick: () => openCard(card) }, "Open") : null),
      h("div", { class: "body" }, post.text));
  } else if (post.kind === "ended") {
    body = h("div", { class: "body muted" }, `Did not answer ${toLabel || roomNames(room, post.to)}: ${ENDING_WORDS[post.ending] ?? "failed"}. ${post.text}`.trim());
  } else if (post.kind === "stop") {
    body = h("div", { class: "body muted" }, "Stopped the room's work");
  } else {
    body = mine ? h("div", { class: "body" }, post.text) : h("div", { class: "body md" }, markdown(post.text));
  }
  // Wide code and tables scroll sideways by themselves, and stay where they are read when the page is drawn again.
  body.querySelectorAll("pre, .table-wrap").forEach((node, index) => { node.dataset.scroll = `post:${post.id}:${index}`; });
  // Your own post on its way is grey until the room's machines have it.
  const unsent = Boolean(post.sending);
  return h("div", {
    class: `room-post ${post.kind} ${mine ? "mine" : ""} ${unsent ? "sending" : ""}`, "data-post": post.id, "data-kind": post.kind, "data-author": author,
    "data-tip": post.transcribed ? "Transcribed from speech" : null, "aria-busy": unsent ? "true" : null, "data-sending": unsent ? "" : null,
  },
    h("div", { class: "room-author truncate" }, author),
    h("div", { class: "room-body" }, post.kind === "stop" || post.kind === "ended" ? null : to, body, postPictures(room, post)));
}

// ---- talking in a room -----------------------------------------------------------------------

/** The agents a room's posts go to, each a badge before and while the user talks, solid until those words are posted. */
function roomTargets(room) {
  const picks = roomPicks(room.id);
  const members = roomMembers(room);
  const row = h("div", { class: `targets room-targets ${wordsTo()?.room === room.id ? "recording" : ""}`, id: "room-targets", "aria-label": "To" },
    h("span", { class: "to" }, "To"),
    members.map((member) => {
      const picked = picks.includes(member.key);
      const offline = !machineOnline(member.machine_id, member.project?.online);
      return h("button", {
        class: `target ${picked ? "picked" : "unpicked"}`, id: `room-to-${member.project_id}`, "data-member": member.key, "data-project": member.seat,
        "data-director": member.director ? "" : null, "aria-pressed": picked ? "true" : "false", onClick: () => toggleRoomPick(room, member.key),
      }, offline ? h("span", { class: "dot offline" }) : null, member.handle);
    }),
    picks.some((key) => members.some((member) => member.key === key)) ? null : h("span", { class: "to none", id: "room-only-read" }, "Nobody picked: it is only read"));
  return row;
}

function toggleRoomPick(room, key) {
  const picks = roomPicks(room.id);
  setRoomPicks(room.id, picks.includes(key) ? picks.filter((known) => known !== key) : [...picks, key]);
  const targets = document.getElementById("room-targets");
  if (targets) targets.replaceWith(roomTargets(room));
  repaintOrb();
}

function roomComposer(room) {
  const box = roomBox(room);
  // Whether the room's machines take pictures and files is asked at Send, before anything goes.
  const talksTo = () => [];
  const dictated = Boolean(rooms.dictated[room.id]);
  const hearing = dictation.room === room.id;
  const input = h("textarea", {
    id: "room-message", rows: "1", value: rooms.drafts[room.id] ?? "", "data-keep": "room-message", readonly: hearing,
    placeholder: hearing ? "Transcribing" : `Message ${room.name}`, "aria-label": `Message ${room.name}`,
    onKeydown: (event) => {
      if (event.key === "Enter" && !event.shiftKey && !event.isComposing) { event.preventDefault(); sendRoomPost(room); return; }
      // An @ picks an agent, and adds nothing to the text.
      if (event.key === "@") { event.preventDefault(); pickByAt(room, input); }
    },
    onInput: (event) => {
      // A phone's keyboard may not say which key it was, so an @ typed is taken out again, and picks an agent.
      if (event.inputType?.startsWith("insert") && typeof event.data === "string" && event.data.endsWith("@")) {
        const at = input.selectionStart;
        if (input.value[at - 1] === "@") {
          input.value = input.value.slice(0, at - 1) + input.value.slice(at);
          input.setSelectionRange(at - 1, at - 1);
        }
        pickByAt(room, input);
      }
      rooms.drafts[room.id] = input.value;
      fitBox(input);
      bar.classList.toggle("ready", hasToSend(box, input.value));
    },
    onPaste: (event) => pastePictures(event, box, talksTo),
  });
  const bar = takesDrops(h("div", { class: `chatbar ${dictated ? "dictated" : ""} ${hasToSend(box, rooms.drafts[room.id] ?? "") ? "ready" : ""}`, id: "room-bar" }, picturesRow(box), attachButton(box, talksTo, hearing), input, repliesButton(input, "room-replies"),
    dictated ? h("button", { class: "send cancel", id: "room-cancel", "data-tip": "Throws this away", onClick: () => cancelRoomText(room) }, "Cancel") : null,
    h("button", { class: "send", id: "room-send", onClick: () => sendRoomPost(room), ...pressedLook(rooms.sending.has(room.id)) }, "Send")), box, talksTo);
  return h("div", { class: "room-composer", id: "room-composer" }, roomTargets(room), bar);
}

/** The agents to pick with @, as a menu under the box. */
function pickByAt(room, input) {
  const picks = roomPicks(room.id);
  openMenu(input, roomMembers(room).map((member) => ({
    label: member.handle, selected: picks.includes(member.key), attributes: { "data-member": member.key, "data-project": member.seat, "data-director": member.director ? "" : null },
    onSelect: () => { toggleRoomPick(room, member.key); input.focus(); },
  })), { listbox: true, label: "Pick an agent" });
}

function cancelRoomText(room) {
  rooms.drafts[room.id] = "";
  rooms.dictated[room.id] = false;
  paintMain(false);
}

/** Signs what is in the box and posts it to the agents picked, or to nobody, to be read. Its pictures and files go first, to each of the room's machines. */
async function sendRoomPost(room) {
  const typed = (rooms.drafts[room.id] ?? document.getElementById("room-message")?.value ?? "").trim();
  if (!hasToSend(roomBox(room), typed) || rooms.sending.has(room.id)) return;
  const going = takePictures(roomBox(room));
  const pictures = going.filter((one) => !one.name), files = going.filter((one) => one.name);
  const text = typed || pictureWords(going);
  const members = roomMembers(room);
  const to = roomPicks(room.id).filter((key) => members.some((member) => member.key === key));
  const transcribed = Boolean(rooms.dictated[room.id]);
  // The box empties and the post shows at once, grey until the room's machines have it.
  const post = { id: `sending-${++rooms.sent}`, kind: "message", author: USER_KEY, to, text, transcribed, sending: true, going, at: Math.floor(Date.now() / 1000) };
  rooms.outbox[room.id] = [...(rooms.outbox[room.id] ?? []), post];
  rooms.sending.add(room.id);
  rooms.drafts[room.id] = "";
  rooms.dictated[room.id] = false;
  const box = document.getElementById("room-message");
  if (box) box.value = "";
  rooms.atBottom = true;
  if (state.view === "rooms" && !state.openCard) paintRoomsKeepingBox();
  for (const key of to) {
    const member = members.find((candidate) => candidate.key === key);
    if (member) flyPacket(document.getElementById("room-send"), cardElement(member.project_id), "out");
  }
  try {
    // One still being read is waited for, and shows in the post once it is.
    if (going.some((one) => !one.url)) {
      await picturesRead(going);
      if (state.view === "rooms" && !state.openCard) paintRoomsKeepingBox();
    }
    const sent = await invoke("room_post", {
      roomId: room.id, text, to, transcribed, stop: false,
      ...(pictures.length ? { pictures: pictures.map(pictureData) } : {}), ...(files.length ? { files: files.map(fileData) } : {}),
    });
    const ids = sent?.pictures ?? [];
    ids.forEach((id, index) => ownPicture(id, pictures[index]));
    // Shown, no longer grey, until the room's read holds it.
    const kept = new Map((sent?.files ?? []).map((file) => [file.id, file]));
    Object.assign(post, { id: sent?.id ?? post.id, sending: false, pictures: [...new Set(ids)], files: [...kept.values()] });
  } catch (error) {
    // The words go back in the box, unless something new was typed there meanwhile, and the pictures and files in any case.
    rooms.outbox[room.id] = (rooms.outbox[room.id] ?? []).filter((candidate) => candidate !== post);
    if (!(rooms.drafts[room.id] ?? "").trim()) {
      rooms.drafts[room.id] = typed;
      rooms.dictated[room.id] = transcribed;
    }
    putPicturesBack(roomBox(room), going);
    toast(error);
  } finally {
    rooms.sending.delete(room.id);
  }
  paintMain(false);
  loadRooms(true);
}

async function stopRoom(room) {
  if (rooms.stopping.has(room.id)) return;
  rooms.stopping.add(room.id);
  if (state.view === "rooms" && !state.openCard) paintRoomsKeepingBox();
  try {
    // Grey until the read after it says whether the room's agents stopped.
    await roomPress(() => invoke("room_post", { roomId: room.id, text: "", to: [], transcribed: false, stop: true }));
    await rooms.reread;
  } catch (error) {
    toast(error);
  } finally {
    rooms.stopping.delete(room.id);
    if (state.view === "rooms" && !state.openCard && mainSignature() !== shell.mainSignature) paintRoomsKeepingBox();
  }
}

const DELETE_TIP = "Its open asks fail, its agents' conversations in it go to History, and it goes from every machine";

/**
 * Deletes a room, on every machine in it: its record is signed closed, which ends its work and its asks, and every
 * machine then leaves it out. It goes from this page at once.
 */
function confirmDeleteRoom(room) {
  confirmSheet({
    title: `Delete ${room.name}?`, confirm: "Delete room", id: "room-delete-confirm", tip: DELETE_TIP,
    onConfirm: () => roomPress(async () => {
      // Gone from the page at once, and back if it could not be deleted.
      const listed = (rooms.list ?? []).find((candidate) => candidate.id === room.id);
      const detail = rooms.details[room.id];
      const wasOpen = rooms.openId === room.id;
      const members = seatsOf(room);
      rooms.list = (rooms.list ?? []).filter((candidate) => candidate.id !== room.id);
      delete rooms.details[room.id];
      if (wasOpen) {
        rooms.openId = null;
        try { localStorage.removeItem(ROOM_OPEN); } catch {}
      }
      paintMain(false);
      try {
        await invoke("room_save", { roomId: room.id, name: room.name, members, closed: true });
      } catch (error) {
        if (listed && rooms.list && !rooms.list.some((candidate) => candidate.id === room.id)) rooms.list = mergedRooms([...rooms.list, listed]);
        if (detail) rooms.details[room.id] = detail;
        if (wasOpen && !rooms.openId) {
          rooms.openId = room.id;
          try { localStorage.setItem(ROOM_OPEN, room.id); } catch {}
        }
        toast(error);
        paintMain(false);
        return;
      }
      setRoomPicks(room.id, null);
    }),
  });
}

/** A room's members as `room_save` takes them, named as on screen. */
function seatsOf(room) {
  return roomMembers(room).map((member) => ({
    project_id: member.project_id, machine_id: member.machine_id,
    project_name: member.project?.name ?? member.project_name, machine_name: member.project?.machine_name ?? member.machine_name,
  }));
}

/** New room, or a room's name and agents changed. Every project on a paired machine can be in one. */
function openRoomSheet(room = null) {
  const inRoomNow = new Set(roomMembers(room).map((member) => member.project_id));
  const picked = new Set(inRoomNow);
  const name = h("input", { id: "room-name", value: room?.name ?? "", placeholder: "Name", "aria-label": "Name", maxlength: "60" });
  // A project shared with this App stays out of rooms: they are its owner's.
  const groups = machineGroups().map(({ machine, projects }) => ({ machine, projects: projects.filter((project) => ownsProject(project.id)) }))
    .filter((group) => group.projects.length).map(({ machine, projects }) =>
    h("div", { class: "room-pick-group", "data-machine": machine.name },
      h("div", { class: "room-pick-machine" }, machine.name),
      projects.map((project) => {
        const box = h("input", { type: "checkbox", id: `room-pick-${project.id}`, checked: picked.has(project.id), disabled: Boolean(unpaired(project.machine_id)),
          onChange: () => { if (box.checked) picked.add(project.id); else picked.delete(project.id); } });
        return h("label", { class: "room-pick", "data-project": project.name, "data-tip": unpaired(project.machine_id) ? PAIR_TIP : null }, box, h("span", {}, project.name), harnessMark(project.harness, 14));
      })));
  const error = h("div", { class: "notice", role: "alert", id: "room-sheet-error", hidden: true });
  const save = h("button", {
    class: "btn primary", id: "room-save", onClick: async () => {
      const seats = state.projects.filter((project) => picked.has(project.id)).map((project) => ({
        project_id: project.id, machine_id: project.machine_id, project_name: project.name, machine_name: project.machine_name,
      }));
      if (!name.value.trim()) { showNotice(error, "Give the room a name."); return; }
      if (!seats.length) { showNotice(error, "Pick at least one agent."); return; }
      // This sheet is never drawn again, so Save shows the press itself.
      save.disabled = true;
      save.setAttribute("aria-busy", "true");
      try {
        const saved = await roomPress(() => invoke("room_save", { roomId: room?.id ?? null, name: name.value.trim(), members: seats, closed: false }));
        // Shown at once from the record it signed, and filled in by the read that follows.
        const record = saved.room.room;
        const known = rooms.details[record.id];
        const listed = {
          id: record.id, version: record.version, name: record.name, closed: false, record: saved.room,
          last_post_at: (rooms.list ?? []).find((candidate) => candidate.id === record.id)?.last_post_at ?? 0,
        };
        rooms.list = mergedRooms([...(rooms.list ?? []).filter((candidate) => candidate.id !== record.id), listed]);
        rooms.details[record.id] = { posts: [], asks: [], members: [], reach: [], ...known, ...listed };
        closeSheet();
        if (saved.unreached?.length) toast(`Not reached yet: ${saved.unreached.join(", ")}. They hear of it from the others.`);
        openRoomPage(record.id);
      } catch (failure) {
        showNotice(error, failure);
        save.disabled = false;
        save.removeAttribute("aria-busy");
      }
    },
  }, room ? "Save" : "Create");
  const remove = room ? h("button", { class: "btn danger", id: "room-delete", "data-tip": DELETE_TIP, onClick: () => { closeSheet(); confirmDeleteRoom(room); } }, "Delete room") : null;
  openSheet(room ? room.name : "New room", h("div", { class: "room-sheet", id: "room-sheet" }, name, h("div", { class: "room-picks" }, groups), error),
    h("div", { class: "sheet-actions" }, remove, remove ? h("span", { class: "grow" }) : null, h("button", { class: "btn", id: "room-sheet-cancel", onClick: closeSheet }, "Cancel"), save));
  if (!state.phone) setTimeout(() => name.focus(), 50);
}

// ---- the orb, in a room ---------------------------------------------------------------------

/** Starts a recording for the open room. Its agents are picked before or while it runs. */
function recordInRoom() {
  const room = openRoom();
  if (!room) return;
  const member = roomTranscriber(room);
  if (!member) { showError("Switch on Voice messages in the Bridge Service of one of this room's machines to talk here."); return; }
  startRecording(null, [], room.name, null, room.id);
  if (speaking()) skipLine();
}

/** The member whose machine turns a recording for the room into text, from its start on: one picked first, else any that answers. */
function roomTranscriber(room) {
  const members = roomMembers(room).filter((member) => member.project && machineOnline(member.machine_id, member.project.online) && voiceOn[member.machine_id] !== false);
  const picks = roomPicks(room.id);
  return members.find((member) => picks.includes(member.key)) ?? members[0] ?? null;
}

/** A recording for a room, once its text `spoken` is there: posted at once to the agents picked, else left in the box with Send and Cancel. */
async function finishRoomRecording(roomId, spoken) {
  const room = rooms.details[roomId];
  if (!room) { showError("That room is no longer here."); return; }
  dictation.room = roomId;
  repaintOrb();
  if (state.view === "rooms") paintRoomsKeepingBox();
  try {
    const text = await spoken;
    dictation.room = null;
    repaintOrb();
    const picks = roomPicks(roomId).filter((key) => roomMembers(room).some((candidate) => candidate.key === key));
    const typed = (rooms.drafts[roomId] ?? "").trim();
    rooms.drafts[roomId] = typed ? `${typed} ${text}` : text;
    rooms.dictated[roomId] = true;
    if (picks.length) await sendRoomPost(room);
    else if (state.view === "rooms") paintRoomsKeepingBox();
  } catch (error) {
    dictation.room = null;
    showError(error);
    if (state.view === "rooms") paintRoomsKeepingBox();
  }
  repaintOrb();
}

/** The names of the agents picked in a room, or "" with nobody picked. */
function roomPickNames(room) {
  const picks = roomPicks(room.id).filter((key) => roomMembers(room).some((member) => member.key === key));
  return picks.length ? roomNames(room, picks) : "";
}

/** The orb in a room: speaking only for an agent picked there. Whom it talks to, the room's own badges say, or on a phone its chip. */
function paintRoomOrb(ui) {
  const room = openRoom();
  const phase = recording.active ? "listening" : dictation.room ? "sending" : targetSpeaks() ? "speaking" : "ready";
  ui.orb.set(phase);
  ui.button.dataset.state = phase;
  const to = roomPickNames(room);
  ui.button.setAttribute("aria-label", phase === "listening" ? (to ? `Send to ${to}` : "Stop recording") : phase === "speaking" ? "Stop and talk" : `Talk in ${room.name}`);
  paintOrbButtons(ui);
  if (phase !== "listening") {
    const word = phase === "sending" ? "Transcribing" : ORB_WORDS[phase];
    if (ui.label.textContent !== word) ui.label.textContent = word;
  }
  const targets = document.getElementById("room-targets");
  if (targets) targets.classList.toggle("recording", Boolean(wordsTo()));
}
