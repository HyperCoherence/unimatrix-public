// Drives the App's page on its demo in a hidden, muted Chrome and checks how it behaves.
// The Bridge checks use an in-memory stand-in. No check touches a running App, Bridge Service or Task Hub.
//
//   node app/tests/ui-check.mjs [check ...]     checks: pairing, drafts, replies, endings, waiting, helpers, pushed, asks, proceeded, awake, recording, desktop, rooms, board, scheduled, sidebar, menu_work, clean, head, sessions, spoken, names, files, machines, many, narration, mute, agents, nesting, board_card, overlaps, widths, resize, switching, lock, phone, narrow, motion, busy, long, slow, kept, people, bridge, updates, models, whiteboard, whiteboard_pages, whiteboard_moving, pictures, viewer, viewer_whole_screen, viewer_drawing, attached, history_timeline, card_history, usage, director, decisions, appearance (all when none are named)
//
// With UI_CHECK_SHOTS set to a folder, the checks that change how something looks save screenshots there.
//
// It copies shared-ui's files into both programs first, as the build does. Chrome is muted, so nothing is
// heard through the speakers, and no autoplay flag is set. It draws without the GPU, which stays free.
import { spawn } from "node:child_process";
import { copyFileSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { dirname, extname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const repo = resolve(dirname(fileURLToPath(import.meta.url)), "../..");
const ui = join(repo, "app/ui");
for (const name of readdirSync(join(repo, "shared-ui")).filter((name) => /\.(js|css|woff2)$/.test(name))) {
  for (const folder of [ui, join(repo, "bridge/desktop/ui")]) copyFileSync(join(repo, "shared-ui", name), join(folder, name));
}

const CHROME = process.env.CHROME ?? "C:/Program Files/Google/Chrome/Application/chrome.exe";
const TYPES = { ".html": "text/html", ".js": "text/javascript", ".css": "text/css", ".woff2": "font/woff2", ".png": "image/png", ".svg": "image/svg+xml" };
const server = createServer((request, response) => {
  const name = decodeURIComponent(new URL(request.url, "http://x").pathname).replace(/^\/+/, "") || "index.html";
  const base = name.startsWith("bridge/") ? join(repo, "bridge/desktop/ui") : ui;
  const path = join(base, name.replace(/^bridge\//, ""));
  if (!path.startsWith(base)) { response.writeHead(403).end(); return; }
  let body;
  try { body = readFileSync(path); } catch { response.writeHead(404).end(); return; }
  response.writeHead(200, { "content-type": TYPES[extname(path)] ?? "application/octet-stream" }).end(body);
});
await new Promise((done) => server.listen(0, "127.0.0.1", done));
const page = `http://127.0.0.1:${server.address().port}/index.html`;

const profile = mkdtempSync(join(tmpdir(), "unimatrix-ui-check-"));
const chrome = spawn(CHROME, [
  "--headless=new", "--mute-audio", "--disable-gpu", "--remote-debugging-port=0", `--user-data-dir=${profile}`,
  "--window-size=1400,820", "--no-first-run", "--no-default-browser-check",
  // A mouse, also on a computer with none connected: the page's hover rules ask for one, and headless Chrome takes that
  // from Windows. Where a check switches touch on, the page still gets a finger and no hover, as on a phone.
  "--blink-settings=primaryHoverType=2,availableHoverTypes=2,primaryPointerType=4,availablePointerTypes=4",
  // A microphone that is no real one, allowed without asking.
  "--use-fake-ui-for-media-stream", "--use-fake-device-for-media-stream", "about:blank",
], { stdio: ["ignore", "ignore", "pipe"] });
const debuggerUrl = await new Promise((done, fail) => {
  let said = "";
  chrome.stderr.on("data", (chunk) => {
    said += chunk;
    const found = said.match(/DevTools listening on (ws:\/\/\S+)/);
    if (found) done(found[1]);
  });
  chrome.on("exit", () => fail(new Error(`Chrome ended before it listened: ${said}`)));
});
// However the check ends, its Chrome goes with it.
process.on("exit", () => chrome.kill());
const finish = (code) => {
  chrome.kill();
  server.close();
  setTimeout(() => { try { rmSync(profile, { recursive: true, force: true }); } catch {} process.exit(code); }, 500);
};

const sleep = (ms) => new Promise((done) => setTimeout(done, ms));
const browser = new WebSocket(debuggerUrl);
await new Promise((done) => browser.addEventListener("open", done));
let nextId = 0;
const pending = new Map();
const problems = [];
browser.addEventListener("message", (event) => {
  const message = JSON.parse(event.data);
  if (pending.has(message.id)) { pending.get(message.id)(message); pending.delete(message.id); }
  if (message.method === "Runtime.exceptionThrown") problems.push(message.params.exceptionDetails.exception?.description ?? message.params.exceptionDetails.text);
});
const send = (method, params = {}, sessionId) => new Promise((done) => {
  const id = ++nextId;
  pending.set(id, done);
  browser.send(JSON.stringify({ id, method, params, ...(sessionId ? { sessionId } : {}) }));
});
const { result: { targetId } } = await send("Target.createTarget", { url: "about:blank" });
const { result: { sessionId } } = await send("Target.attachToTarget", { targetId, flatten: true });
const cdp = (method, params) => send(method, params, sessionId);
const run = async (expression) => {
  const answer = await cdp("Runtime.evaluate", { expression, awaitPromise: true, returnByValue: true });
  const thrown = answer.result?.exceptionDetails;
  if (thrown) throw new Error(`${expression.slice(0, 100)}: ${thrown.exception?.description ?? thrown.text}`);
  return answer.result?.result?.value;
};
const until = async (expression, what, ms = 8000) => {
  for (const started = Date.now(); Date.now() - started < ms; await sleep(100)) if (await run(expression)) return;
  throw new Error(`timed out waiting for ${what}`);
};
await cdp("Runtime.enable");
await cdp("Page.enable");

/**
 * Settles what the demo's Director leaves to the user, each with its first option, as a press on Decisions does. So every
 * check but those of decisions themselves starts with a Director that waits for nothing.
 */
const settleDecisions = () => run(`(async () => {
  const open = state.cards.flatMap((card) => (card.decisions ?? []).map((one) => ({ cardId: card.id, action: "answer", text: JSON.stringify({ ask: one.id, answers: [{ question: "0", answer: one.options[0].label }] }) })));
  await Promise.all(open.map((answer) => invoke("send_instruction", answer)));
  for (let read = 0; read < 20 && state.cards.some((card) => card.decisions?.length); read++) await loadAll();
  return true;
})()`);

/** Opens the page on the demo, at its start. With `decisions`, its Director's open ones are there. */
async function openDemo({ decisions = false } = {}) {
  await cdp("Page.navigate", { url: page });
  await until("document.readyState === 'complete'", "the page");
  await run("localStorage.clear(); localStorage.setItem('unimatrix-demo', '1'); true");
  await cdp("Page.reload", {});
  await until("document.readyState === 'complete' && typeof state !== 'undefined' && state.loaded && state.cards.length > 0", "the demo's conversations");
  if (!decisions) await settleDecisions();
}

/** Loads the page again, keeping what this device has kept. The demo starts afresh. */
async function reloadDemo({ decisions = false } = {}) {
  await cdp("Page.reload", {});
  await until("document.readyState === 'complete' && typeof state !== 'undefined' && state.loaded && state.cards.length > 0", "the demo after a reload");
  if (!decisions) await settleDecisions();
  await sleep(200);
}

/** Types into the box with the id, as keys do. */
async function typeInto(id, text) {
  await run(`document.getElementById(${JSON.stringify(id)}).focus(); true`);
  await cdp("Input.insertText", { text });
}

/** Saves what is on screen as `name`.png, when UI_CHECK_SHOTS names a folder. */
async function shot(name) {
  const folder = process.env.UI_CHECK_SHOTS;
  if (!folder) return;
  mkdirSync(folder, { recursive: true });
  const { result } = await cdp("Page.captureScreenshot", { format: "png" });
  writeFileSync(join(folder, `${name}.png`), Buffer.from(result.data, "base64"));
}

/** Pauses the small orbs' motion at its start, so a ring or a glow that comes and goes is read and shown at rest. */
const PAUSE_MOODS = "for (const turn of document.getAnimations().filter((animation) => /mood/.test(animation.animationName))) { turn.pause(); turn.currentTime = 0; } true";

/**
 * Saves the element `selector` finds, close up, as `name`.png, when UI_CHECK_SHOTS names a folder: `pad` CSS pixels
 * around it, at `scale` times its size, with the small orbs at rest.
 */
async function shotOf(name, selector, { pad = 12, scale = 10 } = {}) {
  const folder = process.env.UI_CHECK_SHOTS;
  if (!folder) return;
  const box = await run(`(() => {
    const node = document.querySelector(${JSON.stringify(selector)});
    if (!node) return null;
    node.scrollIntoView({ block: "nearest" });
    const box = node.getBoundingClientRect();
    const [x, y] = [Math.max(0, box.left - ${pad}), Math.max(0, box.top - ${pad})];
    return { x, y, width: box.right + ${pad} - x, height: box.bottom + ${pad} - y };
  })()`);
  if (!box) { check(`the close-up ${name} finds ${selector}`, false); return; }
  await run(PAUSE_MOODS);
  await sleep(100);
  mkdirSync(folder, { recursive: true });
  const { result } = await cdp("Page.captureScreenshot", { format: "png", clip: { ...box, scale } });
  writeFileSync(join(folder, `${name}.png`), Buffer.from(result.data, "base64"));
}

/** Presses one key, as the keyboard does. */
async function press(key) {
  const code = /^\d$/.test(key) ? `Digit${key}` : key === " " ? "Space" : key;
  const keyCode = /^\d$/.test(key) ? 48 + Number(key) : { Backspace: 8, Enter: 13, Escape: 27, " ": 32, Home: 36, ArrowLeft: 37, ArrowRight: 39 }[key];
  const text = /^\d$/.test(key) || key === " " ? key : key === "Enter" ? "\r" : undefined;
  await cdp("Input.dispatchKeyEvent", { type: "keyDown", key, code, windowsVirtualKeyCode: keyCode, text });
  await cdp("Input.dispatchKeyEvent", { type: "keyUp", key, code, windowsVirtualKeyCode: keyCode });
}

/** Drags with the mouse from one point to another, in steps, as a hand does. */
async function dragFrom([x, y], [toX, toY]) {
  await cdp("Input.dispatchMouseEvent", { type: "mouseMoved", x, y });
  await cdp("Input.dispatchMouseEvent", { type: "mousePressed", x, y, button: "left", buttons: 1, clickCount: 1 });
  for (let step = 1; step <= 12; step++) {
    await cdp("Input.dispatchMouseEvent", { type: "mouseMoved", x: x + ((toX - x) * step) / 12, y: y + ((toY - y) * step) / 12, button: "left", buttons: 1 });
    await sleep(16);
  }
  await cdp("Input.dispatchMouseEvent", { type: "mouseReleased", x: toX, y: toY, button: "left", buttons: 0, clickCount: 1 });
}

/** Clicks at a point as the mouse does, `times` in a row: two are a double-click. */
async function clickAt([x, y], times = 1) {
  await cdp("Input.dispatchMouseEvent", { type: "mouseMoved", x, y });
  for (let clickCount = 1; clickCount <= times; clickCount++) {
    await cdp("Input.dispatchMouseEvent", { type: "mousePressed", x, y, button: "left", buttons: 1, clickCount });
    await cdp("Input.dispatchMouseEvent", { type: "mouseReleased", x, y, button: "left", buttons: 0, clickCount });
  }
}

/** Whether a picture is open and there to be looked at: a copy other than its thumbnail. */
const VIEWED = "Boolean(document.querySelector('#image-view img:not([data-copy=\"thumb\"])'))";

/** The middle of the element `selector` finds, on screen. */
const middleOf = (selector) => run(`(() => { const box = document.querySelector(${JSON.stringify(selector)}).getBoundingClientRect(); return [box.left + box.width / 2, box.top + box.height / 2]; })()`);

// The widths of the phones the App is looked at on, the narrowest first, each with its height.
const PHONES = [[360, 780], [390, 844], [411, 923]];
const sizePhone = (width, height) => cdp("Emulation.setDeviceMetricsOverride", { width, height, deviceScaleFactor: 2, mobile: true });

/**
 * What doesn't fit of the buttons, chips and pills in the element `selector` finds: those whose words are cut (`cut`),
 * those past its inner edge or the screen's, on either side (`past`), and the pairs that lie over one another (`over`).
 * Text meant to end in an ellipsis isn't looked at.
 */
const misfits = (selector) => run(`(() => {
  const holder = document.querySelector(${JSON.stringify(selector)});
  if (!holder) return { missing: ${JSON.stringify(selector)} };
  const edges = holder.getBoundingClientRect(), style = getComputedStyle(holder);
  const left = Math.max(0, edges.left + parseFloat(style.paddingLeft)), right = Math.min(innerWidth, edges.right - parseFloat(style.paddingRight));
  const shown = [...holder.querySelectorAll("button, .waits-for, .pill")].filter((node) => node.getClientRects().length > 0)
    .map((node) => ({ node, box: node.getBoundingClientRect(), name: node.id || node.dataset.action || node.textContent.trim().slice(0, 24) }));
  const over = [];
  shown.forEach((one, index) => {
    for (const other of shown.slice(index + 1)) {
      if (one.node.contains(other.node) || other.node.contains(one.node)) continue;
      const wide = Math.min(one.box.right, other.box.right) - Math.max(one.box.left, other.box.left);
      const tall = Math.min(one.box.bottom, other.box.bottom) - Math.max(one.box.top, other.box.top);
      if (wide > 1 && tall > 1) over.push(one.name + " and " + other.name);
    }
  });
  return {
    cut: shown.filter(({ node }) => node.scrollWidth > node.clientWidth + 1).map(({ name }) => name),
    past: shown.filter(({ box }) => box.left < left - 1 || box.right > right + 1).map(({ name }) => name), over,
  };
})()`);
/** Whether `misfits` found nothing. */
const allFit = (found) => !found.missing && !found.cut.length && !found.past.length && !found.over.length;

// Three machines the demo does not have, each shown on Home as a tile: one off, one with no projects yet, and
// one this App is not paired with. They are added to what the demo answers, on every load, and
// `window.extraProject`, when set, is a project on the first of them.
const EXTRA_MACHINES = `(() => {
  const at = Math.floor(Date.now() / 1000);
  const extra = [
    { id: "machine-nas", name: "NAS", online: false, last_seen: at - 9000, os: "linux", paired: true },
    { id: "machine-build", name: "BUILD-BOX", online: true, last_seen: at, os: "windows", paired: true },
    { id: "machine-guest", name: "GUEST-PC", online: true, last_seen: at, os: "macos", paired: false },
  ];
  let real = null;
  let app = null;
  const wrapped = async (command, args) => {
    const answer = await real(command, args);
    if (command === "session_info" && answer?.demo) {
      app = answer.app_id;
      return { ...answer, paired: [...answer.paired, ...extra.filter((machine) => machine.paired).map((machine) => machine.id)] };
    }
    if (command === "api" && args?.method === "GET" && args.path === "/v1/machines") {
      return [...answer, ...extra.map(({ paired, ...machine }) => ({ ...machine, linked_apps: paired ? [app] : [], version: "demo" }))];
    }
    if (command === "api" && args?.method === "GET" && args.path === "/v1/projects" && window.extraProject) return [...answer, window.extraProject];
    return answer;
  };
  Object.defineProperty(window, "invokeStandIn", { configurable: true, get: () => (real ? wrapped : undefined), set: (value) => { real = value; } });
})();`;

/** Makes the page believe it was minimised or sent to the background. */
const hidePage = `(() => {
  Object.defineProperty(document, "visibilityState", { value: "hidden", configurable: true });
  document.dispatchEvent(new Event("visibilitychange"));
  delete document.visibilityState;
  return true;
})()`;

let failures = 0;
const check = (name, ok, detail = "") => {
  if (!ok) failures++;
  console.log(`${ok ? "PASS" : "FAIL"} ${name}${ok || !detail ? "" : `: ${detail}`}`);
};

const checks = {
  /**
   * With no machine paired, Home shows the code to type into a machine and Try the demo, and nothing
   * that explains them. The demo opens from there, and Leave, in Settings, comes back to the code.
   */
  async pairing() {
    await cdp("Page.navigate", { url: page });
    await until("document.readyState === 'complete'", "the page");
    await run("localStorage.clear(); true");
    await cdp("Page.reload", {});
    await until("document.readyState === 'complete' && typeof state !== 'undefined' && state.loaded", "the first start");
    await until("document.getElementById('pair-code')?.textContent.length === 9", "the code");
    const first = await run(`(() => {
      const place = document.getElementById('first-pairing');
      return {
        code: document.getElementById('pair-code').textContent, label: document.getElementById('pair-code').getAttribute('aria-label'),
        demo: document.getElementById('try-demo')?.textContent, rest: place.textContent.replace(document.getElementById('pair-code').textContent, '').replace('Try the demo', '').trim(),
        signIn: Boolean(document.querySelector('#email, #password, .signin')),
      };
    })()`);
    check("Home shows a code of two groups of four", /^[0-9A-Z]{4}-[0-9A-Z]{4}$/.test(first.code) && first.label === "Pairing code", JSON.stringify(first));
    check("and Try the demo, with no other words and no sign-in", first.demo === "Try the demo" && first.rest === "" && !first.signIn, JSON.stringify(first));
    await shot("pairing-first-start");
    await run("showSettings(); true");
    await until("Boolean(document.getElementById('settings-tabs'))", "Settings with no machine paired");
    check("with no machine paired, Settings opens on Machines, where the code is", (await run("document.getElementById('settings').dataset.tab === 'machines' && Boolean(document.querySelector('#machine-settings #pair-code'))")) === true);
    await run("state.settingsTab = null; navigate('home'); true");
    await until("Boolean(document.getElementById('try-demo'))", "Home again");

    await run("document.getElementById('try-demo').click(); true");
    await until("state.session?.demo && state.loaded && state.cards.length > 0", "the demo");
    check("Try the demo opens the demo's machines", (await run("state.machines.length")) === 2);
    await run("showSettings('machines'); true");
    await until("Boolean(document.getElementById('machine-settings'))", "Machines in Settings");
    check("Settings shows the demo's code to look at, and no account", (await run("document.getElementById('pair-code')?.textContent === 'D3M0-C0DE' && !document.querySelector('#account-settings, #settings-sign-out, #settings-delete-account')")) === true);
    await shot("pairing-settings-demo");
    await run("showSettings('general'); true");
    await until("Boolean(document.getElementById('leave-demo'))", "Leave in Settings");
    await run("document.getElementById('leave-demo').click(); true");
    await until("!state.session?.demo && state.loaded && Boolean(document.getElementById('try-demo'))", "the code again");
    check("Leave comes back to the code", (await run("localStorage.getItem('unimatrix-demo')")) === null);
  },

  /** Words typed to a conversation stay with it while the user goes elsewhere, and go when sent. */
  async drafts() {
    await openDemo();
    const [a, b] = await run("state.cards.filter((card) => card.stage !== 'history' && !card.terminal && !card.room_id).slice(0, 2).map((card) => card.id)");
    const open = async (id) => {
      await run(`openCard(${JSON.stringify(id)})`);
      await until(`state.openCard === ${JSON.stringify(id)} && state.detail?.card.id === ${JSON.stringify(id)} && !state.detail.shown && Boolean(document.getElementById('message'))`, "the conversation's box");
      await sleep(150);
    };
    const box = () => run("document.getElementById('message')?.value ?? null");
    await open(a);
    await typeInto("message", "Half a thought for A");
    await run("navigate('home'); true");
    await open(b);
    await typeInto("message", "Something else for B");
    await run("navigate('board'); true");
    await sleep(300);
    await open(a);
    check("A's words are back after Home, B and the board", (await box()) === "Half a thought for A", await box());
    await open(b);
    check("B's words are back", (await box()) === "Something else for B", await box());
    // A phone-sized window builds the conversation again from scratch.
    await run("shell.main = null; render(); true");
    await until("Boolean(document.getElementById('message'))", "the box made again");
    check("B's words survive the page being made again", (await box()) === "Something else for B", await box());
    await open(a);
    await run("document.getElementById('send').click(); true");
    await until(`state.detail.messages.some((message) => message.role === 'reply' && message.text.startsWith('Half a thought for A'))`, "A's message in its conversation");
    await run("navigate('home'); true");
    await open(a);
    check("A's box is empty once its words were sent", (await box()) === "", await box());
    await open(b);
    check("B keeps its words when A sends", (await box()) === "Something else for B", await box());
  },
};

/** Saved replies: Replies beside Send in each box puts one in it, and Settings keeps them on this device. */
checks.replies = async () => {
  const GO_DEEPER = "I want a deeper version of this task, not a bigger one. Before rewriting it: (1) say what a top professional in this field would do here that I’m not asking for; (2) name the rawest material they would start from instead of what has already been digested for me; (3) name the specific methods and tools they would use; (4) say what, other than you or me, would show the result is right. Then rewrite my prompt to ask for exactly that.";
  const menu = () => run("[...document.querySelectorAll('.menu .menu-item')].map((item) => item.textContent)");
  const pick = async (button, reply) => {
    await run(`document.getElementById(${JSON.stringify(button)}).click(); true`);
    await until(`Boolean(document.getElementById(${JSON.stringify(`reply-${reply}`)}))`, `the reply ${reply} in the menu`);
    await run(`document.getElementById(${JSON.stringify(`reply-${reply}`)}).click(); true`);
  };
  const openConversation = async (id) => {
    await run(`openCard(${JSON.stringify(id)})`);
    await until(`state.openCard === ${JSON.stringify(id)} && Boolean(document.getElementById('message'))`, "the conversation's box");
    await sleep(150);
  };
  const settingsRows = async () => {
    await run("showSettings('general'); true");
    await until("Boolean(document.getElementById('reply-settings'))", "the replies in Settings");
    return run("[...document.querySelectorAll('#reply-settings .setting-row.named')].map((row) => row.querySelector('.setting-label').textContent)");
  };
  const removeReply = async (id) => {
    await run(`document.querySelector('#reply-settings [data-reply=${JSON.stringify(id)}] [data-action=remove]').click(); true`);
    await until("Boolean(document.getElementById('remove-reply'))", "Remove's question");
    await run("document.getElementById('remove-reply').click(); true");
    await until(`!document.querySelector('#reply-settings [data-reply=${JSON.stringify(id)}]')`, "the reply gone from Settings");
  };

  await openDemo();
  await until("Boolean(document.getElementById('replies'))", "Replies on Home");
  await run("document.getElementById('replies').click(); true");
  const homeMenu = await menu();
  check("Home's box has Replies, its menu starts with Go deeper and ends with Edit replies", homeMenu[0] === "Go deeper" && homeMenu.at(-1) === "Edit replies", JSON.stringify(homeMenu));
  await shot("replies-home-menu");
  await run("document.getElementById('reply-go-deeper').click(); true");
  const home = await run("({ value: document.getElementById('message').value, ready: document.getElementById('message-bar').classList.contains('ready'), menu: Boolean(document.querySelector('.menu')), focused: document.activeElement?.id })");
  check("picking it puts the reply, word for word, in Home's empty box, ready to send and focused", home.value === GO_DEEPER && home.ready && !home.menu && home.focused === "message", JSON.stringify({ ...home, value: home.value.slice(0, 60) }));

  const id = await run("state.cards.find((card) => card.stage !== 'history' && !card.terminal && !card.room_id).id");
  await openConversation(id);
  await typeInto("message", "Look at the checkout page.");
  await run("document.getElementById('replies').click(); true");
  await shot("replies-conversation-menu");
  await run("document.getElementById('reply-go-deeper').click(); true");
  const typed = `Look at the checkout page.\n\n${GO_DEEPER}`;
  check("in a conversation's box with words, it comes after them", (await run("document.getElementById('message').value")) === typed);
  check("and Send is ready", await run("document.getElementById('message-bar').classList.contains('ready')"));
  await run("navigate('home'); true");
  await openConversation(id);
  check("the draft keeps it after going Home and back", (await run("document.getElementById('message').value")) === typed);
  await shot("replies-conversation-picked");

  await run("navigate('rooms'); loadRooms(true).then(() => openRoomPage(rooms.list[0].id)); true");
  await until("Boolean(document.getElementById('room-replies'))", "Replies in a room");
  await run("const box = document.getElementById('room-message'); box.value = ''; box.dispatchEvent(new Event('input')); true");
  await pick("room-replies", "go-deeper");
  const room = await run("({ value: document.getElementById('room-message').value, draft: rooms.drafts[rooms.openId], ready: document.getElementById('room-bar').classList.contains('ready') })");
  check("a room's box takes it too, and keeps it as its draft", room.value === GO_DEEPER && room.draft === GO_DEEPER && room.ready, JSON.stringify({ ...room, value: room.value.slice(0, 60), draft: room.draft?.slice(0, 60) }));

  check("Settings lists Go deeper", JSON.stringify(await settingsRows()) === JSON.stringify(["Go deeper"]));
  await run("document.getElementById('add-reply').click(); true");
  await until("Boolean(document.getElementById('reply-title'))", "the new reply's sheet");
  check("Save waits for a title and words", await run("document.getElementById('save-reply').disabled"));
  await typeInto("reply-title", "Check it");
  await typeInto("reply-text", "Run the tests and show me what they print.");
  await shot("replies-new");
  await run("document.getElementById('save-reply').click(); true");
  await until("!document.querySelector('.scrim') && document.querySelectorAll('#reply-settings .setting-row.named').length === 2", "the new reply in Settings");
  await run("document.getElementById('reply-settings').scrollIntoView({ block: 'center' }); true");
  await shot("replies-settings");
  await run(`document.querySelector('#reply-settings .setting-row.named:not([data-reply="go-deeper"]) [data-action=edit]').click(); true`);
  await until("document.getElementById('reply-title')?.value === 'Check it'", "the reply's sheet");
  await run("const title = document.getElementById('reply-title'); title.value = ''; title.dispatchEvent(new Event('input')); true");
  await typeInto("reply-title", "Prove it");
  await run("document.getElementById('save-reply').click(); true");
  await until("!document.querySelector('.scrim')", "the sheet put away");
  await removeReply("go-deeper");
  await reloadDemo();
  check("after a reload, the new reply is under its new title and Go deeper stays removed", JSON.stringify(await settingsRows()) === JSON.stringify(["Prove it"]));
  await run("navigate('home'); true");
  await until("Boolean(document.getElementById('replies'))", "Replies on Home");
  await run("document.getElementById('replies').click(); true");
  check("Home's menu shows what Settings kept", JSON.stringify(await menu()) === JSON.stringify(["Prove it", "Edit replies"]), JSON.stringify(await menu()));
  await run("document.getElementById('edit-replies').click(); true");
  await until("state.view === 'settings' && Boolean(document.getElementById('reply-settings'))", "Settings from Edit replies");
  check("Edit replies opens Settings", true);
  await removeReply((await run("document.querySelector('#reply-settings .setting-row.named').dataset.reply")));
  await reloadDemo();
  check("with every reply removed, a reload brings none back", (await settingsRows()).length === 0);

  // On a phone: Replies sits in the bar whether it is empty or not, and a pick leaves the keyboard down.
  await cdp("Emulation.setDeviceMetricsOverride", { width: 390, height: 844, deviceScaleFactor: 2, mobile: true });
  await cdp("Emulation.setTouchEmulationEnabled", { enabled: true, maxTouchPoints: 5 });
  try {
    await openDemo();
    await until("state.phone === true", "a phone");
    await openConversation(await run("state.cards.find((card) => card.stage !== 'history' && !card.terminal && !card.room_id).id"));
    const visible = (selector) => `(() => { const node = document.querySelector(${JSON.stringify(selector)}); return Boolean(node) && getComputedStyle(node).display !== 'none' && node.getBoundingClientRect().width > 0; })()`;
    check("an empty phone bar shows Replies and not Send", (await run(visible("#replies"))) && !(await run(visible("#send"))));
    await shot("replies-phone-empty");
    await run("document.activeElement?.blur(); true");
    await pick("replies", "go-deeper");
    const phone = await run("({ value: document.getElementById('message').value, focused: document.activeElement?.id ?? null, field: Math.round(document.getElementById('message').getBoundingClientRect().width) })");
    check("a pick on a phone fills the box without raising the keyboard", phone.value === GO_DEEPER && phone.focused !== "message", JSON.stringify({ ...phone, value: phone.value.slice(0, 60) }));
    check("then Replies and Send both show, and the field keeps room to read", (await run(visible("#replies"))) && (await run(visible("#send"))) && phone.field >= 140, JSON.stringify(phone));
    await shot("replies-phone-picked");
  } finally {
    await cdp("Emulation.setTouchEmulationEnabled", { enabled: false });
    await cdp("Emulation.clearDeviceMetricsOverride", {});
  }
};

// Runs synchronously in the demo page so background reads cannot interleave with the snapshots.
function endingSnapshots() {
  const saved = { now: Date.now, playDone, playNotice, notifyAway, flyPacket, lightsFrame, nextLine,
    voice: state.voice, activity: state.activity, queue: speech.queue, muted: speech.mutedProjects, ...arrivals };
  const at = Math.ceil(openedAt) + 200;
  const card = (id, how = "done", time = at) => ({
    id: "snapshot-" + id, project_id: "snapshot-project", machine_id: "snapshot-machine", name: "Robin",
    stage: "your_turn", task_end: { at: time, how, title: "Review", problem: "Missing input." },
  });
  const results = [];
  let packets = 0, done = 0, notices = 0, alerts = 0;
  const expect = (what, counts, lines = []) => {
    const seen = [packets, done, notices, alerts, speech.queue.map(line => line.cardId.slice(9) + ":" + line.text)];
    results.push({ what, seen, ok: JSON.stringify(seen) === JSON.stringify([...counts, lines]) });
    packets = done = notices = alerts = speech.queue.length = 0;
  };
  const churn = () => {
    for (let i = 0; i <= ARRIVALS_KEPT; i++) arrive("noise-" + i, null, true);
  };
  try {
    Date.now = () => (at + 2) * 1000;
    arrivals.keys = new Set();
    arrivals.seeded = false;
    speech.queue = [];
    speech.mutedProjects = new Set();
    state.voice = { ready: true };
    lightsFrame = () => true;
    flyPacket = () => packets++;
    playDone = () => done++;
    playNotice = () => notices++;
    notifyAway = () => alerts++;
    nextLine = () => {};

    // A conversation read before the first lists are back.
    noteSaid({ card: { ...card("asked"), task_end: null, ask: { id: "snapshot-ask", kind: "plan", plan: "# Tidy the menu" } } });
    expect("what waited since before the App opened stays quiet when its conversation is read before the lists", [0, 0, 0, 0]);
    noteCards([card("seed")]);
    arrivals.seeded = false;
    noteCards([]);
    noteCards([card("late", "done", at - 91), { ...card("past"), stage: "history" }]);
    for (const time of [NaN, Infinity, String(at), at + 0.5]) noteTaskEnd(card("invalid", "done", time));
    churn();
    // A corrected device clock must not bring a consumed stale snapshot back to life.
    Date.now = () => (at - 85) * 1000;
    noteCards([card("late", "done", at - 91)]);
    Date.now = () => (at + 2) * 1000;
    noteCards([card("seed"), card("past")]);
    expect("seed, delayed first data, History and invalid times stay quiet", [0, 0, 0, 0]);

    const first = card("one"), second = card("two", "unfinished");
    noteCards([first]);
    noteSaid({ card: second, shown: true });
    expect("only the list plays before live detail", [1, 1, 0, 1], ["one:Robin finished its task."]);
    noteSaid({ card: second });
    noteCards([second, first]);
    expect("live detail plays once in order", [1, 0, 1, 1], ["two:Robin couldn't finish its task.", "two:Missing input."]);

    noteCards([]);
    noteCards([{ ...first, task_end: null }]);
    state.activity = [first, second].map(item => ({ source: "run", working: true, card_id: item.id, started_at: at }));
    noteActivity(true);
    state.activity = [];
    churn();
    // A reconnect returns the full list and then details, sometimes from an older read.
    noteCards([first, second]);
    noteSaid({ card: first });
    noteSaid({ card: second });
    noteSaid({ card: card("two", "done", at - 1) });
    expect("reconnect and activity handoff after eviction replay nothing", [0, 0, 0, 0]);

    noteCards([card("one", "open"), first, card("one", "done", at + 1), card("three", "done", at + 1)]);
    expect("same-second outcomes, newer work and simultaneous completions stay ordered", [3, 2, 1, 2],
      ["one:Robin stopped with its task still open.", "one:Robin finished its task.", "three:Robin finished its task."]);

    speech.mutedProjects.add(card("mute").id);
    noteCards([card("mute")]);
    speech.mutedProjects.clear();
    state.voice.ready = false;
    noteCards([card("silent")]);
    state.voice.ready = true;
    churn();
    noteCards([card("mute"), card("silent")]);
    expect("unmuting and enabling voice never backfill audio", [2, 2, 0, 2]);

    const worker = { ...card("worker"), director_agent: true, spawned_by: "snapshot-lead" };
    noteCards(["done", "unfinished", "open"].map(how => ({ ...worker, task_end: card("worker", how).task_end })));
    expect("Director agents keep feedback without narration or reasons", [3, 1, 2, 2]);
    const detail = { card: worker, voice_speaks: true, messages: [{ role: "said", text: "Ready for review.", created_at: at }] };
    hearSaid(detail);
    hearSaid(detail);
    const spawned = { ...card("spawned"), spawned_by: first.id };
    noteCards([spawned, spawned]);
    expect("owner speech and ordinary spawned work each queue once", [1, 1, 0, 1],
      ["worker:Ready for review.", "spawned:Robin finished its task."]);
    return results;
  } finally {
    Date.now = saved.now;
    ({ playDone, playNotice, notifyAway, flyPacket, lightsFrame, nextLine } = saved);
    Object.assign(arrivals, { keys: saved.keys, seeded: saved.seeded });
    Object.assign(state, { voice: saved.voice, activity: saved.activity });
    Object.assign(speech, { queue: saved.queue, mutedProjects: saved.muted });
    delete speaksOn["snapshot-machine"];
    for (const id of latestEndings.keys()) if (id.startsWith("snapshot-")) latestEndings.delete(id);
    for (const key of heardLines) if (key.startsWith("snapshot-worker\n")) heardLines.delete(key);
  }
}

checks.endings = async () => {
  // The demo's agents finish in a minute or so; here their time runs eight times as fast.
  const warp = await cdp("Page.addScriptToEvaluateOnNewDocument", {
    source: "const realTimeout = window.setTimeout; window.setTimeout = (step, ms = 0, ...rest) => realTimeout(step, ms > 1000 ? ms / 8 : ms, ...rest);",
  });
  await openDemo();
  for (const result of await run(`(${endingSnapshots})()`)) check(result.what, result.ok, JSON.stringify(result.seen));
  // Every sound and line is counted instead of played, as if Answers aloud were on and every machine spoke.
  await run(`(() => {
    window.heard = { done: 0, notice: 0, endingNotice: 0, lines: [] };
    let ending = false;
    const noteEnd = noteTaskEnd;
    noteTaskEnd = (...args) => { ending = true; try { return noteEnd(...args); } finally { ending = false; } };
    playDone = () => { heard.done++; };
    playNotice = () => { if (ending) heard.endingNotice++; else heard.notice++; };
    window.playLine = nextLine;
    nextLine = () => {};
    state.voice = { ...(state.voice ?? {}), ready: true };
    for (const machine of state.machines) Object.defineProperty(speaksOn, machine.id, { get: () => true, set: () => {}, configurable: true });
    const push = speech.queue.push.bind(speech.queue);
    speech.queue.push = (...lines) => { heard.lines.push(...lines.map((line) => line.name + (line.voice ? " (" + line.voice + ")" : "") + ": " + line.text)); return push(...lines); };
    // The window is behind another, so what reaches a phone is shown on the desktop too.
    heard.shown = [];
    document.hasFocus = () => false;
    const standIn = window.invokeStandIn;
    window.invokeStandIn = (command, args) => {
      if (command === "notify") heard.shown.push(args.alert.project + " · " + args.alert.asking + " · " + args.alert.title);
      return standIn(command, args);
    };
    return true;
  })()`);
  await until("heard.done > 0 && heard.endingNotice > 0", "both endings", 30000);
  // Several more rounds of reading the machines tell nothing again.
  await sleep(4000);
  await run("loadAll()");
  await sleep(500);
  const heard = await run("heard");
  check("the done sound played once", heard.done === 1, JSON.stringify(heard));
  check("the chime played once for the work that could not finish", heard.endingNotice === 1, JSON.stringify(heard));
  check("the endings queued three lines: two said by the announcer, and why one could not finish", heard.lines.length === 3, JSON.stringify(heard.lines));
  // Storefront has several agents at work, so each is said with its number, as two terminals would be told apart.
  const by = await run("(() => { const named = (title) => agentLabel(state.cards.find((card) => card.title === title), true); return { done: named('Compress product images on upload'), unfinished: named('Update the payment library') }; })()");
  check("the announcer says which agent finished, by its project and number, without the card's title",
    /^Storefront \d$/.test(by.done) && by.done !== by.unfinished && heard.lines.includes(`${by.done} (announcer): ${by.done} finished its task.`), JSON.stringify({ by, lines: heard.lines }));
  const unfinished = heard.lines.indexOf(`${by.unfinished} (announcer): ${by.unfinished} couldn't finish its task.`);
  check("and that it couldn't finish, then the agent says why", unfinished >= 0 && heard.lines[unfinished + 1] === `${by.unfinished}: Two refund tests fail with version 5.0, so nothing was committed.`, JSON.stringify(heard.lines));

  // A long reason is read up to the end of a sentence. Here the most that is read ends just after the "3." of a list.
  const reason = `${"Three refund tests fail. 1. The sandbox key has expired. 2. The total is off by ".padEnd(295, "9")}.`;
  const read = await run(`spokenText(${JSON.stringify(`${reason} 3. The receipt is never sent.`)})`);
  check("a long reason is not cut after a list's number, but at the end of the sentence before it", read === reason, JSON.stringify(read));

  // Played, the announcer's line comes without a name before it, and the agent's reason after it is not named again.
  const played = await run(`(() => {
    const said = [], named = [];
    const speak = speakLine, name = playName;
    speakLine = (text, voice, projectId, before) => { said.push([text, voice, Boolean(before)]); };
    playName = (who) => { named.push(who); return Promise.resolve(); };
    try {
      const project = state.projects.find((candidate) => !isMuted(candidate.id));
      speech.queue.length = 0;
      speech.speaker = null;
      const line = { cardId: null, projectId: project.id, name: project.name, queuedAt: Date.now() };
      speech.queue.splice(0, 0, { ...line, text: project.name + " couldn't finish its task.", voice: "announcer" }, { ...line, text: "Two tests fail." });
      playLine();
      playLine();
      return { said, named, voice: voiceOf(project.id), project: project.name };
    } finally {
      speakLine = speak;
      playName = name;
      speech.queue.length = 0;
    }
  })()`);
  check("the announcer's line plays in its voice with no name first, and the reason after it in the agent's, not named again",
    JSON.stringify(played.said) === JSON.stringify([[played.project + " couldn't finish its task.", "announcer", false], ["Two tests fail.", played.voice, false]]) && played.named.length === 0,
    JSON.stringify(played));
  const shown = (what) => heard.shown.filter((line) => line.startsWith(what)).length;
  // Named as its board card is, as the line said aloud names it, not by its conversation ("… on upload").
  check("the desktop shows the done task once, named by its card", shown("Storefront · done · Compress product images") === 1 && shown("Storefront · done · Compress product images on upload") === 0, JSON.stringify(heard.shown));
  check("and the one that could not finish once", shown("Storefront · unfinished · Update the payment library") === 1, JSON.stringify(heard.shown));
  check("and each ask once", ["permission", "secret", "plan"].every((asking) => heard.shown.filter((line) => line.includes(` · ${asking} · `)).length === 1), JSON.stringify(heard.shown));
  const ends = await run("state.cards.filter((card) => card.task_end).map((card) => card.task_end.how).sort()");
  check("the cards say how their work ended", JSON.stringify(ends) === JSON.stringify(["done", "unfinished"]), JSON.stringify(ends));
  await cdp("Page.removeScriptToEvaluateOnNewDocument", { identifier: warp.result.identifier });
};

// What the demo answers, changed on every load by `window.fixture`, when the page sets it: `cards`, `card`, `activity`,
// `projects`, `tasks`, `rooms`, `room` and `sessions` each take the demo's answer and return the one the page gets.
// `usage` and `spoken` are also given the path, as Refresh has one of its own and Earlier asks for a page.
const FIXTURE = `(() => {
  let real = null;
  const wrapped = async (command, args) => {
    const fixture = window.fixture;
    if (command === "send_instruction") (window.instructions ??= []).push({ ...args });
    // The alert that opened the App, once.
    if (command === "push_opened" && fixture?.opened) { const { opened } = fixture; fixture.opened = null; return opened; }
    // A room the demo does not hold is the fixture's to answer.
    const ownRoom = fixture?.room && command === "api" && args?.method === "GET" && /^\\/v1\\/rooms\\/[^/]+$/.test(args.path);
    const answer = ownRoom ? await real(command, args).catch(() => null) : await real(command, args);
    if (!fixture || command !== "api" || args?.method !== "GET") return answer;
    if (args.path === "/v1/tasks/history" && fixture.history) return fixture.history(answer);
    if (args.path === "/v1/decisions" && fixture.decisions) return fixture.decisions(answer);
    if (args.path === "/v1/cards" && fixture.cards) return fixture.cards(answer);
    if (/^\\/v1\\/cards\\/[^/]+$/.test(args.path) && fixture.card) return fixture.card(answer);
    if (args.path === "/v1/projects" && fixture.projects) return fixture.projects(answer);
    if (args.path === "/v1/activity" && fixture.activity) return fixture.activity(answer);
    if (/^\\/v1\\/projects\\/[^/]+\\/tasks$/.test(args.path) && fixture.tasks) return fixture.tasks(answer, args.path.split("/")[3]);
    if (args.path === "/v1/rooms" && fixture.rooms) return fixture.rooms(answer);
    if (args.path === "/v1/sessions" && fixture.sessions) return fixture.sessions(answer);
    if (args.path.startsWith("/v1/spoken") && fixture.spoken) return fixture.spoken(answer, args.path);
    if (args.path.startsWith("/v1/usage") && fixture.usage) return fixture.usage(answer, args.path);
    if (/^\\/v1\\/rooms\\/[^/]+$/.test(args.path) && fixture.room) return fixture.room(answer, args.path.split("/")[3]);
    return answer;
  };
  Object.defineProperty(window, "invokeStandIn", { configurable: true, get: () => (real ? wrapped : undefined), set: (value) => { real = value; } });
})();`;

/**
 * An agent whose plan waits for Proceed keeps its turn open, so its last step is still "Finishing its plan".
 * Its card, its sidebar entry and its board card say "Waiting for you", without the working dot, also when
 * only its run says so because the conversations were not read again yet. One still writing its plan says so.
 */
checks.waiting = async () => {
  const fixture = await cdp("Page.addScriptToEvaluateOnNewDocument", { source: FIXTURE });
  try {
    await openDemo();
    const ids = await run(`(() => {
      const named = (name) => state.projects.find((project) => project.name === name);
      return { waits: named("Admin Dashboard").id, stale: named("Marketing Site").id, writes: named("Mobile App").id };
    })()`);
    await run(`(() => {
      const at = Math.floor(Date.now() / 1000);
      const ids = ${JSON.stringify(ids)};
      const project = (id) => state.projects.find((one) => one.id === id);
      const card = (id, extra) => ({ id: "card-" + id, project_id: id, machine_id: project(id).machine_id, project_name: project(id).name, machine_name: project(id).machine_name,
        harness: project(id).harness, machine_last_seen: at, title: "Plan for " + project(id).name, stage: "running", outcome: null, session_id: "s-" + id, last_agent_message: null,
        updated_at: at, current_instruction: null, terminal: false, ask: null, room_id: null, task_end: null, ...extra });
      const plan = "# Tidy the admin menu\\n\\nThe menu groups its pages.";
      const fake = [
        card(${JSON.stringify(ids.waits)}, { stage: "your_turn", ask: { id: "plan-w", kind: "plan", plan } }),
        card(${JSON.stringify(ids.stale)}, {}),
        card(${JSON.stringify(ids.writes)}, {}),
      ];
      // Each has a helper at work. The two waiting for the user wait for it too, which their plan comes before.
      const helper = { helpers: [{ id: "h", task: "Check menus" }] };
      const runOf = (one, waiting, helpers) => ({ source: "run", ...helpers, project_id: one.project_id, project_name: one.project_name, harness: one.harness, machine_id: one.machine_id,
        machine_name: one.machine_name, card_id: one.id, session_id: null, title: null, working: true, started_at: at - 60, now: at, carrying: false,
        steps: [{ text: "Reading src/menu.ts", at: at - 50 }, { text: "Finishing its plan", at: at - 20 }], ...(waiting ? { waiting: true } : {}) });
      window.fixture = {
        cards: (cards) => [...fake, ...cards.filter((one) => !Object.values(ids).includes(one.project_id) || one.stage === "history")],
        activity: (items) => [...items.filter((item) => !fake.some((one) => one.project_id === item.project_id)),
          runOf(fake[0], true, { ...helper, waiting_for_helpers: true }), runOf(fake[1], true, { ...helper, waiting_for_helpers: true }), runOf(fake[2], false, helper)],
        tasks: (tasks, project) => project === ${JSON.stringify(ids.waits)}
          ? [...tasks, { id: "task-w", project_id: project, title: "Tidy the admin menu", lane: "in_progress", position: 99, notes: [], brief: plan, briefing: false,
              card_id: "card-" + project, origin_card_id: "card-" + project, problem: null, created_at: at, updated_at: at, done_at: null, stage: "running" }]
          : tasks,
      };
      return true;
    })()`);
    await run("loadAll()");
    await run("live.at = 0; loadActivity()");
    await sleep(500);
    await run("paint(); true");
    const look = (id) => run(`(() => {
      const card = document.querySelector('.hub .project-card[data-project-id="${id}"]');
      const entry = document.querySelector('.nav-item.project[data-project-id="${id}"]');
      return { status: card?.querySelector('.status-text')?.textContent ?? null, state: card?.dataset.state ?? null, mood: card?.querySelector('.card-head > .mini-orb')?.dataset.mood ?? null,
        follows: Boolean(card?.querySelector('.card-status[data-live]')), tip: entry?.dataset.tip ?? null, entryDot: Boolean(entry?.querySelector('.dot')),
        helpers: card?.dataset.helpers ?? null, statusTip: card?.querySelector('.card-status')?.dataset.tip ?? null };
    })()`);
    // A few rounds of reading what the agents do, which rewrite a status that follows the steps.
    await sleep(4500);
    const waits = await look(ids.waits);
    const stale = await look(ids.stale);
    const writes = await look(ids.writes);
    check("a plan waiting for Proceed reads Waiting for you on its card, its small orb waiting for you", waits.status === "Waiting for you" && waits.state === "asking" && waits.mood === "yours" && !waits.follows, JSON.stringify(waits));
    check("so does one only its run says waits, before the conversations are read again", stale.status === "Waiting for you" && stale.mood === "yours", JSON.stringify(stale));
    check("one still writing its plan says so, with its helper counted, its small orb at work", writes.status === "Writing its plan… · 1 helper" && writes.mood === "working"
      && writes.helpers === "1" && writes.statusTip === "Finishing its plan. Helper: Check menus", JSON.stringify(writes));
    await shot("waiting-home");
    // Waiting or at work, each stays on Home, and is in the side menu as every agent is.
    const listed = await run(`[${JSON.stringify(ids.waits)}, ${JSON.stringify(ids.stale)}, ${JSON.stringify(ids.writes)}].filter((id) => document.querySelector('.hub .project-card[data-project-id="' + id + '"]')
      && document.querySelector('.nav-item.project[data-project-id="' + id + '"]')).length`);
    check("agents waiting or at work stay on Home, and are in the side menu", listed === 3, String(listed));

    await run(`chooseBoardProjectQuietly(${JSON.stringify(ids.waits)}); navigate('board'); true`);
    await until("Boolean(document.querySelector('.task[data-task=\"task-w\"] .task-status'))", "the waiting work on its board");
    const tile = await run(`(() => { const status = document.querySelector('.task[data-task="task-w"] .task-status'); return { text: status.textContent, dot: Boolean(status.querySelector('.dot')), mood: status.querySelector('.mini-orb')?.dataset.mood ?? null }; })()`);
    check("its board card reads Waiting for you, its small orb waiting for you", tile.text === "Waiting for you" && !tile.dot && tile.mood === "yours", JSON.stringify(tile));
    await shot("waiting-board");
    await run("window.fixture = null; navigate('home'); true");
  } finally {
    await cdp("Page.removeScriptToEvaluateOnNewDocument", { identifier: fixture.result.identifier });
  }
};

checks.pushed = async () => {
  await cdp("Emulation.setDeviceMetricsOverride", { width: 1400, height: 820, deviceScaleFactor: 1, mobile: false });
  await openDemo();
  await until("live.seeded && !live.asking && state.activity.some(i => i.source === 'run')", "initial activity");
  const home = await run(`(async () => {
    const status = [...document.querySelectorAll(".project-card .card-status[data-live]")];
    const agent = state.activity.find(i => i.source === "run" && status.some(s => s.dataset.live === liveKey(i)));
    const id = agent.machine_id;
    const original = structuredClone(state.activity);
    if (!original.some(i => i.machine_id !== id)) {
      original.push({ ...agent, machine_id: "second", card_id: "other", project_id: "other" });
    }
    const standIn = window.invokeStandIn;
    const test = window.pushTest = { id, card: agent.card_id, polls: 0, leases: [] };
    window.invokeStandIn = (command, args) => {
      if (command === "watch_activity") test.leases.push(args.on);
      if (command === "api" && args.path === "/v1/activity") {
        test.polls++;
        if (test.slow) return new Promise(resolve => test.release = () => resolve(original));
        return Promise.resolve(original);
      }
      return standIn(command, args);
    };
    live.at = 0;
    await loadActivity();
    test.send = seq => {
      const items = original.filter(i => i.machine_id === id).map(i => i.card_id === agent.card_id
        ? { ...i, steps: [{ text: "Reading parcel" + seq + ".ts", at: i.now, seq, kind: "reading", count: 1 }] } : i);
      const before = test.polls, start = performance.now();
      takeActivity({ machine_id: id, items });
      return performance.now() - start < 150 && before === test.polls;
    };
    const order = () => [...document.querySelectorAll(".project-card")].map(c => c.dataset.card).join();
    const others = () => JSON.stringify(state.activity.filter(i => i.machine_id !== id).map(i => [liveKey(i), i.steps]));
    const cards = order(), rest = others();
    test.slow = true;
    live.at = 0;
    const slow = loadActivity();
    const fast = test.send(701);
    test.slow = false;
    test.release();
    await slow;
    test.shown = () => [...document.querySelectorAll(".card-status")].some(s => s.dataset.live === liveKey(agent) && s.dataset.tip?.includes("parcel701"));
    const kept = test.shown();
    const stable = order() === cards && others() === rest;
    const before = test.polls;
    takeActivity({ machine_id: id, items: null });
    return { fast, kept, stable, resumed: test.polls === before + 1 && test.shown() && !live.pushing.has(id) };
  })()`);
  check("a step reaches Home within 150 ms without polling and survives an older reply", home.fast && home.kept, JSON.stringify(home));
  check("other machines and Home order stay put", home.stable);
  check("polling resumes with the card still on Home", home.resumed);
  await run("openCard(pushTest.card); true");
  await until("state.openCard === pushTest.card && Boolean(document.querySelector('.detail .live-steps'))", "live conversation");
  check("the open conversation follows within 150 ms without polling", await run(`pushTest.send(702) &&
    document.querySelector(".detail .live-steps .current").dataset.tip.includes("parcel702")`));
  check("a phone renews on screen and switches off when hidden", await run(`(() => {
    state.session.mobile = true;
    Object.defineProperty(document, "visibilityState", { configurable: true, value: "hidden" });
    document.dispatchEvent(new Event("visibilitychange"));
    const ok = pushTest.leases.includes(true) && pushTest.leases.at(-1) === false;
    delete document.visibilityState;
    return ok;
  })()`));
};

// Drive successive polls synchronously in the open demo conversation. Only the motion clock is synthetic.
async function checkLiveSteps() {
  const sample = async (preference) => {
    await cdp("Emulation.setEmulatedMedia", { features: [{ name: "prefers-reduced-motion", value: preference }] });
    return run(String.raw`(() => {
      const item = liveOf(state.detail.card);
      const original = { ...item };
      const ui = currentOrb();
      const host = document.querySelector(".detail .live-steps");
      const at = item.now;
      const read = (n) => ({ kind: "reading", text: "Reading src/parcel" + n + ".ts", at, count: n, seq: 800 + n * 79 });
      const reads = Array.from({ length: 6 }, (_, i) => read(i + 1));
      const draw = (steps, time) => {
        item.steps = steps;
        paintLive(observeSteps(time));
        const line = host.querySelector(".current");
        return { word: line.querySelector(".step-text").textContent, kind: line.dataset.kind, count: line.dataset.count,
          seq: line.dataset.seq, lines: line.dataset.lines, tip: line.dataset.tip, again: line.classList.contains("again"),
          arrived: line.classList.contains("arrived"), tags: ui.tags.childElementCount, waves: ui.orb.waves.length,
          groups: host.querySelectorAll(".step:not(.helper)").length, label: ui.label.textContent };
      };
      try {
        ui.tags.replaceChildren();
        item.started_at = -10;
        item.helpers = [{ id: "sample", task: "Review parcel7.ts" }];
        const first = draw(reads, 0);
        const hidden = !document.body.innerText.includes("parcel") && host.querySelector(".helper").dataset.tip.includes("parcel7.ts");
        const repeat = draw([...reads, read(7)], 100);
        const fast = draw([read(8)], 1599);
        const dip = draw([{ ...read(9), count: 2 }], 1600);
        const later = draw([read(10)], 4100);
        const failed = draw([...reads.slice(2), { kind: "editing", text: "Editing parcel.ts", seq: 2000, at },
          { kind: "command", text: "Running npm run parcel", seq: 2100, at }, { kind: "thinking", text: "Thinking", seq: 2200, at },
          { kind: "command_failed", text: "Command failed", seq: 2300, at }], 4200);
        const privateCommand = !document.body.innerText.includes("npm run parcel");
        item.started_at = -11;
        const old = draw(["Reading parcel1.ts", "Reading parcel2.ts", "Command finished"].map(text => ({ text, at })), 5000);
        const previous = stepOf(item);
        const clean = !document.body.innerText.includes("Command finished");
        const thinking = draw([{ text: "Command finished", at }], 5200);
        const own = draw([{ text: "Fix parcel.ts", at }], 5400);
        const board = ["Looking at the whiteboard", "Reading a board card"].every(text => stepGist(text) === text);
        return { first, hidden, repeat, fast, dip, later, failed, privateCommand, old, previous, clean, thinking, own, board };
      } finally {
        Object.assign(item, original);
        item.helpers = original.helpers;
        ui.tags.replaceChildren();
        paintLive();
      }
    })()`);
  };
  try {
    const a = await sample("no-preference");
    check("six reads show one plain action and four exact steps newest first, with helper files hidden too",
      a.hidden && a.first.word === "Reading files ×6…" && a.first.label === a.first.word && a.first.groups === 1
      && a.first.kind === "reading" && a.first.count === "6" && a.first.seq === "1274" && a.first.lines === ""
      && a.first.tip === [6, 5, 4, 3].map(n => "Reading src/parcel" + n + ".ts").join("\n"), JSON.stringify(a.first));
    check("first sight is quiet and repeats fade at most every 1.5 seconds while counts advance immediately and never dip",
      !a.first.again && !a.first.arrived && !a.first.tags && a.repeat.again && !a.repeat.arrived && !a.fast.again
      && a.fast.word === "Reading files ×8…" && a.dip.again && a.dip.count === "8", JSON.stringify(a));
    check("the orb repeats with a ripple at most every four seconds", a.repeat.tags === 1 && a.repeat.waves === a.first.waves + 1
      && a.dip.tags === 1 && a.later.tags === 2 && a.later.waves === a.first.waves + 2, JSON.stringify(a));
    check("eight steps show three groups, commands stay hidden and failures arrive without an ellipsis",
      a.failed.groups === 3 && a.failed.arrived && a.failed.word === "Command failed" && a.failed.label === a.failed.word && a.privateCommand, JSON.stringify(a.failed));
    check("older steps skip finished commands, preserve board actions and hide filenames",
      a.clean && a.previous === "Reading parcel2.ts" && a.old.word === "Reading files ×2…" && a.thinking.word === "Thinking…"
      && a.own.word === "Working…" && a.board, JSON.stringify(a));
    const b = await sample("reduce");
    check("reduced motion keeps counts without fades, repeat tags or ripples", b.later.count === "10"
      && [b.repeat, b.fast, b.dip, b.later].every(s => !s.again && !s.arrived && !s.tags && s.waves === b.first.waves), JSON.stringify(b));
  } finally {
    await cdp("Emulation.setEmulatedMedia", { features: [] });
  }
}

/**
 * An agent's helpers. Its card counts them after its step, names their tasks in the tooltip, and reads Waiting for them
 * once its turn has ended and only they run; the side menu counts them too. Its conversation lists them under its
 * steps as they start and finish, and on a phone its row on Home counts them as its card does, where it shows its steps.
 */
checks.helpers = async () => {
  const fixture = await cdp("Page.addScriptToEvaluateOnNewDocument", { source: FIXTURE });
  const MENUS = { id: "h1", task: "Check the menus" };
  const MOVEMENT = { id: "h2", task: "Review movement", effort: "xhigh" };
  // The run of the conversation `window.helpedCard` has `window.helpers`, waited for while `window.waitsForHelpers`.
  const follow = (title) => run(`(() => {
    window.helpedCard = state.cards.find((card) => card.title === ${JSON.stringify(title)})?.id ?? null;
    window.fixture = { activity: (items) => items.map((item) => item.source === "run" && item.card_id === window.helpedCard
      ? { ...item, effort: "medium", helpers: window.helpers, ...(window.waitsForHelpers ? { waiting_for_helpers: true } : {}) } : item) };
    return window.helpedCard;
  })()`);
  // Its helpers change, and a look at what the agents do shows it; then a look or two more, which rewrite a status that follows the steps.
  const helpers = async (list, waits = false) => {
    await run(`window.helpers = ${JSON.stringify(list)}; window.waitsForHelpers = ${waits}; live.at = 0; loadActivity(); true`);
    await until(`state.activity.some((item) => item.card_id === window.helpedCard && (item.helpers?.length ?? 0) === ${list.length} && Boolean(item.waiting_for_helpers) === ${waits})`, "the helpers listed");
    await sleep(2500);
  };
  const look = () => run(`(() => {
    const card = document.querySelector('.project-card[data-card="' + window.helpedCard + '"]');
    const status = card?.querySelector('.card-status');
    const entry = document.querySelector('.menu-agent[data-card="' + window.helpedCard + '"]');
    const name = entry?.querySelector('.truncate');
    return { status: status?.querySelector('.status-text')?.textContent ?? null, tip: status?.dataset.tip ?? null, helpers: card?.dataset.helpers ?? null,
      menu: entry?.querySelector('.menu-helpers')?.textContent ?? null, menuHelpers: entry?.dataset.helpers ?? null, menuTip: entry?.dataset.tip ?? null,
      wholeName: name ? name.scrollWidth <= name.clientWidth : null };
  })()`);
  const lines = () => run(`[...document.querySelectorAll('.detail .live-steps .step.helper')].map((line) => [line.querySelector('.step-text').textContent, line.dataset.tip])`);
  const levelColumn = async (where) => {
    const seen = await run(`(() => {
      const line = document.querySelector('.detail .live-steps [data-helper="h2"]');
      const task = line?.querySelector('.step-text')?.getBoundingClientRect();
      const level = line?.querySelector('.helper-effort');
      const box = level?.getBoundingClientRect();
      return task && box && { task: task.width, level: level.textContent, fits: level.scrollWidth <= level.clientWidth && box.width > 0,
        beside: task.right < box.left && Math.abs(line.getBoundingClientRect().right - box.right) < 1 && box.right <= innerWidth,
        unknown: Boolean(document.querySelector('.detail .live-steps [data-helper="h1"] .helper-effort')) };
    })()`);
    check(`${where}, only a known helper level has a column on the right, with room for its task`,
      seen?.level === "Extra high" && seen.task >= 90 && seen.fits && seen.beside && !seen.unknown, JSON.stringify(seen));
  };
  const openIt = async () => {
    await run("openCard(window.helpedCard); true");
    await until("state.openCard === window.helpedCard && Boolean(document.querySelector('.detail .live-steps'))", "its conversation with its steps");
  };
  try {
    await cdp("Emulation.setDeviceMetricsOverride", { width: 1400, height: 820, deviceScaleFactor: 1, mobile: false });
    await openDemo();
    // One of the owner's own agents: "Admin Dashboard Agent #1", nested under its Director, is cut short in the side menu even without a count.
    const title = await run("state.cards.find((card) => card.stage === 'running' && !card.room_id && !card.terminal && !card.director_agent)?.title ?? null");
    check("the demo has an agent at work", Boolean(await follow(title)), title);

    await helpers([MENUS]);
    const one = await look();
    check("its card counts its helper after its step, and the tooltip names the helper's task", /… · 1 helper( · \d+ more at work)?$/.test(one.status ?? "")
      && one.helpers === "1" && (one.tip ?? "").endsWith(". Helper: Check the menus"), JSON.stringify(one));
    check("the side menu counts it beside its whole name, and names its task in the tooltip", one.menu === "1" && one.menuHelpers === "1" && one.wholeName === true
      && (one.menuTip ?? "").includes("Helper: Check the menus"), JSON.stringify(one));

    await helpers([MENUS, MOVEMENT], true);
    const waiting = await look();
    check("its turn over and only its helpers at work, it reads Waiting for 2 helpers", (waiting.status ?? "").startsWith("Waiting for 2 helpers") && waiting.helpers === "2"
      && (waiting.tip ?? "").endsWith(". Medium reasoning. Helpers: Check the menus. Review movement (Extra high)") && waiting.menu === "2", JSON.stringify(waiting));
    // Picked, as whom the orb talks to, its row in the side menu is blue.
    await run("(() => { const entry = document.querySelector('.menu-agent[data-card=\"' + window.helpedCard + '\"]'); entry.click(); entry.scrollIntoView({ block: 'center' }); return true; })()");
    await sleep(300);
    await shot("helpers-home");

    await helpers([MOVEMENT], true);
    const left = await look();
    check("one finished, it reads Waiting for 1 helper", (left.status ?? "").startsWith("Waiting for 1 helper") && left.helpers === "1" && left.menu === "1", JSON.stringify(left));

    await helpers([]);
    const none = await look();
    check("with none left, its card and the side menu count none", !(none.status ?? "").includes("helper") && none.helpers === null && none.menu === null && none.menuHelpers === null, JSON.stringify(none));

    await openIt();
    await helpers([MENUS, MOVEMENT]);
    const both = await lines();
    check("its conversation shows a line for each helper under its steps, with its task", JSON.stringify(both) === JSON.stringify([["Check the menus", "Helper: Check the menus"], ["Review movement", "Helper: Review movement (Extra high)"]]), JSON.stringify(both));
    await levelColumn("On a desktop");
    const under = await run("(() => { const steps = [...document.querySelectorAll('.detail .live-steps > .step')]; return steps.length > 2 && !steps[0].classList.contains('helper') && steps.at(-1).classList.contains('helper'); })()");
    check("under its steps", under === true);
    await shot("helpers-conversation");
    await checkLiveSteps();
    await helpers([MOVEMENT]);
    check("a helper's line goes when it finishes", JSON.stringify(await lines()) === JSON.stringify([["Review movement", "Helper: Review movement (Extra high)"]]), JSON.stringify(await lines()));
    await helpers([]);
    check("and the last one's too", (await lines()).length === 0, JSON.stringify(await lines()));
    await run("closeCard(); true");

    // On a phone, its row on Home counts them as its card does. One that works on a board card shows its title there instead.
    await cdp("Emulation.setDeviceMetricsOverride", { width: 411, height: 923, deviceScaleFactor: 2.625, mobile: true });
    await reloadDemo();
    await until("state.phone === true", "a phone");
    const free = await run("state.cards.find((card) => card.stage === 'running' && !card.room_id && !card.terminal && !card.director_agent && !card.task)?.title ?? null");
    check("the demo has an agent at work on no board card", Boolean(await follow(free)), free);
    await helpers([MENUS]);
    const row = await look();
    check("on a phone its row counts its helper after its step, its task in the tooltip", /… · 1 helper$/.test(row.status ?? "") && row.helpers === "1"
      && (row.tip ?? "").endsWith(". Helper: Check the menus"), JSON.stringify(row));
    await helpers([MENUS, MOVEMENT], true);
    const rowWaiting = await look();
    check("and reads Waiting for 2 helpers once only they run", rowWaiting.status === "Waiting for 2 helpers" && rowWaiting.helpers === "2", JSON.stringify(rowWaiting));
    await run("document.querySelector('.home-row[data-card=\"' + window.helpedCard + '\"]').scrollIntoView({ block: 'center' }); true");
    await sleep(300);
    await shot("helpers-phone-home");
    await openIt();
    await sleep(300);
    check("its conversation on a phone shows both", (await lines()).length === 2, JSON.stringify(await lines()));
    await levelColumn("On a phone");
    await shot("helpers-phone-conversation");
    await run("closeCard(); true");
  } finally {
    await run("window.fixture = null; true").catch(() => {});
    await cdp("Page.removeScriptToEvaluateOnNewDocument", { identifier: fixture.result.identifier });
    await cdp("Emulation.clearDeviceMetricsOverride", {});
  }
};

/**
 * One project's agent asks another's outside any room, through their machine's own room. The asker is a row in its
 * Director's card: the light runs from that card to the asked one's and back with the answer; the row says whom it
 * waits on and the asked one is at work answering; the room shows who asked whom, the question and the answer. The
 * asked agent, with no conversation of its own, comes out of the sidebar's list onto Home while it answers, and goes
 * back after.
 */
checks.asks = async () => {
  const fixture = await cdp("Page.addScriptToEvaluateOnNewDocument", { source: FIXTURE });
  try {
    await openDemo();
    const ids = await run(`(() => {
      const named = (name) => state.projects.find((project) => project.name === name);
      const asker = named("Admin Dashboard"), asked = named("Marketing Site");
      // The newest agent its Director started, which goes by Admin Dashboard Agent #1.
      const conversation = state.cards.find((card) => card.project_id === asker.id && card.stage !== "history" && !card.room_id && !isDirector(card))?.id ?? null;
      return { asker: asker.id, asked: asked.id, machine: asked.machine_id, machineName: asked.machine_name, conversation };
    })()`);
    await run(`(() => {
      const ids = ${JSON.stringify(ids)};
      const at = Math.floor(Date.now() / 1000);
      const key = (id) => ids.machine + "/" + id;
      const member = (id, name) => ({ machine_id: ids.machine, project_id: id, machine_name: ids.machineName, project_name: name, handle: name, keys: { signing: "", sealing: "" } });
      const room = window.machineRoom = {
        id: "room-machine", version: 1, name: ids.machineName, closed: false,
        record: { room: { id: "room-machine", version: 1, name: ids.machineName, owner: "Robin", signed_by: ids.machine, apps: [{ app_id: ids.machine, signing: "" }],
          members: [member(ids.asker, "Admin Dashboard"), member(ids.asked, "Marketing Site")], closed: false }, signature: "" },
        posts: [], asks: [], members: [], reach: [], machine_id: ids.machine,
      };
      const roomCard = { id: "card-room-shop", project_id: ids.asked, machine_id: ids.machine, project_name: "Marketing Site", machine_name: ids.machineName, harness: "codex",
        machine_last_seen: at, title: ids.machineName, stage: "running", outcome: null, session_id: "s-room", last_agent_message: null, updated_at: at, current_instruction: null,
        terminal: false, ask: null, room_id: room.id, task_end: null };
      const summary = () => ({ id: room.id, version: room.version, name: room.name, closed: false, record: room.record, last_post_at: room.posts.reduce((latest, post) => Math.max(latest, post.at), 0) || null });
      window.answering = false;
      window.fixture = {
        rooms: (list) => [...list, summary()],
        room: (detail, id) => (id === room.id ? JSON.parse(JSON.stringify(room)) : detail),
        // Both agents start at rest: the asker's conversations wait for nothing, and the asked has none open.
        projects: (projects) => projects.map((project) => [ids.asker, ids.asked].includes(project.id) ? { ...project, busy: project.id === ids.asked && window.answering } : project),
        cards: (cards) => [...cards.filter((card) => card.project_id !== ids.asked || card.stage === "history")
          .map((card) => card.project_id === ids.asker && card.stage !== "history" ? { ...card, stage: "your_turn", ask: null } : card), ...(window.answering ? [roomCard] : [])],
        activity: (items) => window.answering ? [...items.filter((item) => ![ids.asker, ids.asked].includes(item.project_id)), { source: "run", project_id: ids.asked, project_name: "Marketing Site", harness: "codex",
          machine_id: ids.machine, machine_name: ids.machineName, card_id: roomCard.id, session_id: null, title: null, working: true, started_at: at, now: at, carrying: false, waiting: false,
          steps: [{ text: "Reading src/checkout/coupons.ts", at }] }] : items.filter((item) => ![ids.asker, ids.asked].includes(item.project_id)),
      };
      window.across = [];
      const fly = flyAcross;
      flyAcross = (from, to) => { window.across.push([from, to]); return fly(from, to); };
      return true;
    })()`);
    await run("loadAll()");
    await sleep(600);
    const inList = (id) => run(`Boolean(document.querySelector('.sidebar .nav-item.project[data-project-id="${id}"]')) && !document.querySelector('.hub .project-card[data-project-id="${id}"]')`);
    check("at rest with no conversation, the asked agent waits in the sidebar's list, off Home", await inList(ids.asked));

    // The ask.
    await run(`(() => {
      const room = window.machineRoom;
      const key = (id) => ${JSON.stringify(ids.machine)} + "/" + id;
      const at = Math.floor(Date.now() / 1000);
      room.posts.push({ id: "post-ask", kind: "ask", author: key(${JSON.stringify(ids.asker)}), to: [key(${JSON.stringify(ids.asked)})], text: "Which coupon codes does checkout accept?", transcribed: false, chain: [], answers: [], ending: null, at });
      room.asks.push({ post_id: "post-ask", asker: key(${JSON.stringify(ids.asker)}), asked: key(${JSON.stringify(ids.asked)}), state: "open", created_at: at, ended_at: null, asker_card: ${JSON.stringify(ids.conversation)} });
      room.members = [{ member: key(${JSON.stringify(ids.asked)}), card_id: "card-room-shop", state: "working", waiting: null, plan: null }];
      room.version++;
      window.answering = true;
      return true;
    })()`);
    await run("loadAll()");
    await run("loadRooms(true)");
    await run("live.at = 0; loadActivity()");
    await until("window.across.length > 0", "the light from the asker to the asked");
    check("the light runs from the asker's card to the asked one's", JSON.stringify(await run("window.across[0]")) === JSON.stringify([ids.asker, ids.asked]), JSON.stringify(await run("window.across")));
    await sleep(700);
    await run("paint(); true");
    const card = (id) => run(`(() => {
      const card = document.querySelector('.hub .project-card[data-project-id="${id}"]');
      return card ? { state: card.dataset.state, status: card.querySelector('.status-text').textContent, mood: card.querySelector('.card-head > .mini-orb')?.dataset.mood ?? null, tip: card.querySelector('.card-status').dataset.tip ?? null } : null;
    })()`);
    // The conversation that asked is a row in its Director's card.
    const row = `.hub .child-row[data-card="${ids.conversation}"]`;
    const asker = await run(`(() => {
      const row = document.querySelector(${JSON.stringify(row)});
      return row ? { state: row.dataset.state, status: row.querySelector('.status-text').textContent, mood: row.querySelector('.mini-orb')?.dataset.mood ?? null } : null;
    })()`);
    const asked = await card(ids.asked);
    check("the asker's row says whom it waits on, its small orb waiting on the answer", asker?.state === "waiting-on" && asker.status === "Waiting on Marketing Site" && asker.mood === "waiting-on", JSON.stringify(asker));
    check("the asked card is at work answering, and says whom it answers", asked?.state === "working" && asked.mood === "working" && asked.status === "Reading a file…" && asked.tip?.startsWith("Answering Admin Dashboard"), JSON.stringify(asked));

    // The conversation that asked, on Home and in the side menu, whose orb follows it by itself.
    const entry = `.sidebar .menu-agent[data-card="${ids.conversation}"]`;
    const home = await run(`(() => {
      const row = document.querySelector(${JSON.stringify(row)});
      return row ? { state: row.dataset.state, mood: row.querySelector('.mini-orb')?.dataset.mood ?? null } : null;
    })()`);
    check("on Home the row that asked waits on the answer, its small orb too, while the asked one's works",
      home?.state === "waiting-on" && home.mood === "waiting-on" && asked?.mood === "working", JSON.stringify({ home, asked }));
    await until(`document.querySelector(${JSON.stringify(`${entry} .mini-orb`)})?.dataset.mood === "waiting-on"`, "the asker's small orb in the side menu waiting on the answer");
    const menu = await run(`(() => {
      const entry = document.querySelector(${JSON.stringify(entry)});
      const card = state.cards.find((one) => one.id === ${JSON.stringify(ids.conversation)});
      return entry && card ? { mood: entry.querySelector('.mini-orb').dataset.mood, label: entry.getAttribute('aria-label'), name: agentLabel(card), card: entry.dataset.card, agent: entry.dataset.agent, key: keyOf(card) } : null;
    })()`);
    check("in the side menu its row's small orb waits on the answer too, the row named and keyed as ever",
      menu?.mood === "waiting-on" && menu.label === menu.name && menu.card === ids.conversation && menu.agent === menu.key, JSON.stringify(menu));

    // Unlike every other mood: each small orb side by side, its motion paused at its start, read for what makes it look as it does.
    const MOODS = ["ready", "waiting-on", "thinking", "working", "yours"];
    await run(`(() => {
      document.getElementById('mood-probe')?.remove();
      const probe = document.createElement('div');
      probe.className = 'card-head';
      probe.id = 'mood-probe';
      probe.style.cssText = 'position:fixed;left:8px;top:8px;z-index:1000;background:#fff;padding:12px;gap:16px';
      probe.append(...${JSON.stringify(MOODS)}.map((mood) => miniOrb(mood)));
      document.body.append(probe);
      return true;
    })()`);
    await sleep(100);
    const SIGNATURES = `(() => {
      ${PAUSE_MOODS};
      const look = (orb) => {
        if (!orb) return null;
        const [body, before, after] = [getComputedStyle(orb), getComputedStyle(orb, '::before'), getComputedStyle(orb, '::after')];
        return {
          body: { animation: body.animationName, shadow: body.boxShadow, background: body.backgroundImage },
          before: { animation: before.animationName, opacity: before.opacity },
          after: { animation: after.animationName, opacity: after.opacity, border: after.borderTopWidth, shadow: after.boxShadow },
        };
      };
      return {
        probe: Object.fromEntries([...document.querySelectorAll('#mood-probe > .mini-orb')].map((orb) => [orb.dataset.base, look(orb)])),
        home: look(document.querySelector(${JSON.stringify(`${row} .mini-orb`)})),
        menu: look(document.querySelector(${JSON.stringify(`${entry} .mini-orb`)})),
      };
    })()`;
    const moving = await run(SIGNATURES);
    const waitOrb = moving.probe["waiting-on"];
    const unlike = MOODS.filter((mood) => mood !== "waiting-on").every((mood) => moving.probe[mood] && JSON.stringify(moving.probe[mood]) !== JSON.stringify(waitOrb));
    check("waiting on another agent looks unlike ready, thinking, working and waiting for you", Boolean(waitOrb) && unlike, JSON.stringify(moving.probe));
    check("it holds still with no glow, in a thin ring that comes and goes, where ready has no ring",
      waitOrb?.body.animation === "none" && waitOrb.body.shadow === "none" && waitOrb.after.animation === "mood-wait" && Number(waitOrb.after.opacity) >= 0.5
        && moving.probe.ready?.after.opacity === "0", JSON.stringify({ waitOrb, ready: moving.probe.ready }));
    await shotOf("asks-waiting-orb", row, { scale: 4 });
    await shotOf("asks-waiting-orb-sidebar", entry, { scale: 4 });
    await shotOf("orb-moods", "#mood-probe", { scale: 4 });

    // With less motion asked for, the ring stays, only still, so it still differs from ready without moving.
    await cdp("Emulation.setEmulatedMedia", { features: [{ name: "prefers-reduced-motion", value: "reduce" }] });
    await sleep(200);
    const calm = await run(SIGNATURES);
    const ringStill = (orb) => orb?.body.animation === "none" && orb.after.animation === "none" && Number(orb.after.opacity) >= 0.5;
    check("with less motion asked for, its ring stays, still, on Home, in the side menu and beside the other moods, where ready has none",
      ringStill(calm.home) && ringStill(calm.menu) && ringStill(calm.probe["waiting-on"]) && calm.probe.ready?.after.opacity === "0", JSON.stringify(calm));
    await shotOf("asks-waiting-orb-reduced", row, { scale: 4 });
    // Motion back, and the moods side by side gone, for the rest of the check.
    await cdp("Emulation.setEmulatedMedia", { features: [] });
    await run("document.getElementById('mood-probe')?.remove(); for (const turn of document.getAnimations().filter((animation) => /mood/.test(animation.animationName))) turn.play(); true");
    await shot("asks-home");

    // Asked, it came out onto Home by itself.
    check("asked, its card came out onto Home", Boolean(asked));

    // The room shows who asked whom and the question, and the asker's name opens the conversation that asked.
    await run(`navigate('rooms'); openRoomPage("room-machine"); true`);
    await until("Boolean(document.querySelector('#room .room-post[data-kind=\"ask\"]'))", "the ask in the machine's room");
    const askPost = await run(`(() => { const post = document.querySelector('#room .room-post[data-kind="ask"]'); return { author: post.dataset.author, to: post.querySelector('.room-to')?.textContent, text: post.querySelector('.body').textContent }; })()`);
    check("the room shows who asked whom, and the question", askPost.author === "Admin Dashboard Agent #1" && askPost.to === "To Marketing Site" && askPost.text.includes("Which coupon codes"), JSON.stringify(askPost));
    const chip = await run(`(() => { const chip = document.querySelector('#room .room-member[data-project="Admin Dashboard"]'); return { state: chip.dataset.state, disabled: chip.disabled }; })()`);
    check("the asker's name says it waits, and opens the conversation that asked", chip.state === "Waiting on Marketing Site" && chip.disabled === !ids.conversation && Boolean(ids.conversation), JSON.stringify({ chip, conversation: ids.conversation }));

    // The answer: back along the same way, read in the room, and the put-away card's row lights up.
    await run(`(() => {
      const room = window.machineRoom;
      const key = (id) => ${JSON.stringify(ids.machine)} + "/" + id;
      const at = Math.floor(Date.now() / 1000) + 1;
      room.posts.push({ id: "post-answer", kind: "answer", author: key(${JSON.stringify(ids.asked)}), to: [key(${JSON.stringify(ids.asker)})], text: "SAVE10 and FREESHIP, checked in checkout/coupons.ts.", transcribed: false, chain: [], answers: ["post-ask"], ending: null, at });
      room.asks[0].state = "answered";
      room.members = [{ member: key(${JSON.stringify(ids.asked)}), card_id: "card-room-shop", state: "ready", waiting: null, plan: null }];
      room.version++;
      window.answering = false;
      window.across = [];
      return true;
    })()`);
    await run("loadRooms(true)");
    await until("window.across.length > 0", "the light back with the answer");
    check("the answer's light runs back from the asked to the asker", JSON.stringify(await run("window.across[0]")) === JSON.stringify([ids.asked, ids.asker]), JSON.stringify(await run("window.across")));
    // Its answer given, with no conversation of its own, it goes back to the sidebar's list by itself.
    await run("loadAll()");
    await run("live.at = 0; loadActivity()");
    for (let tries = 0; tries < 50 && !(await inList(ids.asked)); tries++) await sleep(100);
    check("its answer given, the asked agent goes back to the sidebar's list by itself", await inList(ids.asked));
    await until("Boolean(document.querySelector('#room .room-post[data-kind=\"answer\"]'))", "the answer in the room");
    const answerPost = await run(`(() => { const post = document.querySelector('#room .room-post[data-kind="answer"]'); return { author: post.dataset.author, to: post.querySelector('.room-to')?.textContent, text: post.querySelector('.body').textContent }; })()`);
    check("the room shows the answer, from whom and to whom", answerPost.author === "Marketing Site" && answerPost.to === "To Admin Dashboard Agent #1" && answerPost.text.includes("SAVE10"), JSON.stringify(answerPost));
    await sleep(500);
    await shot("asks-room");
    await run(`window.fixture = null; navigate('home'); true`);
  } finally {
    // Later checks have motion again, with nothing left in the corner.
    await cdp("Emulation.setEmulatedMedia", { features: [] });
    await run("document.getElementById('mood-probe')?.remove(); true").catch(() => {});
    await cdp("Page.removeScriptToEvaluateOnNewDocument", { identifier: fixture.result.identifier });
  }
};

/**
 * On a phone the plan above the box has its first line and its buttons, each whole, on every width, and so has the sheet
 * it opens in, whole, from that line. Proceed there closes it.
 * The work goes on the board named by the plan's heading, not by the conversation's first message.
 */
checks.proceeded = async () => {
  await cdp("Emulation.setDeviceMetricsOverride", { width: 411, height: 923, deviceScaleFactor: 2.625, mobile: true });
  await cdp("Emulation.setTouchEmulationEnabled", { enabled: true, maxTouchPoints: 5 });
  try {
    await openDemo();
    await until("state.phone === true", "a phone");
    const card = await run("state.cards.find((card) => card.ask?.kind === 'plan' && card.title === 'Clearer message when a coupon has expired')");
    const id = JSON.stringify(card.id);
    await run(`openCard(${id}); true`);
    await until(`state.detail?.card.id === ${id} && !state.detail.shown && Boolean(document.querySelector('#plan-panel .plan-bar-open'))`, "the plan's line above the box");
    await sleep(300);
    for (const [width, height] of PHONES) {
      await sizePhone(width, height);
      await sleep(300);
      const found = await misfits("#plan-panel");
      const bar = await run(`(() => {
        const line = document.querySelector('#plan-panel .plan-bar-open').getBoundingClientRect();
        const buttons = ['later-plan', 'schedule-plan', 'proceed'].map((id) => document.getElementById(id).getBoundingClientRect());
        return { under: buttons.every((box) => box.top >= line.bottom - 1), row: buttons.every((box) => Math.abs(box.top - buttons[0].top) <= 1), gist: Math.round(document.getElementById('plan-gist').getBoundingClientRect().width) };
      })()`);
      check(`at ${width} wide the plan above the box has Later, Schedule and Proceed whole, in a row under its first line`, allFit(found) && bar.under && bar.row, JSON.stringify({ found, bar }));
      check(`and at ${width} its first line has room to be read`, bar.gist >= 150, JSON.stringify(bar));
      if (width === 360) await shot("plan-bar-360");
    }
    const ending = await run(`(() => {
      const { display, overflowX, whiteSpace, textOverflow } = getComputedStyle(document.querySelector('#plan-panel #plan-gist'));
      return { display, overflowX, whiteSpace, textOverflow };
    })()`);
    check("a first line longer than its room ends in an ellipsis", ending.display === "block" && ending.overflowX === "hidden" && ending.whiteSpace === "nowrap" && ending.textOverflow === "ellipsis", JSON.stringify(ending));
    await run("document.querySelector('#plan-panel .plan-bar-open').click(); true");
    await until("Boolean(document.querySelector('#ask-sheet [data-action=\"proceed\"]'))", "the plan's sheet");
    await sleep(500);
    for (const [width, height] of PHONES) {
      await sizePhone(width, height);
      await sleep(300);
      await run("document.querySelector('.sheet').scrollTop = document.querySelector('.sheet').scrollHeight; true");
      const found = await misfits("#ask-sheet .plan-actions");
      const acts = await run(`[...document.querySelectorAll('#ask-sheet .plan-actions > *')].map((node) => { const box = node.getBoundingClientRect(); return { name: node.dataset.action, on: box.top >= 0 && box.bottom <= innerHeight }; })`);
      check(`at ${width} wide the plan's sheet has Cancel, Later, Schedule and Proceed, whole and inside it`,
        allFit(found) && acts.map(({ name }) => name).join() === "cancel-plan,later,schedule,proceed" && acts.every(({ on }) => on), JSON.stringify({ found, acts }));
      if (width === 360) await shot("plan-sheet-360");
    }
    await run("document.querySelector('#ask-sheet [data-action=\"proceed\"]').click(); true");
    await until(`(state.detail?.card.ask ?? null) === null`, "the plan proceeded");
    await sleep(400);
    const left = await run("({ sheet: Boolean(document.getElementById('ask-sheet')), scrim: Boolean(document.querySelector('.scrim')), open: state.openCard })");
    check("Proceed in the plan's sheet closes it, and the conversation stays open", !left.sheet && !left.scrim && left.open === card.id, JSON.stringify(left));
    check("the plan's line says it is being carried out", (await run("document.getElementById('plan-state')?.textContent ?? null")) === "Carrying out");
    const tasks = await run(`api("GET", "/v1/projects/${card.project_id}/tasks")`);
    const made = tasks.find((task) => task.card_id === card.id && task.lane === "in_progress");
    check("the board card is named by the plan's heading", made?.title === "Coupon reasons in the cart", JSON.stringify(made));
    check("and the conversation keeps its own title", (await run(`state.cards.find((one) => one.id === ${id}).title`)) === card.title);
  } finally {
    await cdp("Emulation.clearDeviceMetricsOverride", {});
  }
};

/**
 * On a phone the screen stays on from the start of a recording, through its words becoming text and the
 * agent's work, to the end of the agent's spoken answer, without a gap, and then lets go. Settings says
 * whether notifications reach the phone, with Turn on while they are off.
 */
checks.awake = async () => {
  const warp = await cdp("Page.addScriptToEvaluateOnNewDocument", {
    source: "const realTimeout = window.setTimeout; window.setTimeout = (step, ms = 0, ...rest) => realTimeout(step, ms > 1000 ? ms / 8 : ms, ...rest);",
  });
  await cdp("Emulation.setDeviceMetricsOverride", { width: 411, height: 923, deviceScaleFactor: 2.625, mobile: true });
  try {
    await openDemo();
    await until("state.phone === true", "a phone");
    // A phone's App, whose native side is counted instead of reached.
    await run(`(() => {
      state.session.mobile = true;
      window.awakeCalls = [];
      window.pushAnswers = [];
      window.pushCalls = [];
      const standIn = window.invokeStandIn;
      window.invokeStandIn = (command, args) => {
        if (command === "keep_awake") { awakeCalls.push({ on: args.on, at: Date.now() }); return Promise.resolve(null); }
        if (command === "push_register") { pushCalls.push(Boolean(args.ask)); return Promise.resolve(pushAnswers.shift() ?? { alerts: "on", error: null }); }
        return standIn(command, args);
      };
      return true;
    })()`);
    const card = await run("state.cards.find((card) => card.stage === 'your_turn' && !card.ask && !card.room_id && card.session_id)");
    const id = JSON.stringify(card.id);
    // A recording, then its words turned into text, then sent.
    await run("recording.active = true; repaintOrb(); true");
    await sleep(1200);
    await run(`dictation.cardId = ${id}; recording.active = false; repaintOrb(); true`);
    await sleep(1500);
    await run(`dictation.cardId = null; sendMessage(${id}, 'Also show it in the mini cart.')`);
    check("the screen goes on with the recording and stays on until the words are sent", JSON.stringify(await run("awakeCalls.map((call) => call.on)")) === "[true]", JSON.stringify(await run("awakeCalls")));
    await until(`(() => { const one = state.cards.find((card) => card.id === ${id}); return one && ['queued', 'running'].includes(one.stage); })()`, "the agent at work", 10000);
    await until(`(() => { const one = state.cards.find((card) => card.id === ${id}); return one && !['queued', 'running'].includes(one.stage); })()`, "the agent's answer", 60000);
    check("it stays on while the agent works on its answer", JSON.stringify(await run("awakeCalls.map((call) => call.on)")) === "[true]", JSON.stringify(await run("awakeCalls")));
    // Its answer is said: a line starts a second after the answer came, and plays for twelve seconds.
    await sleep(1000);
    await run("speech.lines = 1; repaintOrb(); window.lineEnded = 0; setTimeout(() => { speech.lines = 0; lineEnded = Date.now(); repaintOrb(); }, 96000); true");
    await until("lineEnded > 0", "the line's end", 16000);
    check("it stays on until the agent's line has been said", JSON.stringify(await run("awakeCalls.map((call) => call.on)")) === "[true]", JSON.stringify(await run("awakeCalls")));
    await until("awakeCalls.length === 2", "the screen let go", 10000).catch(async (error) => {
      throw new Error(`${error.message}: ${JSON.stringify(await run(`({ waiting: [...awake.waiting].map(([key, wait]) => [key, wait, Date.now() - wait.since]), wanted: Date.now() - awake.wanted, on: awake.on, recording: recording.active, dictation, speaking: speaking(), lines: speech.lines, sources: speech.sources.size, queue: speech.queue.length, mobile: state.session.mobile, stage: state.cards.find((card) => card.id === ${id})?.stage })`))}`);
    });
    const let_go = await run("({ calls: awakeCalls.map((call) => call.on), after: awakeCalls[1].at - lineEnded })");
    check("then it lets go, a few seconds after the line", JSON.stringify(let_go.calls) === "[true,false]" && let_go.after >= 3000 && let_go.after < 6000, JSON.stringify(let_go));

    // Settings: Off with Turn on, which asks again; then On.
    await run("pushAnswers.push({ alerts: 'off', error: null }, { alerts: 'on', error: null }); alerts.pending = null; registerAlerts(); showSettings('general'); true");
    await until("document.getElementById('alerts-state')?.dataset.alerts === 'off'", "notifications off in Settings");
    const off = await run("({ shown: document.getElementById('alerts-state').textContent, button: document.getElementById('alerts-turn-on')?.textContent ?? null })");
    check("Settings says notifications are off, with Turn on", off.shown === "Off" && off.button === "Turn on", JSON.stringify(off));
    await run("document.getElementById('alert-settings').scrollIntoView({ block: 'center' }); true");
    await sleep(300);
    await shot("settings-notifications-off");
    await run("document.getElementById('alerts-turn-on').click(); true");
    await until("document.getElementById('alerts-state')?.dataset.alerts === 'on'", "notifications on in Settings");
    check("Turn on asks the phone again, and then they are on", JSON.stringify(await run("pushCalls.slice(-2)")) === "[false,true]" && !(await run("Boolean(document.getElementById('alerts-turn-on'))")), JSON.stringify(await run("pushCalls")));
    await run("pushAnswers.push({ alerts: 'unavailable', error: 'The Task Hub cannot wake phones.' }); registerAlerts(); true");
    await until("Boolean(document.getElementById('alerts-error'))", "why notifications cannot arrive");
    check("when they cannot arrive, Settings says why", (await run("document.getElementById('alerts-error').textContent")) === "The Task Hub cannot wake phones.");
    await run("document.getElementById('alert-settings').scrollIntoView({ block: 'center' }); true");
    await sleep(300);
    await shot("settings-notifications-unavailable");
  } finally {
    await cdp("Emulation.clearDeviceMetricsOverride", {});
    await cdp("Page.removeScriptToEvaluateOnNewDocument", { identifier: warp.result.identifier });
  }
};

/**
 * A recording: its audio goes over while the user talks, all of it and in order, and its text comes back once and goes
 * out once, to a conversation, a room or a card on the board. Cancel and a recording nothing was heard in send nothing
 * and make no conversation. Whom a recording was begun for keeps its name at the orb, whatever is opened meanwhile, and
 * gets the words. In the last half minute the clock is amber, and at its longest a recording ends by itself.
 * What is recorded is Chrome's own stand-in for a microphone, which beeps.
 */
checks.recording = async () => {
  const press = async (selector) => {
    const [x, y] = await middleOf(selector);
    await cdp("Input.dispatchMouseEvent", { type: "mousePressed", x, y, button: "left", buttons: 1, clickCount: 1 });
    await cdp("Input.dispatchMouseEvent", { type: "mouseReleased", x, y, button: "left", buttons: 0, clickCount: 1 });
  };
  const said = "Also show it in the mini cart.";
  await openDemo();
  await run(`(() => {
    localStorage.setItem("unimatrix.answers-aloud-offered", "1");
    const standIn = window.invokeStandIn;
    window.calls = [];
    // What a machine answers: how long a recording may last, then its text or why there is none, once "held" lets go.
    window.machine = { most: 300, text: ${JSON.stringify(said)}, error: null, held: null };
    window.invokeStandIn = async (command, args) => {
      const recorded = command.startsWith("recording_");
      if (recorded || command === "send_instruction" || command === "room_post") calls.push({ command, ...args, audio: undefined, samples: args.audio ? atob(args.audio).length / 2 : 0 });
      else if (command === "api" && args.method !== "GET") calls.push({ command: args.method + " " + args.path, body: args.body });
      if (!recorded) return standIn(command, args);
      const { most, text, error, held } = machine;
      // The first call takes longest, so audio sent without waiting for it would come out of order.
      await new Promise((done) => setTimeout(done, command === "recording_start" ? 700 : 20));
      calls.push({ command: command + " answered", id: args.id });
      if (command === "recording_start") return most;
      if (command !== "recording_finish") return null;
      if (held) await held;
      if (error) throw error;
      return text;
    };
    return true;
  })()`);
  const added = "calls.filter((call) => call.command === 'recording_add').length";
  const calls = () => run("calls");
  const named = (list, name) => list.filter((call) => call.command === name);
  const made = (list) => named(list, "POST /v1/cards").length;
  /** Starts a recording with a press on `button`, as `answer` says its machine is, and gives its audio time to go over. */
  const record = async (button, answer = {}) => {
    await run(`Object.assign(machine, { most: 300, text: ${JSON.stringify(said)}, error: null, held: null }, ${JSON.stringify(answer)}); calls.length = 0; true`);
    await press(button);
    await until("recording.active && recording.samples > 0", "the microphone");
    await until(`${added} >= 2`, "audio handed over while it is recorded");
  };
  const conversation = async (open) => {
    await run(`closeSheet(); ${open}; true`);
    await until("Boolean(document.querySelector('.detail')) && document.getElementById('dock-orb').getClientRects().length > 0", "a conversation");
    await sleep(400);
  };
  const card = await run("(({ id, project_id }) => ({ id, project_id }))(state.cards.find((card) => card.stage === 'your_turn' && !card.ask && !card.room_id && card.session_id))");
  const fresh = `openFresh(state.projects.find((project) => project.id === ${JSON.stringify(card.project_id)}))`;

  await conversation(`openCard(${JSON.stringify(card.id)})`);
  await record("#dock-orb");
  const before = await calls();
  check("audio goes over while the user still talks", named(before, "recording_add").length >= 2 && !named(before, "recording_finish").length, JSON.stringify(before));
  await press("#dock-orb");
  check("the recording ends with the press, before its text is there", (await run("recording.active")) === false);
  await until("calls.some((call) => call.command === 'send_instruction')", "the message");
  await sleep(1200);
  const sent = await calls();
  const order = sent.filter((call) => call.command.startsWith("recording_"));
  check("the calls go one after another: the start, the audio, the end",
    order.map((call) => call.command).join() === order.map((_, index) => {
      const which = Math.floor(index / 2), name = which === 0 ? "recording_start" : which === order.length / 2 - 1 ? "recording_finish" : "recording_add";
      return index % 2 ? `${name} answered` : name;
    }).join() && new Set(order.map((call) => call.id)).size === 1, JSON.stringify(order));
  check("the project's machine hears it", order[0].projectId === card.project_id, JSON.stringify(order[0]));
  const [handed, recorded] = [order.reduce((sum, call) => sum + (call.samples ?? 0), 0), await run("recording.samples")];
  check("no audio is left out", handed === recorded && recorded >= 32000, JSON.stringify({ handed, recorded }));
  const messages = named(sent, "send_instruction");
  check("one message is sent, with the text marked as transcribed",
    messages.length === 1 && messages[0].cardId === card.id && messages[0].text === `${said}\n\n${await run("TRANSCRIBED_NOTE")}`, JSON.stringify(messages));

  // A conversation not made yet: Cancel, then nothing heard, then words.
  await conversation(fresh);
  await record("#dock-orb");
  await press("#dock-cancel");
  await until("!recording.active", "the recording thrown away");
  const thrown = (await calls()).length;
  await sleep(1500);
  const cancelled = await calls();
  check("Cancel throws it away: no more audio goes, no text is asked for, nothing is sent and no conversation is made",
    named(cancelled, "recording_cancel").length === 1 && named(cancelled.slice(thrown), "recording_add").length === 0 && !named(cancelled, "recording_finish").length && !named(cancelled, "send_instruction").length && !made(cancelled)
      && (await run("isFresh(state.openCard)")), JSON.stringify(cancelled));

  await record("#dock-orb", { error: "Nothing was heard in that recording." });
  await press("#dock-orb");
  await until("document.body.innerText.includes('Nothing was heard in that recording.')", "why there is no text");
  await sleep(1200);
  const silent = await calls();
  check("where nothing was heard it says so, sends nothing and makes no conversation",
    named(silent, "recording_finish").length === 1 && !named(silent, "send_instruction").length && !made(silent) && (await run("isFresh(state.openCard) && !dictation.cardId")), JSON.stringify(silent));

  await record("#dock-orb");
  await press("#dock-orb");
  await until("calls.some((call) => call.command === 'send_instruction')", "the first message of a new conversation");
  await sleep(1200);
  const begun = await calls();
  const place = (name) => begun.findIndex((call) => call.command === name);
  check("with words the conversation is made once, after they came, and gets them once",
    made(begun) === 1 && place("POST /v1/cards") > place("recording_finish answered") && named(begun, "send_instruction").length === 1 && named(begun, "send_instruction")[0].cardId === (await run("state.openCard")), JSON.stringify(begun));

  // A room, with nobody picked, then with one of its agents.
  await run("closeCard(); navigate('rooms'); true");
  await until("(rooms.list ?? []).some((room) => room.name === 'Launch')", "the rooms");
  const room = await run("rooms.list.find((room) => room.name === 'Launch').id");
  await run(`openRoomPage(${JSON.stringify(room)}); true`);
  await until("Boolean(openRoom()) && Boolean(document.getElementById('room-message')) && Boolean(roomTranscriber(openRoom()))", "the room");
  const member = await run(`(({ key, project_id }) => ({ key, project_id }))(roomTranscriber(openRoom()))`);
  await run(`setRoomPicks(${JSON.stringify(room)}, []); rooms.drafts[${JSON.stringify(room)}] = ''; paintMain(false); true`);
  await sleep(400);
  await record("#dock-orb");
  await press("#dock-orb");
  await until(`document.getElementById('room-message')?.value === ${JSON.stringify(said)}`, "the text in the room's box");
  const left = await calls();
  check("a room's recording is heard by a member's machine, and its text waits in the box while nobody is picked",
    named(left, "recording_start")[0].projectId === member.project_id && !named(left, "room_post").length, JSON.stringify(left));
  await run(`setRoomPicks(${JSON.stringify(room)}, [${JSON.stringify(member.key)}]); rooms.drafts[${JSON.stringify(room)}] = ''; rooms.dictated[${JSON.stringify(room)}] = false; paintMain(false); true`);
  await sleep(400);
  await record("#dock-orb");
  await press("#dock-orb");
  await until("calls.some((call) => call.command === 'room_post')", "the post");
  await sleep(800);
  const posts = named(await calls(), "room_post");
  check("with an agent picked it is posted once, marked as transcribed", posts.length === 1 && posts[0].text === said && posts[0].transcribed === true && posts[0].to.join() === member.key, JSON.stringify(posts));

  // A note on a card, whose text takes a while, and a recording for a conversation meanwhile.
  await run("chooseBoardProjectQuietly(state.projects.find((project) => project.name === 'Storefront').id); navigate('board'); true");
  await until("(board.tasks ?? []).some((task) => task.lane === 'ideas')", "Storefront's board");
  const task = await run("(() => { const task = board.tasks.find((task) => task.lane === 'ideas'); openTask(task); return { id: task.id, project_id: task.project_id }; })()");
  await until("Boolean(document.getElementById('task-speak'))", "Speak on the card");
  await sleep(400);
  await record("#task-speak");
  await run("machine.held = new Promise((done) => { window.letGo = done; }); true");
  await press("#task-speak");
  await until("document.getElementById('task-speak')?.textContent === 'Hearing'", "the note being heard");
  const first = await run("recording.id");
  await conversation(`openCard(${JSON.stringify(card.id)})`);
  await press("#dock-orb");
  await until(`recording.active && recording.id !== ${first} && recording.samples > 0`, "a second recording while the note is heard");
  await run("letGo(); true");
  const notes = `POST /v1/projects/${task.project_id}/tasks/${task.id}/notes`;
  await until(`calls.some((call) => call.command === ${JSON.stringify(notes)})`, "the note on its card");
  await sleep(800);
  const noted = await calls();
  check("a spoken note is added to its card once, also with another recording under way",
    named(noted, notes).length === 1 && named(noted, notes)[0].body.text === said && named(noted, notes)[0].body.spoken === true && named(noted, "recording_start")[0].projectId === task.project_id && (await run("recording.active")), JSON.stringify(noted));
  await press("#dock-cancel");
  await until("!recording.active", "the second recording thrown away");

  // A recording begun for one agent, with another one's conversation opened before its words go out.
  await run(`closeCard(); navigate('home'); selectProject(${JSON.stringify(card.id)}); true`);
  await sleep(800);
  const other = await run(`(() => {
    const one = state.cards.find((one) => one.stage !== 'history' && !one.room_id && !one.terminal && machineOnline(one.machine_id) && one.project_id !== ${JSON.stringify(card.project_id)});
    return { id: one.id, name: agentName(one), begun: agentName(${JSON.stringify(card.id)}) };
  })()`);
  const atOrb = () => run(`(() => {
    const row = document.getElementById('targets'), badges = [...row.querySelectorAll('.target')];
    return { names: badges.map((badge) => badge.textContent).join(), solid: row.classList.contains('recording') && badges.every((badge) => badge.disabled), open: state.openCard };
  })()`);
  await record("#dock-orb");
  await conversation(`openCard(${JSON.stringify(other.id)})`);
  const talking = await atOrb();
  await run("machine.held = new Promise((done) => { window.letGo = done; }); true");
  await press("#dock-orb");
  await until("!recording.active && Boolean(dictation.cardId)", "the recording being heard");
  const hearing = await atOrb();
  await run("letGo(); true");
  await until("calls.some((call) => call.command === 'send_instruction')", "its words on their way");
  await sleep(800);
  const gone = await atOrb();
  const went = named(await calls(), "send_instruction");
  check("a recording keeps the name it was begun for at the orb, with another conversation open, until its words go out",
    [talking, hearing].every((seen) => seen.names === other.begun && seen.solid && seen.open === other.id) && gone.names === other.name && !gone.solid, JSON.stringify({ other, talking, hearing, gone }));
  check("and they go to that agent", went.length === 1 && went[0].cardId === card.id, JSON.stringify(went));

  // The end of a recording, with a machine from before and with a new one. What was recorded is made longer by hand.
  for (const most of [120, 300]) {
    await conversation(`openCard(${JSON.stringify(card.id)})`);
    await record("#dock-orb", { most });
    await until(`recording.most === ${most}`, "how long it may last");
    const at = (seconds) => run(`recording.samples = ${seconds} * 16000; true`);
    const clock = () => run(`(() => {
      const label = document.getElementById('dock-state'), probe = document.createElement('span');
      probe.style.color = 'var(--amber)';
      label.after(probe);
      const amber = getComputedStyle(probe).color;
      probe.remove();
      return { ending: label.hasAttribute('data-ending'), amber: getComputedStyle(label).color === amber, shown: label.textContent };
    })()`);
    await at(most - 40);
    await sleep(300);
    const calm = await clock();
    await at(most - 30);
    await sleep(300);
    const ending = await clock();
    if (most === 300) await shot("recording-ending");
    check(`the clock turns amber for the last 30 of ${most} seconds`, !calm.ending && !calm.amber && ending.ending && ending.amber && /^\d:\d\d$/.test(ending.shown), JSON.stringify({ calm, ending }));
    check(`and goes on until ${most} seconds`, (await run("recording.active")) === true && !named(await calls(), "recording_finish").length);
    await at(most - 1);
    await until("!recording.active", "the recording's own end", 5000);
    await until("calls.some((call) => call.command === 'send_instruction')", "its message");
    await sleep(800);
    const ended = await calls();
    check(`at ${most} seconds it ends by itself and is sent once`, named(ended, "recording_finish").length === 1 && named(ended, "send_instruction").length === 1 && !(await clock()).ending, JSON.stringify(ended));
  }
};

// One more room on every load, "Checkout", for FIXTURE to answer: its agent and its posts are what "check-news" holds in
// localStorage, so they are there after a reload too. The window is in front.
const ROOM_NEWS = `(() => {
  const news = () => JSON.parse(localStorage.getItem("check-news") ?? "null");
  const room = ({ member, posts }) => {
    const about = { id: "room-news", version: 1, name: "Checkout", closed: false };
    return { ...about, last_post_at: Math.max(...posts.map((post) => post.at)), posts, asks: [], members: [], reach: [], answered: [member.machine_id],
      record: { room: { ...about, owner: "Robin", signed_by: member.machine_id, apps: [], members: [member] }, signature: "" } };
  };
  window.fixture = {
    rooms: (list) => (news() ? [...list, room(news())] : list),
    room: (detail, id) => (id === "room-news" ? room(news()) : detail),
  };
  document.hasFocus = () => true;
})();`;

/**
 * A seat its project's Director fills goes by the Director's name, as its machine says, on its To chip, in the members
 * bar, as its posts' author and in the @ picker, while the seat keeps its project's name to be found by, and the sheet
 * that invites to a room lists projects. Delete room, in a room's Edit sheet, takes the room off the page at once. A
 * machine that missed it and still lists the room open, at an older version, does not bring it back: the machines
 * that had it list it closed, and closed is left out. What others post in a room that isn't open is counted beside
 * Rooms and on the room, until the room is opened, and after a reload too. An answer to a typed post is not read out,
 * also with Answers aloud on; its light still runs. The room a computer makes by itself, for what its agents ask each
 * other, is listed last as Between agents, counts nothing as new, and is only to read.
 */
checks.rooms = async () => {
  const fixture = await cdp("Page.addScriptToEvaluateOnNewDocument", { source: FIXTURE });
  try {
    await openDemo();
    await run("navigate('rooms'); true");
    await until("(rooms.list ?? []).some((room) => room.name === 'Launch')", "the rooms");
    const launch = await run(`(() => {
      const room = rooms.list.find((room) => room.name === 'Launch');
      const seat = room.record.room.members.find((member) => member.project_name === 'Storefront');
      return { id: room.id, key: seat.machine_id + '/' + seat.project_id, project: seat.project_id };
    })()`);
    // Storefront's machine says its Director fills the seat.
    await run(`window.fixture = { room: (answer) => answer && ({ ...answer, members: (answer.members ?? []).map((row) => row.member === ${JSON.stringify(launch.key)} ? { ...row, director: true, name: 'Storefront Director' } : row) }) }; true`);
    await run(`openRoomPage(${JSON.stringify(launch.id)}); true`);
    await until(`(document.getElementById('room-to-${launch.project}')?.textContent ?? '').includes('Storefront Director')`, "the Director's To chip");
    const seat = await run(`(() => {
      const chip = document.getElementById('room-to-${launch.project}');
      const member = document.querySelector('#room .room-member[data-member="${launch.key}"]');
      const authors = [...document.querySelectorAll('.room-post')].filter((post) => post.querySelector('.room-author')?.textContent === 'Storefront Director').length;
      pickByAt(rooms.details[${JSON.stringify(launch.id)}], document.getElementById('room-message'));
      const picked = document.querySelector('.menu [data-member="${launch.key}"]');
      const at = picked ? { text: picked.textContent, project: picked.dataset.project, director: picked.hasAttribute('data-director') } : null;
      closeOpenMenu?.();
      return {
        chip: { text: chip.textContent, project: chip.dataset.project, director: chip.hasAttribute('data-director') },
        member: member ? { text: member.querySelector('.member-name')?.textContent, project: member.dataset.project, director: member.hasAttribute('data-director') } : null,
        authors, at,
        others: [...document.querySelectorAll('#room-targets .target[data-director]')].length,
      };
    })()`);
    check("the Director's To chip has its name, and the seat its project's", seat.chip.text.includes("Storefront Director") && seat.chip.project === "Storefront" && seat.chip.director, JSON.stringify(seat.chip));
    check("so has its place in the members bar", seat.member?.text === "Storefront Director" && seat.member.project === "Storefront" && seat.member.director, JSON.stringify(seat.member));
    check("and its posts' author", seat.authors >= 2, JSON.stringify(seat.authors));
    check("and the @ picker", seat.at?.text === "Storefront Director" && seat.at.project === "Storefront" && seat.at.director, JSON.stringify(seat.at));
    check("the other seats keep their agents' names", seat.others === 1, JSON.stringify(seat.others));
    const invite = await run(`(() => { openRoomSheet(); const pick = document.querySelector('.room-pick[data-project="Storefront"]'); const text = pick?.textContent ?? null; closeSheet(); return text; })()`);
    check("the sheet that invites to a room lists projects", invite !== null && !invite.includes("Director"), JSON.stringify(invite));

    // With Answers aloud on, on a machine that speaks, from an agent not muted, and on Home, where the answer's light runs.
    await run("navigate('home'); true");
    await until(`Boolean(cardElement(${JSON.stringify(launch.project)}))`, "Storefront on Home");
    // At once, so nothing said meanwhile elsewhere in the demo is counted.
    const answered = await run(`(() => {
      const room = rooms.details[${JSON.stringify(launch.id)}];
      const { key, machine_id, project_id } = roomMembers(room).find((member) => member.key === ${JSON.stringify(launch.key)});
      const saved = { voice: state.voice, queue: speech.queue, muted: speech.mutedProjects, mutedAll: speech.mutedAll, speaks: speaksOn[machine_id], nextLine, flyLight, lightsFrame };
      const lights = [];
      try {
        state.voice = { ready: true };
        Object.assign(speech, { queue: [], mutedProjects: new Set(), mutedAll: false });
        speaksOn[machine_id] = true;
        nextLine = () => {};
        lightsFrame = () => true;
        flyLight = (card, kind) => { lights.push([card.dataset.projectId === project_id, kind]); };
        const post = (id, more) => ({ id, transcribed: false, chain: [], answers: [], ending: null, at: Math.floor(Date.now() / 1000), ...more });
        heardInRoom({ ...room, posts: [
          post("post-typed", { kind: "message", author: USER_KEY, to: [key], text: "Is the cart ready?" }),
          post("post-typed-answer", { kind: "answer", author: key, to: [USER_KEY], text: "Yes, and all its tests pass.", answers: ["post-typed"] }),
        ] }, false);
        return { lines: speech.queue.map((line) => line.text), lights };
      } finally {
        state.voice = saved.voice;
        Object.assign(speech, { queue: saved.queue, mutedProjects: saved.muted, mutedAll: saved.mutedAll });
        if (saved.speaks === undefined) delete speaksOn[machine_id]; else speaksOn[machine_id] = saved.speaks;
        ({ nextLine, flyLight, lightsFrame } = saved);
      }
    })()`);
    check("with Answers aloud on, an answer to a typed post queues no line, and its light runs from the agent's card",
      answered.lines.length === 0 && JSON.stringify(answered.lights) === '[[true,"in"]]', JSON.stringify(answered));
    await run("navigate('rooms'); true");
    await run("window.fixture = null; true");
    const room = await run("({ ...rooms.list[0] })");
    // One machine never heard the room was deleted, and lists the copy it has.
    await run(`window.fixture = { rooms: (answer) => [...answer, ${JSON.stringify({ ...room, closed: false })}] }; true`);
    await run(`openRoomPage(${JSON.stringify(room.id)}); true`);
    await until("Boolean(document.getElementById('room-edit'))", "the room's Edit");
    await run("document.getElementById('room-edit').click(); true");
    await until("Boolean(document.getElementById('room-delete'))", "Delete room");
    check("a room's sheet has Delete room, and no Close room", (await run("document.getElementById('room-delete').textContent === 'Delete room' && !document.getElementById('room-close')")) === true);
    await run("document.getElementById('room-delete').click(); true");
    await until("Boolean(document.getElementById('room-delete-confirm'))", "the question");
    check("it asks first", (await run("document.querySelector('.sheet')?.textContent.includes('Delete " + room.name + "?')")) === true);
    await run("document.getElementById('room-delete-confirm').click(); true");
    await until(`!document.querySelector('[data-room-id="${room.id}"]')`, "the room gone from the page");
    const after = await run(`({ listed: rooms.list.some((listed) => listed.id === ${JSON.stringify(room.id)}), open: rooms.openId, kept: localStorage.getItem('unimatrix.room-open') })`);
    check("Delete room takes it off the page at once, and closes it", !after.listed && after.open === null && after.kept === null, JSON.stringify(after));
    await run("loadRooms(true); true");
    await sleep(1500);
    const stale = await run(`({ listed: rooms.list.some((listed) => listed.id === ${JSON.stringify(room.id)}), shown: Boolean(document.querySelector('[data-room-id="${room.id}"]')) })`);
    check("an older open copy on a machine that missed it does not bring it back", !stale.listed && !stale.shown, JSON.stringify(stale));

    // The posts that came while the room wasn't open are counted, in the menu and on its row.
    const news = await cdp("Page.addScriptToEvaluateOnNewDocument", { source: ROOM_NEWS });
    try {
      await openDemo();
      const held = "(rooms.details['room-news']?.posts.length ?? 0)";
      // Someone posts, an agent of the room or the owner, and the rooms are read.
      const post = (by, text) => run(`(() => {
        const news = JSON.parse(localStorage.getItem("check-news"));
        const author = ${JSON.stringify(by)} === "owner" ? USER_KEY : news.member.machine_id + "/" + news.member.project_id;
        news.posts.push({ id: "post-news-" + news.posts.length, kind: author === USER_KEY ? "message" : "note", author, to: [], text: ${JSON.stringify(text)}, transcribed: false, chain: [], answers: [], ending: null,
          at: news.posts[0].at + news.posts.length });
        localStorage.setItem("check-news", JSON.stringify(news));
        return loadRooms(true);
      })()`);
      const counts = () => run(`(() => {
        const badge = document.querySelector('#room-list [data-room-id="room-news"] .badge');
        return { menu: document.querySelector('#nav-rooms .badge')?.textContent ?? null, tip: document.querySelector('#nav-rooms .badge')?.dataset.tip ?? null,
          row: badge?.textContent ?? null, label: badge?.getAttribute('aria-label') ?? null, all: document.querySelectorAll('#room-list .badge').length, posts: ${held} };
      })()`);
      const none = (seen) => seen.menu === null && seen.row === null && seen.all === 0;
      const two = (seen) => seen.menu === "2" && seen.tip === "2 new messages" && seen.row === "2" && seen.label === "2 new messages" && seen.all === 1;

      // The room, with a post from before this device knew it.
      await run(`(() => {
        const { id, name, machine_id, machine_name } = state.projects.find((project) => project.name === "Storefront");
        const member = { machine_id, project_id: id, machine_name, project_name: name, handle: name, keys: { signing: "", sealing: "" } };
        localStorage.setItem("check-news", JSON.stringify({ member, posts: [{ id: "post-news-0", kind: "note", author: machine_id + "/" + id, to: [], text: "The coupons are checked.",
          transcribed: false, chain: [], answers: [], ending: null, at: Math.floor(Date.now() / 1000) - 60 }] }));
        navigate("rooms");
        return loadRooms(true);
      })()`);
      await until(`${held} === 1 && Boolean(document.querySelector('#room-list [data-room-id="room-news"]'))`, "the room in the list");
      let seen = await counts();
      check("a room this device had no record of starts as read", none(seen), JSON.stringify(seen));

      await post("agent", "The cart shows the sale price.");
      await post("agent", "All tests pass.");
      await until(`${held} === 3`, "two posts in the room");
      seen = await counts();
      check("two posts in a room that isn't open show 2 beside Rooms and on the room, and on no other", two(seen), JSON.stringify(seen));
      await shot("rooms-new-messages");
      await post("owner", "Thanks, ship it on Friday.");
      await until(`${held} === 4`, "the owner's own post");
      seen = await counts();
      check("the owner's own post adds nothing", two(seen), JSON.stringify(seen));

      const again = async () => {
        await reloadDemo();
        await run("navigate('rooms'); true");
        await until(`${held} > 0 && !rooms.asking && Boolean(document.querySelector('#room-list [data-room-id="room-news"]'))`, "the rooms after a reload");
        return counts();
      };
      seen = await again();
      check("after a reload the count is what it was", two(seen) && seen.posts === 4, JSON.stringify(seen));

      await run(`document.querySelector('#room-list [data-room-id="room-news"]').click(); true`);
      await until("document.getElementById('room')?.dataset.roomId === 'room-news'", "the room open");
      seen = await counts();
      check("opening the room clears both", none(seen), JSON.stringify(seen));
      await post("agent", "It is live.");
      await until("document.querySelectorAll('#room-posts .room-post').length === 5", "the post in the open room");
      seen = await counts();
      check("a post that arrives while the room is open and in front adds nothing", none(seen), JSON.stringify(seen));
      // Read, it stays so. The room last open is not opened by the reload, which would read it again.
      await run("localStorage.removeItem('unimatrix.room-open'); true");
      seen = await again();
      check("and neither does it after a reload", none(seen) && seen.posts === 5, JSON.stringify(seen));
    } finally {
      await cdp("Page.removeScriptToEvaluateOnNewDocument", { identifier: news.result.identifier });
    }

    // Two more rooms with the same two agents of one computer, both at work: "Checkout", made in an App, and the computer's own.
    const addRooms = () => run(`(() => {
      const { machine_id, machine_name } = state.projects.find((project) => project.name === "Storefront");
      const members = state.projects.filter((project) => project.machine_id === machine_id).slice(0, 2)
        .map(({ id, name }) => ({ machine_id, project_id: id, machine_name, project_name: name, handle: name, keys: { signing: "", sealing: "" } }));
      const [asker, asked] = members.map((member) => machine_id + "/" + member.project_id);
      const at = Math.floor(Date.now() / 1000) - 60;
      const room = (id, name, app) => {
        const about = { id, version: 1, name, closed: false };
        return { ...about, posts: [], asks: [], reach: [], answered: [machine_id], members: [{ member: asked, card_id: null, state: "working", waiting: null, plan: null }],
          record: { room: { ...about, owner: "Robin", signed_by: app, apps: [{ app_id: app, signing: "" }], members }, signature: "" } };
      };
      const held = [room("room-made", "Checkout", "app-robin"), room("room-own", machine_name, machine_id)];
      const copy = (value) => JSON.parse(JSON.stringify(value));
      window.fixture = {
        rooms: (list) => [...list, ...held.map(({ id, version, name, closed, record, posts }) => copy({ id, version, name, closed, record, last_post_at: posts.at(-1).at }))],
        room: (detail, id) => copy(held.find((one) => one.id === id) ?? detail),
      };
      // An agent asks the other in both rooms, in the computer's own last.
      window.askInBoth = (text) => {
        held.forEach((one, index) => one.posts.push({ id: one.id + "-" + one.posts.length, kind: "ask", author: asker, to: [asked], text, transcribed: false, chain: [], answers: [], ending: null,
          at: at + 10 * one.posts.length + index }));
        return loadRooms(true);
      };
      navigate("rooms");
      return window.askInBoth("Which coupon codes does checkout accept?");
    })()`);
    const bothHold = (count) => `["room-made", "room-own"].every((id) => rooms.details[id]?.posts.length === ${count}) && !rooms.asking`;
    // Opened one after the other, the room made in an App first, so what it has must go again.
    const compare = async (where) => {
      const opened = async (id) => {
        await run(`openRoomPage(${JSON.stringify(id)}); true`);
        await until(`document.getElementById('room')?.dataset.roomId === ${JSON.stringify(id)}`, "the room open");
        return run(`({ posts: document.querySelectorAll('#room-posts .room-post').length,
          has: ["room-message", "room-targets", "room-stop", "room-edit"].filter((id) => document.getElementById(id)) })`);
      };
      const made = await opened("room-made"), own = await opened("room-own");
      check(`${where} the computer's own room has its posts and no box, Stop or Edit, and an ordinary one has all of them`,
        own.posts === 2 && own.has.length === 0 && made.posts === 2 && made.has.length === 4, JSON.stringify({ own, made }));
    };
    await openDemo();
    await addRooms();
    await until(bothHold(1), "both rooms");
    await run("askInBoth('And does it take two at once?')");
    await until(bothHold(2), "a new post in both");
    const listed = await run(`({ menu: document.querySelector('#nav-rooms .badge')?.textContent ?? null, newest: rooms.list[0].id,
      rows: [...document.querySelectorAll('#room-list .room-item')].map((row) => [row.dataset.roomId, row.querySelector('.grow').textContent, row.querySelector('.badge')?.textContent ?? null]) })`);
    check("the computer's own room is last though it has the newest post, is called Between agents, and counts nothing as new, there or beside Rooms",
      listed.newest === "room-own" && JSON.stringify(listed.rows.at(-1)) === '["room-own","Between agents",null]'
        && listed.rows.find(([id]) => id === "room-made")?.[2] === "1" && listed.menu === "1", JSON.stringify(listed));
    await compare("on a desktop");
    await shot("rooms-own");
    await run("window.fixture = null; true");

    // On the narrowest phone a room's sheet has Delete room on a row of its own, over Cancel and Save. New room has one row.
    await sizePhone(360, 780);
    await cdp("Emulation.setTouchEmulationEnabled", { enabled: true, maxTouchPoints: 5 });
    await openDemo();
    await until("state.phone === true", "a phone");
    await run("navigate('rooms'); true");
    await until("(rooms.list ?? []).length > 0", "the rooms on a phone");
    const tops = () => run("Object.fromEntries([...document.querySelectorAll('.room-sheet + .sheet-actions .btn')].map((button) => [button.id, Math.round(button.getBoundingClientRect().top)]))");
    await run("openRoomSheet(rooms.list[0]); true");
    await until("Boolean(document.getElementById('room-delete'))", "a room's sheet on a phone");
    await sleep(500);
    const edit = { found: await misfits(".room-sheet + .sheet-actions"), tops: await tops() };
    check("at 360 wide a room's sheet has Delete room over Cancel and Save, each whole and inside it",
      allFit(edit.found) && Object.keys(edit.tops).length === 3 && edit.tops["room-delete"] < edit.tops["room-save"] && edit.tops["room-sheet-cancel"] === edit.tops["room-save"], JSON.stringify(edit));
    await shot("room-edit-360");
    await run("closeSheet(); true");
    await sleep(300);
    await run("openRoomSheet(); true");
    await until("Boolean(document.getElementById('room-save')) && !document.getElementById('room-delete')", "New room on a phone");
    await sleep(500);
    const fresh = { found: await misfits(".room-sheet + .sheet-actions"), tops: await tops() };
    check("and New room has Cancel and Create in one row", allFit(fresh.found) && Object.keys(fresh.tops).length === 2 && fresh.tops["room-sheet-cancel"] === fresh.tops["room-save"], JSON.stringify(fresh));
    await run("closeSheet(); true");

    await addRooms();
    await run("askInBoth('And does it take two at once?')");
    await until(bothHold(2), "both rooms on a phone");
    await compare("on a phone");
    await shot("rooms-own-phone");
  } finally {
    await run("window.fixture = null; true").catch(() => {});
    await cdp("Page.removeScriptToEvaluateOnNewDocument", { identifier: fixture.result.identifier });
    await cdp("Emulation.setTouchEmulationEnabled", { enabled: false });
    await cdp("Emulation.clearDeviceMetricsOverride", {});
  }
};

/**
 * The Board stays where it is read: its columns and the row of them keep their place when the page is drawn again, as
 * it is while agents work. So do the list of rooms and, on a phone, the Board's page and a room's members.
 */
checks.board = async () => {
  const fixture = await cdp("Page.addScriptToEvaluateOnNewDocument", { source: FIXTURE });
  // Every project's board has long columns and one card at work. `window.renamed` is a new title for one card.
  const fill = () => run(`(() => {
    const at = Math.floor(Date.now() / 1000);
    const task = (project, lane, index, extra) => ({ id: lane + "-" + index, project_id: project, title: "Card " + index + " in " + lane, lane, position: index, notes: [],
      brief: "# Card " + index + "\\n\\n- What it changes, in a line long enough to fill both lines a card on the board shows of its brief.", briefing: false,
      card_id: null, origin_card_id: null, problem: null, created_at: at - 90000, updated_at: at - 90000, done_at: null, stage: null, checked: false, ...extra });
    const many = (project, lane, count, extra) => Array.from({ length: count }, (_, index) => task(project, lane, index + 1, extra));
    window.renamed = null;
    window.fixture = { tasks: (tasks, project) => [...many(project, "ideas", 3), ...many(project, "todo", 24), ...many(project, "done", 16, { done_at: at - 90000 }),
      task(project, "in_progress", 1, { card_id: "card-board", stage: "running" })]
      .map((one) => (one.id === "todo-20" && window.renamed ? { ...one, title: window.renamed } : one)) };
    return true;
  })()`);
  const projectId = (name) => run(`state.projects.find((project) => project.name === ${JSON.stringify(name)}).id`);
  const ready = (id) => until(`board.projectId === ${JSON.stringify(id)} && board.tasks?.length === 44 && !board.asking && document.querySelectorAll('.task').length === 44`, "the long board");
  // Scrolls each element to its place, [selector, top, left], does `change`, and once they are made again reads where the new ones are.
  const stays = async (name, at, change, done = "true") => {
    const set = await run(`(() => {
      window.before = ${JSON.stringify(at)}.map(([selector, top, left]) => { const node = document.querySelector(selector); node.scrollTop = top; node.scrollLeft = left; return node; });
      return window.before.map((node) => [Math.round(node.scrollTop), Math.round(node.scrollLeft)]);
    })()`);
    check(`${name}: there is more than fits, so it scrolls`, JSON.stringify(set) === JSON.stringify(at.map(([, top, left]) => [top, left])), JSON.stringify(set));
    await run(`${change}; true`);
    await until(`window.before.every((node) => !node.isConnected) && ${done}`, `${name}: the page made again`);
    const now = await run(`${JSON.stringify(at.map(([selector]) => selector))}.map((selector) => { const node = document.querySelector(selector); return [Math.round(node.scrollTop), Math.round(node.scrollLeft)]; })`);
    check(`${name}: it is where it was`, JSON.stringify(now) === JSON.stringify(set), JSON.stringify({ set, now }));
  };
  const RENAMED = `document.querySelector('.task[data-task="todo-20"]')?.dataset.title === 'Renamed while it is read'`;
  const RENAME = "window.renamed = 'Renamed while it is read'; loadBoard(true)";
  try {
    // Narrow enough that the five columns don't fit side by side, and still a desktop.
    await cdp("Emulation.setDeviceMetricsOverride", { width: 1000, height: 700, deviceScaleFactor: 1, mobile: false });
    await openDemo();
    await fill();
    const shop = await projectId("Storefront");
    await run(`chooseBoardProjectQuietly(${JSON.stringify(shop)}); navigate('board'); true`);
    await ready(shop);
    await sleep(400);
    const columns = [['.lane[data-lane="todo"] > .lane-cards', 300, 0], ['.lane[data-lane="done"] > .lane-cards', 120, 0], ["#board", 0, 150]];
    await stays("the Board drawn again", columns, "paintMain(false)");
    await stays("the Board after a card changed", columns, RENAME, RENAMED);
    await shot("board-scrolled");

    const looks = await run(`(() => {
      const held = state.activity;
      const at = (text, seq, kind = "reading") => {
        state.activity = [{ source: "run", card_id: "card-board", working: true, steps: [{ text, at: 0, seq, count: seq, kind }] }];
        paint();
        paintLive();
        return JSON.stringify(boardLook());
      };
      try {
        const first = at("Reading src/cart.ts", 6);
        const tile = document.querySelector('.task-status[data-live="run-card-board"]');
        const next = at("Reading src/price.ts", 7);
        const stable = tile?.isConnected && tile.textContent === "Reading a file…" && tile.dataset.tip === "Reading src/price.ts";
        return { stable, same: first === next, other: next !== at("Running npm test", 8, "testing") };
      } finally { state.activity = held; paint(); paintLive(); }
    })()`);
    check("a repeat updates the Board tooltip in place and only a different action changes its signature",
      looks.stable && looks.same && looks.other, JSON.stringify(looks));

    const other = await projectId("Mobile App");
    await run(`chooseBoardProject(${JSON.stringify(other)}); true`);
    await ready(other);
    check("another project's board starts at its top", (await run("[...document.querySelectorAll('.lane-cards, #board')].every((node) => !node.scrollTop && !node.scrollLeft)")) === true);

    // More rooms than the window holds.
    await run(`window.fixture = {
      rooms: (list) => [...list, ...Array.from({ length: 30 }, (_, index) => ({ ...list[0], id: "room-" + index, name: "Room " + (index + 1), last_post_at: 1 }))],
      room: (detail, id) => detail ?? { ...rooms.list.find((room) => room.id === id), posts: [], asks: [], members: [], reach: [] },
    }; navigate('rooms'); true`);
    await until("document.querySelectorAll('#room-list .room-item').length > 30 && !rooms.asking", "the long list of rooms");
    await stays("the list of rooms", [["#room-list", 200, 0]], "paintMain(false)");

    await cdp("Emulation.setDeviceMetricsOverride", { width: 360, height: 780, deviceScaleFactor: 3, mobile: true });
    await reloadDemo();
    await until("state.phone === true", "a phone");
    await fill();
    await run(`chooseBoardProjectQuietly(${JSON.stringify(shop)}); navigate('board'); true`);
    await ready(shop);
    await sleep(400);
    await stays("on a phone, the Board after a card changed", [[".board-page", 800, 0]], RENAME, RENAMED);
    await shot("board-scrolled-phone");
    await run("window.fixture = null; navigate('rooms'); loadRooms(true).then(() => openRoomPage(rooms.list.find((room) => room.name === 'Launch').id)); true");
    await until("Boolean(document.getElementById('room-members'))", "the room on a phone");
    await sleep(400);
    await stays("on a phone, a room's members", [["#room-members", 0, 60]], "paintMain(false)");
  } finally {
    await run("window.fixture = null; true").catch(() => {});
    await cdp("Page.removeScriptToEvaluateOnNewDocument", { identifier: fixture.result.identifier });
    await cdp("Emulation.clearDeviceMetricsOverride", {});
  }
};

/**
 * Scheduled: every project's cards on a schedule in the order they run, each row its next run, title, repeat and
 * project. A card's sheet sets its times, and Schedule is the user's press: Pause keeps the times until Resume, Run
 * now starts a run, Move to puts it back on the board, and a change the user did not press waits for Schedule again,
 * counted beside Scheduled. Briefed board cards and plans offer Schedule too, a plan's at the times its agent proposed.
 */
checks.scheduled = async () => {
  const fixture = await cdp("Page.addScriptToEvaluateOnNewDocument", { source: FIXTURE });
  try {
    await openDemo();
    await run("navigate('scheduled'); true");
    await until("document.querySelectorAll('#scheduled-list .scheduled-row').length === 2", "the scheduled cards");
    const rows = () => run(`[...document.querySelectorAll('#scheduled-list .scheduled-row')].map((row) => ({
      id: row.dataset.task, title: row.dataset.title, state: row.dataset.state, schedule: Boolean(row.querySelector('button[data-action="schedule"]')),
      cells: [...row.children].filter((cell) => cell.offsetParent !== null).map((cell) => cell.textContent),
    }))`);
    const badge = () => run("document.querySelector('#nav-scheduled .badge')?.textContent ?? null");
    let listed = await rows();
    check("Scheduled lists the cards on a schedule, the next to run first and the paused one after", listed.map((row) => row.title).join() === "Morning sales summary,Check for broken links", JSON.stringify(listed));
    check("a row is its next run, its title, how it repeats and its project", /^(Today|Tomorrow|\w{3}) \d\d:\d\d$/.test(listed[0].cells[0]) && JSON.stringify(listed[0].cells.slice(1)) === JSON.stringify(["Morning sales summary", "Weekdays", "Storefront"]), JSON.stringify(listed[0]));
    check("the paused card says Paused", listed[1].state === "paused" && listed[1].cells[0] === "Paused" && listed[1].cells[2] === "Every 6 hours", JSON.stringify(listed[1]));
    const offline = await run("({ said: document.getElementById('scheduled-offline')?.textContent ?? null, off: state.machines.filter((machine) => !machine.online).map((machine) => machine.name) })");
    check("a machine that is off says so above the list", offline.off.length === 1 && offline.said === `${offline.off[0]} is offline`, JSON.stringify(offline));
    check("with nothing waiting for Schedule, Scheduled has no count", (await badge()) === null);
    await sleep(500);
    await shot("scheduled");
    const summary = listed[0].id;
    const shop = await run("state.projects.find((project) => project.name === 'Storefront').id");
    const held = (id) => run(`state.scheduled.find((task) => task.id === ${JSON.stringify(id)}) ?? null`);
    const sheetOf = async (id) => {
      await run(`document.querySelector('.scheduled-row[data-task="${id}"]').click(); true`);
      await until(`document.getElementById('task-sheet')?.dataset.task === ${JSON.stringify(id)}`, "the card's sheet");
    };
    const sheetLook = () => run(`({
      repeat: document.querySelector('#schedule-editor .segmented button.active')?.textContent ?? null,
      time: document.getElementById('schedule-time')?.value ?? null,
      next: document.getElementById('task-next')?.textContent ?? null,
      buttons: [...document.querySelectorAll('#task-sheet .sheet-actions .btn')].map((button) => button.textContent),
      primary: document.querySelector('#task-sheet .sheet-actions .btn.primary')?.textContent ?? null,
    })`);

    // Its sheet: its times, when it runs next, and Pause and Run now. A changed time needs Schedule.
    await sheetOf(summary);
    let look = await sheetLook();
    check("a scheduled card's sheet shows its times and next run, with Pause and Run now", look.repeat === "Weekdays" && look.time === "07:30" && look.next === listed[0].cells[0] && look.buttons.join() === "Pause,Run now" && look.primary === null, JSON.stringify(look));
    await shot("scheduled-sheet");
    await run("(() => { const time = document.getElementById('schedule-time'); time.value = '07:00'; time.dispatchEvent(new Event('change')); return true; })()");
    await until("Boolean(document.getElementById('task-schedule-it'))", "Schedule after the change");
    look = await sheetLook();
    check("a changed time shows Schedule, the blue button, and no Pause or Run now", look.primary === "Schedule" && !look.buttons.includes("Pause") && !look.buttons.includes("Run now") && look.time === "07:00", JSON.stringify(look));
    await run("document.getElementById('task-schedule-it').click(); true");
    await until(`(() => { const task = state.scheduled.find((one) => one.id === ${JSON.stringify(summary)}); return task?.schedule.at === '07:00' && task.approved; })()`, "the new time on its schedule");
    await until("!document.getElementById('task-schedule-it') && Boolean(document.getElementById('task-pause'))", "Pause again");
    check("Schedule signs the new time and the card runs at it", (await held(summary)).schedule.zone !== "" && (await sheetLook()).next?.endsWith("07:00"), JSON.stringify(await held(summary)));

    // Pause keeps the times, and Resume is a Schedule press.
    await run("document.getElementById('task-pause').click(); true");
    await until(`document.querySelector('.scheduled-row[data-task="${summary}"]')?.dataset.state === 'paused' && Boolean(document.getElementById('task-schedule-it'))`, "the card paused");
    look = await sheetLook();
    check("Pause stops it, keeps its times and offers Resume, not Run now", look.primary === "Resume" && !look.buttons.includes("Run now") && look.time === "07:00" && (await held(summary)).paused, JSON.stringify(look));
    check("a paused card is not counted as waiting", (await badge()) === null);
    await run("document.getElementById('task-schedule-it').click(); true");
    await until(`document.querySelector('.scheduled-row[data-task="${summary}"]')?.dataset.state === 'scheduled'`, "the card running again");
    check("Resume puts it back on its schedule", (await held(summary)).approved && !(await held(summary)).paused);
    await run("closeSheet(); true");
    await sleep(400);

    // A change the user did not press, as an agent's board_update makes, waits for Schedule, counted beside Scheduled.
    await run(`api("POST", "/v1/projects/${shop}/tasks/${summary}", { schedule: { repeat: "days", days: ["mon", "tue", "wed", "thu", "fri"], at: "06:45", zone: "Europe/Amsterdam" } }).then(() => loadScheduled(true)); true`);
    await until(`document.querySelector('.scheduled-row[data-task="${summary}"]')?.dataset.state === 'waiting'`, "the card waiting for Schedule");
    listed = await rows();
    check("a change not pressed shows Schedule in its row, in place of its next run", listed.find((row) => row.id === summary).schedule, JSON.stringify(listed));
    check("and Scheduled counts it", (await badge()) === "1", String(await badge()));
    await shot("scheduled-waiting");
    await run(`document.querySelector('.scheduled-row[data-task="${summary}"] button[data-action="schedule"]').click(); true`);
    await until(`document.querySelector('.scheduled-row[data-task="${summary}"]')?.dataset.state === 'scheduled'`, "the card on its schedule again");
    await until("document.querySelector('#nav-scheduled .badge') === null", "the count gone");
    check("the row's Schedule signs the proposed times", (await held(summary)).schedule.at === "06:45", JSON.stringify(await held(summary)));

    // Run now starts a run: a copy of a repeating card in In progress, and the card keeps its next time.
    await sheetOf(summary);
    const before = (await held(summary)).next_at;
    await run("document.getElementById('task-run-now').click(); true");
    await until(`api("GET", "/v1/projects/${shop}/tasks").then((tasks) => window.ran = tasks.find((task) => task.schedule_of === ${JSON.stringify(summary)}) ?? null), Boolean(window.ran)`, "the run's copy");
    const ran = await run("window.ran");
    check("Run now starts a copy in In progress, and the card keeps its next time", ran.lane === "in_progress" && Boolean(ran.card_id) && (await held(summary)).next_at === before, JSON.stringify({ ran, before, after: await held(summary) }));
    await run("closeSheet(); true");
    await sleep(400);

    // Move to puts it back on the board, and Delete takes it away, asking first.
    const links = listed.find((row) => row.title === "Check for broken links").id;
    await sheetOf(links);
    check("a scheduled card moves to Ideas, To do or Next, not Done", (await run("(() => { document.getElementById('task-move').click(); return [...document.querySelectorAll('.menu .menu-item')].map((item) => item.textContent); })()")).join() === "Ideas,To do,Next");
    await run("[...document.querySelectorAll('.menu .menu-item')].find((item) => item.textContent === 'To do').click(); true");
    await until(`!document.querySelector('.scheduled-row[data-task="${links}"]')`, "the card off the page");
    const moved = await run(`api("GET", "/v1/projects/${await run("state.projects.find((project) => project.name === 'Marketing Site').id")}/tasks").then((tasks) => tasks.find((task) => task.id === ${JSON.stringify(links)}))`);
    check("Move to puts it back on the board with its times kept, off its schedule", moved.lane === "todo" && moved.schedule?.hours === 6 && !moved.approved, JSON.stringify(moved));
    await run("closeSheet(); true");
    await sleep(400);
    await sheetOf(summary);
    await run("document.getElementById('task-delete').click(); true");
    await until("Boolean(document.getElementById('confirm-delete-task'))", "Delete card");
    await run("document.getElementById('confirm-delete-task').click(); true");
    await until(`!document.querySelector('.scheduled-row[data-task="${summary}"]')`, "the card deleted");
    await until("Boolean(document.getElementById('no-scheduled'))", "Nothing scheduled");
    check("Delete takes it off the page, which then says Nothing scheduled", (await run("document.getElementById('no-scheduled').textContent")) === "Nothing scheduled");

    // A briefed board card gets Schedule: its times start at tomorrow 09:00, once, and the press puts it on the page.
    await run(`chooseBoardProjectQuietly(${JSON.stringify(shop)}); navigate('board'); true`);
    await until("(board.tasks ?? []).some((task) => task.title === 'Free shipping banner')", "the board's cards");
    const banner = await run("board.tasks.find((task) => task.title === 'Free shipping banner').id");
    await run(`openTask(board.tasks.find((task) => task.id === ${JSON.stringify(banner)})); true`);
    await until(`document.getElementById('task-sheet')?.dataset.task === ${JSON.stringify(banner)} && Boolean(document.getElementById('task-schedule-open'))`, "the card's Schedule");
    await run("document.getElementById('task-schedule-open').click(); true");
    await until("Boolean(document.getElementById('schedule-editor')) && Boolean(document.getElementById('task-schedule-it'))", "its times");
    look = await sheetLook();
    check("Schedule on a board card opens its times at tomorrow 09:00, once", look.repeat === "Once" && look.time === "09:00" && look.primary === "Schedule", JSON.stringify(look));
    await sleep(500);
    await shot("scheduled-board-card");
    await run("document.querySelector('#schedule-editor .segmented button:nth-child(3)').click(); true");
    await until("document.querySelector('#schedule-editor .segmented button.active')?.textContent === 'Weekdays'", "Weekdays");
    await run("document.getElementById('task-schedule-it').click(); true");
    await until(`(state.scheduled ?? []).some((task) => task.id === ${JSON.stringify(banner)} && task.approved)`, "the card on its schedule");
    await run("closeSheet(); true");
    await sleep(400);
    const onPage = await held(banner);
    check("the press takes it off the board and onto Scheduled, weekdays at 09:00", onPage.schedule.days.length === 5 && onPage.schedule.at === "09:00" && (await run(`!document.querySelector('.task[data-task="${banner}"]')`)), JSON.stringify(onPage));

    // A plan offers Schedule; one whose agent proposed times makes it the blue button and runs at them.
    const coupon = await run("state.cards.find((card) => card.ask?.kind === 'plan' && card.title === 'Clearer message when a coupon has expired').id");
    await run(`openCard(${JSON.stringify(coupon)}); true`);
    await until("Boolean(document.querySelector('.detail #schedule-plan'))", "the plan's Schedule");
    check("a plan offers Schedule beside Later and Proceed, Proceed blue", (await run("[...document.querySelectorAll('.detail #later-plan, .detail #schedule-plan, .detail #proceed')].map((button) => button.textContent + (button.classList.contains('primary') ? '*' : '')).join()")) === "Later,Schedule,Proceed*");
    await run("document.querySelector('.detail #schedule-plan').click(); true");
    await until("Boolean(document.getElementById('plan-schedule-sheet'))", "the plan's times");
    check("with no times proposed, Schedule asks for them first", (await run("document.querySelector('#plan-schedule-sheet #schedule-editor .segmented button.active')?.textContent")) === "Once");
    await sleep(500);
    await shot("scheduled-plan-times");
    await run("closeSheet(); true");
    await sleep(400);
    await run(`(() => {
      const proposed = (card) => card.id === ${JSON.stringify(coupon)} && card.ask?.kind === 'plan' ? { ...card, plan_schedule: { repeat: 'days', days: ['mon'], at: '08:00', zone: 'Europe/Amsterdam' } } : card;
      window.fixture = { cards: (cards) => cards.map(proposed), card: (detail) => ({ ...detail, card: proposed(detail.card) }) };
      loadAll().then(() => openCard(${JSON.stringify(coupon)}));
      return true;
    })()`);
    await until("Boolean(document.querySelector('.detail #schedule-plan.primary'))", "the proposed times");
    check("with times proposed, Schedule is the blue button and says them", (await run("document.querySelector('.detail #schedule-plan').dataset.tip + '|' + document.querySelector('.detail #proceed').classList.contains('primary')")) === "Mon 08:00|false");
    const plannedTitle = await run("planTitle(state.detail.card.ask.plan, state.detail.card.title)");
    await run("document.querySelector('.detail #schedule-plan').click(); true");
    await until(`(state.scheduled ?? []).some((task) => task.title === ${JSON.stringify(plannedTitle)} && task.approved)`, "the plan on its schedule", 10000);
    const planned = await run(`state.scheduled.find((task) => task.title === ${JSON.stringify(plannedTitle)})`);
    check("the plan becomes a card on its proposed times", planned.schedule.at === "08:00" && planned.schedule.days.join() === "mon" && planned.brief.startsWith(`# ${plannedTitle}`) && !/schedule:/i.test(planned.brief), JSON.stringify(planned));
    await until("state.detail?.messages.some((message) => message.text.startsWith('I scheduled this plan')) ?? false", "its agent told not to carry it out now");
    check("and its agent is told not to carry it out now", true);
    await run("window.fixture = null; closeCard(); true");

    // On a phone each row is its title and next run, then how it repeats and its project.
    await cdp("Emulation.setDeviceMetricsOverride", { width: 411, height: 923, deviceScaleFactor: 2.625, mobile: true });
    await reloadDemo();
    await until("state.phone === true", "a phone");
    await run("navigate('scheduled'); true");
    await until("document.querySelectorAll('#scheduled-list .scheduled-row').length === 2", "the scheduled cards on a phone");
    await sleep(400);
    const phoneRow = await run(`(() => { const row = document.querySelector('.scheduled-row'); const box = (name) => row.querySelector('.' + name).getBoundingClientRect(); return { titleLeft: box('title').left < box('next').left, sameLine: Math.abs(box('title').top - box('next').top) < 8, below: box('repeat').top > box('title').top, project: row.querySelector('.project').offsetParent !== null, fits: row.getBoundingClientRect().right <= innerWidth }; })()`);
    check("on a phone a row is its title and next run, then its repeat and project, within the screen", phoneRow.titleLeft && phoneRow.sameLine && phoneRow.below && phoneRow.project && phoneRow.fits, JSON.stringify(phoneRow));
    await shot("phone-scheduled");
    await run(`document.querySelector('.scheduled-row').click(); true`);
    await until("Boolean(document.getElementById('schedule-editor'))", "the card's times on a phone");
    await sleep(500);
    const phoneEditor = await run(`(() => {
      const editor = document.getElementById('schedule-editor').getBoundingClientRect();
      const sheet = document.getElementById('task-sheet').getBoundingClientRect();
      const cut = [...document.querySelectorAll('#task-sheet .sheet-actions button, #task-sheet .sheet-actions .truncate')].filter((node) => node.scrollWidth > node.clientWidth + 1).map((node) => node.id || node.textContent);
      return { fills: editor.left >= sheet.left && Math.abs(editor.width - sheet.width) < 2, cut };
    })()`);
    check("on a phone the times fill the sheet, and no button's word is cut", phoneEditor.fills && phoneEditor.cut.length === 0, JSON.stringify(phoneEditor));
    await shot("phone-scheduled-sheet");
  } finally {
    await run("window.fixture = null; true").catch(() => {});
    await cdp("Page.removeScriptToEvaluateOnNewDocument", { identifier: fixture.result.identifier });
    await cdp("Emulation.clearDeviceMetricsOverride", {});
  }
};

/** Each machine's row in the sidebar: green with a badge while online, grey with its dot while off, and collapsible. */
/**
 * A desktop's Home: each card is its agent's mark, its name, how it stands, what it is about and its decision in words,
 * with two more buttons: its voice, blue while muted, and settings, which opens its sheet as a right click does. A conversation opened from
 * Home slides in as a panel, with Home alive beside it.
 */
const reduceHomeMotion = (reduce) => cdp("Emulation.setEmulatedMedia", {
  features: reduce ? [{ name: "prefers-reduced-motion", value: "reduce" }] : [],
});

// Independent screen measurements, including the SVG's translation and any scrolling.
function dialGeometry() {
  const button = document.querySelector("#dock-orb");
  const box = button.getBoundingClientRect();
  const group = document.querySelector(".lights .orb-guides");
  if (!group || document.querySelectorAll(".orb-guides").length !== 1) return false;
  const rings = [...group.querySelectorAll("circle")];
  const center = new DOMPoint().matrixTransform(group.getScreenCTM());
  const close = (x, y) => Math.abs(x - y) <= 1;
  return group.parentNode.firstElementChild === group && group.getAttribute("aria-hidden") === "true"
    && getComputedStyle(group).pointerEvents === "none" && close(center.x, box.left + box.width / 2)
    && close(center.y, box.top + box.height / 2) && rings.length === 4
    && rings.every((circle, i) => close(circle.r.baseVal.value, box.width * [.76, .48, .53, .58][i])
      && circle.getAttribute("stroke-dasharray") === (i === 2 ? "1 7" : null))
    && group.querySelectorAll("radialGradient stop").length === 2
    && getComputedStyle(group.querySelector("stop:last-child")).stopOpacity === "0";
}

checks.desktop = async () => {
  await openDemo();
  await sleep(1500);
  const plan = await run("state.cards.find((card) => card.ask?.kind === 'plan' && card.title === 'Clearer message when a coupon has expired')");
  // Its agent's tile: Storefront has several agents, each with a tile of its own.
  const cardOf = (id) => `document.querySelector('.hub .project-card[data-card="${id}"]')`;
  const face = await run(`(() => {
    const card = ${cardOf(plan.id)};
    return {
      icons: [...card.querySelectorAll('svg')].map((icon) => icon.closest('button')?.dataset.action ?? icon.className.baseVal),
      line: card.querySelector('.card-words').textContent,
      acts: [...card.querySelectorAll('.card-acts button')].map((button) => button.textContent),
      answers: [...card.querySelectorAll('.card-answers button')].map((button) => button.textContent),
      status: card.querySelector('.card-head .status-text')?.textContent ?? null,
    };
  })()`);
  check("a card's only icons are its agent's mark, its voice and settings; it says what its plan is, and offers Details, then Later, Schedule and Proceed", face.icons.join() === "harness,mute,settings" && face.line.startsWith("The cart says why a coupon was refused") && face.acts.join() === "Details,Later,Schedule,Proceed" && face.answers.join() === "Later,Schedule,Proceed" && face.status?.startsWith("Waiting for you"), JSON.stringify(face));
  const question = await run(`(() => { const card = document.querySelector('.hub .project-card .card-acts.options')?.closest('.project-card'); return card ? { line: card.querySelector('.card-words').textContent, options: [...card.querySelectorAll('.card-answers button')].map((button) => button.textContent) } : null; })()`);
  check("a short question's answers are buttons on its card, under the question", question?.options.length >= 2 && question.line.endsWith("?"), JSON.stringify(question));
  await shot("desktop-home");

  // One orb: large in Home's middle with every card's line running into it, small at the start of the bar on every other screen.
  const orbAt = () => run(`(() => { const dock = document.getElementById('voice-dock'); const box = document.getElementById('dock-orb').getBoundingClientRect();
    return { guides: document.querySelectorAll('.orb-guides').length, workers: orbs.dock.orb.workers, framed: (${dialGeometry})(),
      bounds: [box.left, box.top, box.width, box.height], name: orbs.dock.button.getAttribute("aria-label"),
      home: Boolean(dock.closest('.hub .presence')), bar: dock.parentElement?.id === 'talk-bar', large: dock.classList.contains('large'), size: Math.round(box.width),
      lines: document.querySelectorAll('.lights .line').length, cards: document.querySelectorAll('.hub .project-card[data-agent]').length, orbs: document.querySelectorAll('.orb-button').length }; })()`);
  const onHome = await orbAt();
  check("on Home the one orb is large in the middle, and every card's line runs into it", onHome.home && onHome.large && onHome.size >= 200 && onHome.orbs === 1
    && onHome.cards > 0 && onHome.lines === onHome.cards, JSON.stringify(onHome));
  await reduceHomeMotion(true);
  try {
    await sleep(120);
    const counts = await run(`(async () => {
      const side = document.querySelector(".hub .side .agents");
      const original = [...document.querySelectorAll(".hub .project-card[data-agent][data-busy]")];
      original.forEach(node => node.removeAttribute("data-busy"));
      const cards = [];
      const results = [];
      try {
        for (let i = 0; i < 15; i++) {
          const card = document.createElement("section");
          card.className = "agent project-card" + (i === 14 ? " offline" : "");
          card.dataset.agent = "Robin-" + i;
          card.style.minHeight = "100px";
          side.append(card);
          cards.push(card);
        }
        for (const count of [0, 4, 14]) {
          cards.forEach((node, i) => node.toggleAttribute("data-busy", i < count || i === 14));
          repaintOrb();
          await new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve)));
          results.push([orbs.dock.orb.workers, orbs.dock.orb.lit, document.querySelectorAll(".line.working").length]);
        }
      } finally {
        cards.forEach(node => node.remove());
        original.forEach(node => node.dataset.busy = "");
        repaintOrb();
      }
      return results;
    })()`);
    check("all online workers count even offscreen and the dial stops at twelve", JSON.stringify(counts) === "[[0,0,0],[4,4,4],[14,12,14]]", JSON.stringify(counts));
  } finally {
    await reduceHomeMotion(false);
  }
  check("the dial remains framed without any routes", await run(`(() => {
    const cards = [...document.querySelectorAll(".hub .project-card[data-agent]")].map(node => [node, node.dataset.agent]);
    try {
      for (const [node] of cards) delete node.dataset.agent;
      layoutLights();
      return lights.lines.size === 0 && (${dialGeometry})();
    } finally {
      for (const [node, id] of cards) node.dataset.agent = id;
      layoutLights();
    }
  })()`));
  const [hoverX, hoverY] = await middleOf("#dock-orb");
  await cdp("Input.dispatchMouseEvent", { type: "mouseMoved", x: hoverX, y: hoverY });
  await sleep(240);
  const hover = await orbAt();
  check("the dial is centred and hover keeps the named voice button in place", onHome.framed && hover.framed && hover.name
    && hover.name === onHome.name && hover.bounds.join() === onHome.bounds.join()
    && await run("orbs.dock.button.focus(); document.activeElement === orbs.dock.button"), JSON.stringify(hover));
  // How far the names in the bar are from the orb's edge, over its whole way there and once it stands.
  const apart = await run(`(async () => {
    const seen = [];
    navigate('board');
    for (const since = performance.now(); performance.now() - since < 700; await new Promise(requestAnimationFrame)) {
      seen.push(document.getElementById('targets').getBoundingClientRect().left - document.getElementById('dock-orb').getBoundingClientRect().right);
    }
    return { least: Math.min(...seen), most: Math.max(...seen), stands: seen.at(-1), frames: seen.length };
  })()`);
  check("the names in the bar are as clear of the orb on its way there as when it stands", apart.stands >= 9 && apart.most - apart.least <= 1, JSON.stringify(apart));
  const onBoard = await orbAt();
  check("on the Board it is small at the start of the bar", onBoard.bar && !onBoard.large && onBoard.size === 52 && !onBoard.guides && !onBoard.workers && onBoard.orbs === 1, JSON.stringify(onBoard));
  await run("navigate('home'); true");
  await sleep(1200);
  check("back on Home it is large in the middle again", (await orbAt()).framed);
  const lines = await run(`(() => {
    const badge = document.querySelector('#targets .target'), name = badge.textContent;
    const look = () => ({ lines: Math.round(badge.clientHeight / parseFloat(getComputedStyle(badge).lineHeight)), cut: badge.scrollWidth > badge.clientWidth, whole: badge.dataset.whole === name });
    const own = look();
    badge.textContent = "Robin ".repeat(12);
    const long = look();
    badge.textContent = name;
    return { name, own, long };
  })()`);
  check("the name under it is whole on one line, and only one longer than its room is cut", lines.own.lines === 1 && !lines.own.cut && lines.own.whole && lines.long.lines === 1 && lines.long.cut, JSON.stringify(lines));
  const tops = await run(`({ card: document.querySelector('.side.right .project-card').getBoundingClientRect().top, buttons: document.querySelector('.titlestrip .win-controls').getBoundingClientRect().bottom })`);
  // A lit card's frame reaches 6 px past the card.
  check("the right column starts below the window's own buttons, a lit card's frame too", tops.card - 6 >= tops.buttons, JSON.stringify(tops));

  // Each agent's own small orb takes its voice while it speaks, and lets it go after.
  const speaks = await run(`(() => {
    const card = state.cards.find((one) => one.id === ${JSON.stringify(plan.id)});
    speech.said = { cardId: card.id, projectId: card.project_id, name: agentLabel(card) };
    speech.lines = 1;
    repaintOrb();
    const speaking = [...document.querySelectorAll('.mini-orb[data-mood="speaking"]')].map((orb) => orb.dataset.orbCard);
    speech.said = null;
    speech.lines = 0;
    repaintOrb();
    return { speaking, after: document.querySelectorAll('.mini-orb[data-mood="speaking"]').length, card: card.id };
  })()`);
  check("an agent's small orbs speak while its voice plays, on its card and in the side menu, and stop after",
    speaks.speaking.length === 2 && speaks.speaking.every((id) => id === speaks.card) && speaks.after === 0, JSON.stringify(speaks));

  // One agent is picked and another one speaks: the orb stays with the first, and the other is named away from it.
  const heardOf = await run(`(() => {
    const node = [...document.querySelectorAll('.hub .project-card[data-card]:not(.offline)')].find((one) => openCardOf(one.dataset.card) && one.dataset.projectId !== ${JSON.stringify(plan.project_id)});
    const card = openCardOf(node.dataset.card);
    selectProject(${JSON.stringify(plan.id)});
    speech.said = { cardId: card.id, projectId: card.project_id, name: agentLabel(card, true) };
    speech.lines = 1;
    repaintOrb();
    return { id: card.id, name: agentName(card), picked: agentName(${JSON.stringify(plan.id)}) };
  })()`);
  const voices = () => run(`(() => {
    const dock = document.getElementById('voice-dock'), line = document.getElementById('speaker');
    const shown = (node) => Boolean(node?.getClientRects().length);
    return { names: [...dock.querySelectorAll('.target')].map((badge) => badge.textContent).join(), dock: dock.textContent, state: orbs.dock.button.dataset.state,
      skip: shown(document.getElementById('dock-skip')), line: shown(line) ? line.innerText : null, apart: Boolean(line) && !dock.contains(line),
      lit: [...document.querySelectorAll('.hub .project-card.speaking')].map((one) => one.dataset.card).join() };
  })()`);
  const stands = (seen) => seen.names === heardOf.picked && !seen.dock.includes(heardOf.name) && seen.state !== "speaking" && !seen.skip
    && seen.apart && Boolean(seen.line?.includes(`Answer ${heardOf.name}`)) && seen.line.includes("Skip");
  await sleep(700);
  const otherOnHome = await voices();
  await shot("desktop-speaker-home");
  await run("navigate('board'); true");
  await sleep(700);
  const otherOnBoard = await voices();
  await shot("desktop-speaker-board");
  check("another agent's voice leaves the orb with the agent picked, and is named at the top of the window, on Home and on the Board",
    stands(otherOnHome) && stands(otherOnBoard), JSON.stringify({ heardOf, otherOnHome, otherOnBoard }));
  check("on Home its card is lit", otherOnHome.lit === heardOf.id, JSON.stringify(otherOnHome));
  const [answerX, answerY] = await middleOf("#speaker-answer");
  for (const type of ["mousePressed", "mouseReleased"]) await cdp("Input.dispatchMouseEvent", { type, x: answerX, y: answerY, button: "left", clickCount: 1 });
  await sleep(300);
  const answered = await voices();
  check("a press on Answer puts its name at the orb, which speaks then, and nothing at the top", answered.names === heardOf.name && answered.state === "speaking" && answered.skip && answered.line === null, JSON.stringify(answered));
  await run(`speech.said = null; speech.lines = 0; selectProject(${JSON.stringify(plan.id)}); navigate('home'); true`);
  await sleep(1200);

  // A right click opens the project's sheet, with its voice and auto-approve.
  await run(`${cardOf(plan.id)}.dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, cancelable: true })); true`);
  await until("Boolean(document.getElementById('card-facts'))", "the project's sheet");
  const sheet = await run("({ voice: Boolean(document.getElementById('card-voice')), auto: Boolean(document.getElementById('card-auto')), away: Boolean(document.getElementById('card-put-away')), board: Boolean(document.getElementById('card-board')) })");
  check("a right click opens its sheet, with voice, auto-approve and Board, and no Put away", sheet.voice && sheet.auto && !sheet.away && sheet.board, JSON.stringify(sheet));
  await run("closeSheet(); true");
  await sleep(300);
  // Settings opens the same sheet.
  await run(`${cardOf(plan.id)}.querySelector('[data-action="settings"]').click(); true`);
  await until("Boolean(document.getElementById('card-facts'))", "the project's sheet from settings");
  check("its settings button opens the same sheet", await run("Boolean(document.getElementById('card-voice') && document.getElementById('card-board'))"));
  await run("closeSheet(); true");
  await sleep(300);
  // The voice button mutes it here, and shows it: blue, with a crossed speaker. The sheet's switch says the same.
  const voiceOf = () => run(`(() => { const button = ${cardOf(plan.id)}.querySelector('[data-action="mute"]'); return { pressed: button.getAttribute('aria-pressed'), on: button.classList.contains('on'), tip: button.dataset.tip, muted: isMuted(${JSON.stringify(plan.project_id)}, ${JSON.stringify(plan.id)}) }; })()`);
  const heard = await voiceOf();
  await run(`${cardOf(plan.id)}.querySelector('[data-action="mute"]').click(); true`);
  const muted = await voiceOf();
  await shot("desktop-muted");
  await run(`${cardOf(plan.id)}.dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, cancelable: true })); true`);
  await until("Boolean(document.getElementById('card-voice'))", "the voice switch");
  const switched = await run("document.getElementById('card-voice').getAttribute('aria-checked')");
  await run("document.getElementById('card-voice').click(); closeSheet(); true");
  const again = await voiceOf();
  check("the voice button mutes the agent and shows it, and the sheet's switch agrees both ways",
    heard.pressed === "false" && !heard.muted && muted.pressed === "true" && muted.on && muted.muted && muted.tip.startsWith("Unmute") && switched === "false" && again.pressed === "false" && !again.muted,
    JSON.stringify({ heard, muted, switched, again }));
  await sleep(300);

  // The conversation slides in beside Home: Home's orb and cards stay, the bar talks to the conversation, and blue rings the agent.
  await run(`document.querySelectorAll('.hub .project-card')[1].click(); true`);
  await run(`${cardOf(plan.id)}.querySelector('[data-action="open"]').click(); true`);
  await until(`state.detail?.card.id === ${JSON.stringify(plan.id)} && !state.detail.shown && Boolean(document.getElementById('panel')) && Boolean(document.querySelector('#talk-bar #message'))`, "the conversation in the panel");
  await sleep(600);
  const beside = await run(`(() => {
    const panel = document.getElementById('panel').getBoundingClientRect();
    const orb = document.getElementById('dock-orb')?.getBoundingClientRect();
    return { panelLeft: Math.round(panel.left), width: innerWidth, orb: orb ? Math.round(orb.right) : null, dock: getComputedStyle(document.getElementById('talk-bar')).display,
      large: document.getElementById('voice-dock')?.classList.contains('large'), to: document.getElementById('targets')?.textContent ?? null,
      picked: [...document.querySelectorAll('.hub .project-card.picked')].map((card) => card.dataset.card), stage: document.querySelectorAll('.orb-button').length,
      back: document.getElementById('back')?.textContent.trim(), name: agentName(${JSON.stringify(plan.id)}) };
  })()`);
  check("the conversation is a panel on the right, with Home's large orb beside it", beside.panelLeft > beside.width * 0.5 && beside.orb !== null && beside.orb <= beside.panelLeft && beside.stage === 1 && beside.large, JSON.stringify(beside));
  check("the bar talks to the conversation, blue rings its agent, and the panel closes with Close", beside.dock !== "none" && beside.to === `To${beside.name}` && beside.picked.join() === plan.id && beside.back === "Close", JSON.stringify(beside));
  await shot("desktop-panel");

  // Proceed in the panel clears the card's Proceed on Home too.
  await run("document.querySelector('#panel #proceed').click(); true");
  await until(`(state.detail?.card.ask ?? null) === null`, "the plan proceeded in the panel");
  await sleep(300);
  const after = await run(`[...${cardOf(plan.id)}.querySelectorAll('.card-acts [data-action="proceed"]')].length`);
  check("Proceed in the panel takes the card's Proceed away", after === 0, String(after));

  // Escape closes it while the box is empty, and Close does too.
  await run("document.getElementById('message').focus(); document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true })); true");
  await until("!state.openCard && !document.getElementById('panel')", "the panel closed by Escape");
  check("Escape closes the panel with the box empty, and Home has its box back", (await run("getComputedStyle(document.getElementById('talk-bar')).display")) !== "none");
  await run(`${cardOf(plan.id)}.querySelector('[data-action="open"]').click(); true`);
  await until("Boolean(document.querySelector('#panel #back'))", "the panel again");
  await run("document.querySelector('#panel #back').click(); true");
  await until("!state.openCard && !document.getElementById('panel')", "the panel closed by Close");
  check("Close closes it", true);

  // A window too narrow for both keeps the conversation as the page.
  await cdp("Emulation.setDeviceMetricsOverride", { width: 1100, height: 760, deviceScaleFactor: 1, mobile: false });
  try {
    await sleep(400);
    await run(`${cardOf(plan.id)}.querySelector('[data-action="open"]').click(); true`);
    await until(`state.detail?.card.id === ${JSON.stringify(plan.id)} && !state.detail.shown && Boolean(document.getElementById('message'))`, "the conversation in a narrow window");
    check("in a narrow window the conversation takes the page", (await run("!document.getElementById('panel') && !document.querySelector('.hub')")) === true);
    await run("closeCard(); true");
  } finally {
    await cdp("Emulation.clearDeviceMetricsOverride", {});
  }
};

/**
 * Home follows the work: an agent's card is on Home while it works, waits for the user, or has a reply not read yet.
 * The side menu lists every project under the section words, with its agents under it, each with its own small orb.
 * Clear, on a card whose agent is done, moves its conversation to History and takes the card and its entry away at
 * once. An entry pressed is whom the orb and the box talk to, blue with white words, from any screen, and something
 * said to it brings its card out onto Home at once. "+" makes another agent at once, picked; a project hidden on this
 * device waits behind one row at the end, and its agents at work stay on Home.
 */
checks.sidebar = async () => {
  await openDemo();
  await sleep(400);
  const menu = () => run(`({
    sections: [...document.querySelectorAll('.sidebar .nav-item:not(.project)')].map((item) => item.querySelector('.grow')?.textContent ?? item.textContent),
    machines: [...document.querySelectorAll('.sidebar .menu-machine')].map((label) => label.dataset.machine),
    projects: [...document.querySelectorAll('.sidebar .nav-item.project')].map((item) => item.dataset.project).sort(),
    agents: [...document.querySelectorAll('.sidebar .menu-agent[data-card]')].map((entry) => entry.dataset.card).sort(),
    orbs: [...document.querySelectorAll('.sidebar .menu-agent[data-card]')].every((entry) => entry.querySelector('.mini-orb')?.dataset.mood),
    plus: document.querySelectorAll('.sidebar .menu-plus[data-action="new-agent"]').length,
    wheels: [...document.querySelectorAll('.sidebar .nav-item.project')].every((row) => {
      const buttons = row.parentElement.querySelectorAll('.menu-settings');
      const wheel = buttons[0], plus = wheel?.nextElementSibling;
      if (buttons.length !== 1 || !plus?.matches('.menu-plus')) return false;
      const box = wheel.getBoundingClientRect(), end = plus.getBoundingClientRect();
      return wheel.matches('button[data-action="settings"]:enabled') && wheel.dataset.projectId === row.dataset.projectId
        && wheel.dataset.project === row.dataset.project && getComputedStyle(wheel).visibility === 'visible'
        && box.width > 0 && box.right === end.left && box.top === end.top;
    }),
    gear: Boolean(document.getElementById('open-settings')),
  })`);
  let now = await menu();
  const expected = await run(`({
    projects: state.projects.map((project) => project.name).sort(),
    agents: state.cards.filter((card) => card.stage !== 'history' && !card.room_id).map((card) => card.id).sort(),
    machines: machineGroups().filter((group) => group.projects.length).map((group) => group.machine.name),
  })`);
  check("the side menu is its section words, every project with its agents and its +, and the gear",
    now.sections.join() === "Home,Decisions,Board,Whiteboard,Scheduled,Rooms,Spoken,History,Files" && now.projects.join() === expected.projects.join() && now.agents.join() === expected.agents.join()
    && now.orbs && now.plus === expected.projects.length && now.gear, JSON.stringify({ now, expected }));
  check("each project has one settings wheel immediately left of its +", now.wheels, JSON.stringify(now));
  check("with projects on two machines, each machine's name is over its projects", now.machines.join() === expected.machines.join() && now.machines.length === 2, JSON.stringify(now.machines));
  await shot("sidebar-sections");
  const outcomes = await run(`['refused', 'denied'].map((what) => logRow({
    what, name: 'TEST', why: "its session was not found among the project's", at: Math.floor(Date.now() / 1000)
  }).querySelector('.log-what').textContent)`);
  const numbers = await run(`Object.fromEntries([...document.querySelectorAll('.sidebar .nav-item[id^="nav-"] .badge')].map((badge) => [badge.closest(".nav-item").id, badge.textContent]))`);
  check("Decisions has the number of all that waits, a question and a plan here, and Home has none", JSON.stringify(numbers) === JSON.stringify({ "nav-decisions": String(await run("waitingCount()")) }) && numbers["nav-decisions"] === "2", JSON.stringify(numbers));
  check("the log of secrets tells a missing session from a user's denial", outcomes.join() === "Session not found,Denied", JSON.stringify(outcomes));

  // Home shows the agents at work, waiting for the user or with a reply not read; the others are in the side menu alone.
  const home = await run(`(() => {
    const open = state.cards.filter((card) => card.stage !== 'history' && !card.room_id);
    // A card, or a row at the foot of its parent's card, is on Home.
    const shown = new Set([...document.querySelectorAll('.hub .project-card[data-card], .hub .child-row[data-card]')].map((tile) => tile.dataset.card));
    // One is there for itself, or because an agent it started is.
    const belongs = (card) => onHomeNow(card) || open.some((child) => child.spawned_by === card.id && shown.has(child.id));
    return { wrong: open.filter((card) => shown.has(card.id) !== belongs(card)).map((card) => agentLabel(card)), shown: shown.size, off: open.filter((card) => !shown.has(card.id)).map((card) => agentLabel(card)) };
  })()`);
  check("Home shows the agents at work, waiting or with a reply not read, and leaves the others to the side menu", home.wrong.length === 0 && home.shown > 0 && home.off.length > 0, JSON.stringify(home));

  // Clear, on a card whose agent is done: its card and entry go at once, and its conversation to History.
  const cleared = await run(`(() => {
    const button = document.querySelector('.hub .project-card [data-action="clear"]');
    if (!button) return null;
    const card = button.closest('.project-card');
    const id = card.dataset.projectId, conversation = button.dataset.card;
    button.click();
    return { id, conversation, name: card.dataset.project, gone: !document.querySelector('.hub .project-card[data-card="' + conversation + '"]'),
      entry: Boolean(document.querySelector('.sidebar .menu-agent[data-card="' + conversation + '"]')), listed: Boolean(projectEntry(id)) };
  })()`);
  check("Clear takes the card off Home and its agent out of the side menu at once, its project staying", cleared?.gone && !cleared.entry && cleared.listed, JSON.stringify(cleared));
  if (!cleared) return;
  await until(`state.cards.find((card) => card.id === ${JSON.stringify(cleared.conversation)})?.stage === 'history'`, "the conversation in History");
  await sleep(700);
  check("its conversation is in History, and its card stays off Home", (await run(`!document.querySelector('.hub .project-card[data-card="${cleared.conversation}"]') && Boolean(projectEntry(${JSON.stringify(cleared.id)}))`)) === true);
  const project = await run(`state.projects.find((project) => project.id === ${JSON.stringify(cleared.id)})`);
  const entry = await run(`projectEntry(${JSON.stringify(project.id)}).dataset.tip`);
  check("its row names its program and machine in its tooltip", entry.includes(project.machine_name), entry);

  const selector = `.sidebar .agent-mark[data-project-id="${project.id}"]`;
  const mark = `document.querySelector('${selector}')`;
  const before = await run(`selectedIds().join()`);
  const icon = await run(`(() => {
    const button = ${mark};
    button.scrollIntoView({ block: 'nearest' });
    const box = button.getBoundingClientRect();
    const hit = document.elementFromPoint(box.x + box.width / 2, box.y + box.height / 2);
    hit.closest('button').click();
    return { harness: button.dataset.harness, recipients: selectedIds().join(), choices: [...document.querySelectorAll('.menu .menu-item')].map((item) => item.dataset.harness) };
  })()`);
  check("the side menu's mark opens the agent menu without changing recipients", icon.harness === project.harness && icon.recipients === before && icon.choices.join() === project.offered.join(), JSON.stringify(icon));
  await shot("sidebar-agent-menu");
  const next = project.offered.find((name) => name !== project.harness);
  const switching = await run(`(() => {
    document.getElementById('agent-${next}').click();
    const button = ${mark};
    return { agent: button.dataset.harness, busy: button.disabled, picked: selectedIds().map(projectOfKey).join() };
  })()`);
  check("choosing an agent addresses the project and shows the switch in progress", switching.agent === next && switching.busy && switching.picked === project.id, JSON.stringify(switching));
  await until(`${mark}?.disabled === false && ${mark}.dataset.harness === '${next}'`, "the new agent in the side menu");
  const member = await run(`(() => {
    const project = state.projects.find((p) => p.id === '${project.id}');
    const role = project.role;
    project.role = 'plan';
    paintSidebar();
    const icon = projectEntry(project.id).nextElementSibling;
    project.role = role;
    paintSidebar();
    return { harness: icon.dataset.harness, passive: icon.matches('span.harness-mark') };
  })()`);
  check("a member sees the project's agent without an owner control", member.harness === next && member.passive, JSON.stringify(member));

  // An agent's entry pressed on another screen is whom the orb and the box talk to: blue, with white words, and the screen stays.
  await run("navigate('board'); true");
  await sleep(300);
  const agent = await run(`(() => { const entry = [...document.querySelectorAll('.sidebar .menu-agent[data-card]')].find((one) => !one.classList.contains('picked')); return { card: entry.dataset.card, name: entry.dataset.name }; })()`);
  await run(`document.querySelector('.sidebar .menu-agent[data-card="${agent.card}"]').click(); true`);
  await sleep(200);
  const look = await run(`(() => { const entry = document.querySelector('.sidebar .menu-agent[data-card="${agent.card}"]'); const style = getComputedStyle(entry);
    return { picked: entry.classList.contains('picked'), pressed: entry.getAttribute('aria-pressed'), background: style.backgroundColor, color: style.color, view: state.view,
      to: [...document.querySelectorAll('#targets .target')].map((target) => target.textContent) }; })()`);
  check("an agent pressed in the side menu is picked: blue, with white words, and the screen stays", look.picked && look.pressed === "true" && look.background === "rgb(10, 109, 230)"
    && look.color === "rgb(255, 255, 255)" && look.view === "board" && look.to.join() === agent.name, JSON.stringify(look));
  await shot("sidebar-picked");
  // A right click opens its sheet, with its conversation to open.
  await run(`document.querySelector('.sidebar .menu-agent[data-card="${agent.card}"]').dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, cancelable: true })); true`);
  await until("Boolean(document.getElementById('card-open'))", "the agent's sheet");
  await run("document.getElementById('card-open').click(); true");
  await until(`state.openCard === ${JSON.stringify(agent.card)}`, "its conversation open");
  check("its sheet opens its conversation", true);
  await run("closeCard(); navigate('home'); true");
  await sleep(300);

  // A long name gives way before both buttons.
  await run(`state.projects.find((p) => p.id === ${JSON.stringify(project.id)}).name = 'Marketing Site for the spring campaign in three countries'; paintSidebar(); true`);
  const fit = await run(`(() => {
    const row = projectEntry(${JSON.stringify(project.id)}), name = row.querySelector('.grow');
    const right = name.getBoundingClientRect().right;
    return { cut: name.scrollWidth > name.clientWidth && getComputedStyle(name).textOverflow === 'ellipsis',
      clear: ['.menu-settings', '.menu-plus'].every((selector) => right <= row.parentElement.querySelector(selector)?.getBoundingClientRect().left),
      inside: row.getBoundingClientRect().right <= document.querySelector('.sidebar').getBoundingClientRect().right };
  })()`);
  check("a long project name ends in an ellipsis before settings and +", fit.cut && fit.clear && fit.inside, JSON.stringify(fit));
  await run(`state.projects.find((p) => p.id === ${JSON.stringify(project.id)}).name = ${JSON.stringify(project.name)}; paintSidebar(); true`);

  // If the machine declines a switch, a send already in progress must not reach the previous agent.
  await run(`selectProject(${JSON.stringify(project.id)}); true`);
  const refused = await run(`(async () => {
    const invoke = window.invokeStandIn;
    let sent = false;
    window.invokeStandIn = async (command, args) => {
      if (command === 'set_harness') throw new Error('Agent unavailable');
      if (command === 'send_instruction') sent = true;
      return invoke(command, args);
    };
    ${mark}.click();
    document.getElementById('agent-${project.harness}').click();
    talk.box.value = 'Draft';
    await sendPresence();
    window.invokeStandIn = invoke;
    return { sent, text: talk.box.value, agent: state.projects.find((p) => p.id === '${project.id}').harness };
  })()`);
  check("a refused switch restores the draft without sending to the previous agent", !refused.sent && refused.text === "Draft" && refused.agent === next, JSON.stringify(refused));
  await until(`${mark}?.dataset.harness === '${next}'`, "the previous agent restored");

  // Something said to it brings its card out onto Home at once, before its machine has made the conversation.
  await typeInto("message", "Check the footer links");
  const out = await run(`(() => { document.getElementById('send').click();
    return { onHome: Boolean(document.querySelector('.hub .project-card[data-project-id="${project.id}"]')), listed: Boolean(projectEntry(${JSON.stringify(project.id)})) }; })()`);
  check("a message to an agent off Home brings its card out onto Home at once", out.onHome && out.listed, JSON.stringify(out));
  await until(`state.cards.some((card) => card.project_id === ${JSON.stringify(project.id)} && card.stage !== 'history')`, "its new conversation");
  await sleep(800);
  check("the new conversation uses the agent picked in the side menu", await run(`state.cards.some((c) => c.project_id === '${project.id}' && c.stage !== 'history' && c.harness === '${next}')`));
  check("and its card stays out with its new conversation, which is in the side menu too", (await run(`(() => {
    const card = state.cards.find((c) => c.project_id === '${project.id}' && c.stage !== 'history' && !c.room_id);
    return Boolean(card && document.querySelector('.hub .project-card[data-card="' + card.id + '"]') && document.querySelector('.sidebar .menu-agent[data-card="' + card.id + '"]'));
  })()`)) === true);

  // "+": another agent at once, grey until its machine has made it, then picked, in the side menu, and not on Home.
  const plus = await run(`(() => {
    const project = state.projects.find((p) => p.name === 'Storefront');
    const before = menuAgentsOf(project).length;
    document.querySelector('.menu-plus[data-project-id="' + project.id + '"]').click();
    return { id: project.id, before, making: Boolean(document.querySelector('.sidebar .menu-agent.making[data-project="Storefront"]')) };
  })()`);
  await until(`menuAgentsOf(state.projects.find((p) => p.id === ${JSON.stringify(plus.id)})).length === ${plus.before + 1} && !document.querySelector('.menu-agent.making')`, "the new agent");
  const made = await run(`(() => {
    const card = menuAgentsOf(state.projects.find((p) => p.id === ${JSON.stringify(plus.id)})).find((one) => selectedIds().includes(one.id));
    return card && { name: agentLabel(card), picked: document.querySelector('.sidebar .menu-agent[data-card="' + card.id + '"]')?.classList.contains('picked'),
      onHome: Boolean(document.querySelector('.hub .project-card[data-card="' + card.id + '"]')), to: [...document.querySelectorAll('#targets .target')].map((target) => target.textContent) };
  })()`);
  check("+ shows a grey agent at once, then the new agent picked, in the side menu and not on Home", plus.making && made?.picked && !made.onHome && made.to.join() === made.name
    && made.name === `Storefront #${plus.before + 1}`, JSON.stringify({ plus, made }));
  await shot("sidebar-plus");

  // Open another project's settings while the new agent is picked.
  const settings = await run(`(() => {
    const before = selectedIds().join();
    const row = [...document.querySelectorAll('.sidebar .nav-item.project')].find((item) => item.dataset.projectId !== ${JSON.stringify(plus.id)});
    const wheel = row.parentElement.querySelector('.menu-settings');
    wheel.scrollIntoView({ block: 'nearest' });
    const box = wheel.getBoundingClientRect();
    document.elementFromPoint(box.x + box.width / 2, box.y + box.height / 2).closest('button').click();
    const title = document.getElementById('sheet-title')?.textContent;
    const sheet = Boolean(document.getElementById('card-hide'));
    closeSheet();
    return { project: row.dataset.project, title, sheet, before, after: selectedIds().join() };
  })()`);
  check("the wheel opens its project's sheet without changing recipients", settings.sheet && settings.title === settings.project
    && settings.before === settings.after, JSON.stringify(settings));

  // Hidden on this device: off the side menu, behind one row at the end; its agents at work stay on Home; Show brings it back.
  const shop = await run("state.projects.find((p) => p.name === 'Storefront').id");
  await run(`projectEntry(${JSON.stringify(shop)}).dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, cancelable: true })); true`);
  await until("Boolean(document.getElementById('card-hide'))", "Hide in the project's sheet");
  await run("document.getElementById('card-hide').click(); true");
  await sleep(200);
  const hidden = await run(`({ listed: Boolean(projectEntry(${JSON.stringify(shop)})), entries: document.querySelectorAll('.sidebar .menu-agent[data-project-id="${shop}"]').length,
    row: document.getElementById('hidden-projects')?.textContent ?? null, onHome: document.querySelectorAll('.hub .project-card[data-project-id="${shop}"]').length,
    kept: JSON.parse(localStorage.getItem('unimatrix.hidden-projects') || 'null') })`);
  check("a hidden project leaves the side menu for one Hidden row, and its agents at work stay on Home", !hidden.listed && hidden.entries === 0 && hidden.row === "Hidden · 1" && hidden.onHome > 0, JSON.stringify(hidden));
  check("in the demo, what is hidden is kept only while it runs", hidden.kept === null, JSON.stringify(hidden.kept));
  await run("document.getElementById('hidden-projects').click(); true");
  await until("Boolean(document.querySelector('#hidden-list [data-action=\"show\"]'))", "the hidden projects' sheet");
  await shot("sidebar-hidden");
  await run("document.querySelector('#hidden-list [data-action=\"show\"]').click(); true");
  await sleep(200);
  const shown = await run(`({ listed: Boolean(projectEntry(${JSON.stringify(shop)})), row: Boolean(document.getElementById('hidden-projects')), sheet: Boolean(document.querySelector('.scrim')) })`);
  check("Show brings it back, and the Hidden row and its sheet go with the last", shown.listed && !shown.row && !shown.sheet, JSON.stringify(shown));

  // Opened from another screen, a conversation's agent is whom the bar talks to and the one blue in the side menu. Another
  // agent pressed there opens its own conversation in its place.
  const [first, other] = await run(`state.cards.filter((card) => card.project_name === 'Storefront' && card.stage !== 'history' && !card.room_id).sort(byNumber).map((card) => card.id)`);
  await run(`selectProject(${JSON.stringify(other)}); navigate('board'); openCard(${JSON.stringify(first)}); true`);
  await until(`state.openCard === ${JSON.stringify(first)} && Boolean(document.querySelector('.detail'))`, "the conversation from the Board");
  const opened = await run(`({ picked: [...document.querySelectorAll('.sidebar .menu-agent.picked')].map((entry) => entry.dataset.card), to: document.getElementById('targets').textContent, name: agentName(${JSON.stringify(first)}) })`);
  check("a conversation opened is whom the bar talks to, and its agent alone is blue in the side menu", opened.picked.join() === first && opened.to === `To${opened.name}`, JSON.stringify(opened));
  await run(`document.querySelector('.sidebar .menu-agent[data-card="${other}"]').click(); true`);
  await until(`state.openCard === ${JSON.stringify(other)}`, "the other agent's conversation");
  check("in a conversation, another agent pressed in the side menu opens its own", (await run(`[...document.querySelectorAll('.sidebar .menu-agent.picked')].map((entry) => entry.dataset.card).join()`)) === other);

  // A reply that arrives while its conversation is open is read there: its card leaves Home once it is left.
  await run("closeCard(); true");
  const site = await run(`state.cards.find((card) => card.project_id === ${JSON.stringify(project.id)} && card.stage !== 'history' && !card.room_id).id`);
  await run(`navigate('board'); openCard(${JSON.stringify(site)}); true`);
  await until(`state.openCard === ${JSON.stringify(site)} && Boolean(document.querySelector('#talk-bar #message'))`, "a conversation open full page");
  await until(`!['queued', 'running'].includes(state.cards.find((card) => card.id === ${JSON.stringify(site)}).stage)`, "its agent at rest", 30000);
  const said = await run(`api('GET', '/v1/cards/${site}').then((detail) => detail.messages.length)`);
  await typeInto("message", "Check the footer links");
  await run("document.getElementById('send').click(); true");
  await until(`api('GET', '/v1/cards/${site}').then((detail) => detail.messages.length > ${said} + 1 && detail.card.stage === 'your_turn' && detail.messages.at(-1)?.role === 'project_agent')`, "its reply", 30000);
  await sleep(1500);
  await run("closeCard(); navigate('home'); true");
  await sleep(800);
  const left = await run(`(() => {
    const card = state.cards.find((one) => one.id === ${JSON.stringify(site)});
    return { onHome: Boolean(document.querySelector('.hub .project-card[data-card="${site}"]')), stage: card.stage, seen: seenOnHome(card), waits: waitsForUser(card.id) };
  })()`);
  check("a reply read in its open conversation leaves its card off Home once it is left", !left.onHome && left.seen, JSON.stringify(left));
};

/**
 * Work in a project that none of its agents does has an entry of its own under them in the side menu, for as long as it
 * lasts: a conversation in a room, by the room's name, which opens the room, and a session in a terminal that is in no
 * conversation, which does what the project's row does. The project's agents keep their names and numbers meanwhile.
 * A phone has no side menu: each is a row of its own on Home, which a tap opens and a long press does not pick.
 */
checks.menu_work = async () => {
  const fixture = await cdp("Page.addScriptToEvaluateOnNewDocument", { source: FIXTURE });
  try {
    await openDemo();
    const shop = await run(`(({ id, name, harness, machine_id, machine_name }) => ({ id, name, harness, machine_id, machine_name }))(state.projects.find((project) => project.name === "Storefront"))`);
    // Storefront's own agents rest. `window.menuWork` is what else it has at work: "room", "terminal", "idle" for that terminal at rest, or null.
    await run(`(() => {
      const shop = ${JSON.stringify(shop)};
      const at = Math.floor(Date.now() / 1000);
      const where = { project_id: shop.id, project_name: shop.name, harness: shop.harness, machine_id: shop.machine_id, machine_name: shop.machine_name };
      const member = { machine_id: shop.machine_id, project_id: shop.id, machine_name: shop.machine_name, project_name: shop.name, handle: shop.name, keys: { signing: "", sealing: "" } };
      const room = { id: "room-menu", version: 1, name: "Checkout", closed: false,
        record: { room: { id: "room-menu", version: 1, name: "Checkout", owner: "Robin", signed_by: "app-robin", apps: [{ app_id: "app-robin", signing: "" }], members: [member], closed: false }, signature: "" },
        posts: [], asks: [], members: [], reach: [], machine_id: shop.machine_id };
      const roomCard = { ...where, id: "card-room-menu", machine_last_seen: at, title: "Which coupons work?", stage: "running", outcome: null, session_id: "s-room-menu", last_agent_message: null,
        updated_at: at, current_instruction: null, terminal: false, ask: null, room_id: room.id, task_end: null };
      const item = (extra) => ({ ...where, card_id: null, session_id: null, title: null, working: true, started_at: at, now: at, steps: [{ text: window.menuStep, at }], ...extra });
      window.menuWork = null;
      window.menuStep = "Reading src/checkout/coupons.ts";
      window.fixture = {
        rooms: (list) => [...list, { id: room.id, version: 1, name: room.name, closed: false, record: room.record, last_post_at: null }],
        room: (detail, id) => (id === room.id ? JSON.parse(JSON.stringify(room)) : detail),
        projects: (projects) => projects.map((project) => project.id === shop.id ? { ...project, busy: ["room", "terminal"].includes(window.menuWork) } : project),
        cards: (cards) => [...cards.map((card) => card.project_id === shop.id && card.stage !== "history" ? { ...card, stage: "your_turn", ask: null } : card), ...(window.menuWork === "room" ? [roomCard] : [])],
        activity: (items) => [...items.filter((one) => one.project_id !== shop.id),
          ...(window.menuWork === "room" ? [item({ source: "run", card_id: roomCard.id, carrying: false, waiting: false })] : []),
          ...(["terminal", "idle"].includes(window.menuWork) ? [item({ source: "terminal", session_id: "term-menu", title: "Speed up the tests", working: window.menuWork === "terminal" })] : [])],
      };
      return true;
    })()`);
    const work = async (what, step) => {
      await run(`window.menuWork = ${JSON.stringify(what)}; window.menuStep = ${JSON.stringify(step)}; true`);
      await run("loadAll()");
      await run("live.at = 0; loadActivity()");
    };
    const ROOM = ".sidebar .menu-agent[data-room]", TERMINAL = ".sidebar .menu-agent[data-session]";
    const entry = (selector) => run(`[...document.querySelectorAll(${JSON.stringify(selector)})].map((entry) => ({ name: entry.textContent, room: entry.dataset.room ?? null, session: entry.dataset.session ?? null,
      mood: entry.querySelector('.mini-orb')?.dataset.mood ?? null, tip: entry.dataset.tip ?? null }))`);
    const tipSays = (selector, tip) => `document.querySelector(${JSON.stringify(selector)})?.dataset.tip === ${JSON.stringify(tip)}`;
    const agents = () => run(`[...document.querySelectorAll('.sidebar .menu-agent[data-card][data-project-id="${shop.id}"]')].map((entry) => [entry.dataset.card, entry.dataset.name])`);
    await work(null, "Thinking");
    await until(`!document.querySelector(${JSON.stringify(`${ROOM}, ${TERMINAL}`)})`, "the side menu with nothing at work in a room or a terminal");
    const before = await agents();

    // In a room.
    await work("room", "Reading src/checkout/coupons.ts");
    await run("loadRooms(true)");
    await until(`document.querySelector(${JSON.stringify(ROOM)})?.textContent === "Checkout" && ${tipSays(ROOM, "In a room. Reading src/checkout/coupons.ts")}`, "the room's entry in the side menu");
    const seated = await entry(ROOM);
    check("a project at work in a room has an entry with the room's name in the side menu, its small orb at work", seated.length === 1 && seated[0].room === "Checkout" && seated[0].mood === "working", JSON.stringify(seated));
    await work("room", "Running npm test");
    await until(tipSays(ROOM, "In a room. Running npm test"), "its next step in the tooltip");
    check("its tooltip says that it is in a room, and follows its step", true);
    const inRoom = await agents();
    await shot("menu-work-room");
    await run(`openCard(${JSON.stringify(before[0][0])}); true`);
    await until(`state.openCard === ${JSON.stringify(before[0][0])} && Boolean(document.querySelector('.detail'))`, "a conversation open");
    await run(`document.querySelector(${JSON.stringify(ROOM)}).click(); true`);
    await until("state.view === 'rooms' && !state.openCard && document.getElementById('room')?.dataset.roomId === 'room-menu'", "the room on screen");
    check("a click on it opens the room, from an open conversation too", true);
    await work(null, "Thinking");
    await until(`!document.querySelector(${JSON.stringify(ROOM)})`, "the room's entry gone");
    check("its turn over, the entry goes", true);

    // In a terminal, in no conversation.
    await work("terminal", "Running npm test");
    await until(tipSays(TERMINAL, "Speed up the tests. Running npm test"), "the terminal's entry in the side menu");
    const typed = await entry(TERMINAL);
    check("a session at work in a terminal, in no conversation, has an entry named Terminal, its small orb at work, its title and step in the tooltip",
      typed.length === 1 && typed[0].name === "Terminal" && typed[0].session === "term-menu" && typed[0].mood === "working", JSON.stringify(typed));
    const inTerminal = await agents();
    await shot("menu-work-terminal");
    await run(`selectProject(state.projects.find((project) => project.name === "Mobile App").id); true`);
    const pressed = await run(`(() => { document.querySelector(${JSON.stringify(TERMINAL)}).click(); return { picked: selectedIds().map(projectOfKey), view: state.view, open: state.openCard }; })()`);
    check("a click on it picks its project to talk to, as the project's row does", pressed.picked.join() === shop.id && pressed.view === "rooms" && !pressed.open, JSON.stringify(pressed));
    await work("idle", "Running npm test");
    await until(`!document.querySelector(${JSON.stringify(TERMINAL)})`, "the terminal's entry gone");
    check("at rest there, the entry goes", true);

    check("the project's own agents keep their names and numbers meanwhile", before.length > 1 && before.every(([, name]) => /^Storefront #\d+$/.test(name))
      && [inRoom, inTerminal, await agents()].every((now) => JSON.stringify(now) === JSON.stringify(before)), JSON.stringify({ before, inRoom, inTerminal }));

    // On a phone, in place: a page loaded again would have lost the fixture.
    const SEATED = `#projects .home-row[data-room="Checkout"]`, TYPED = `#projects .home-row[data-session="term-menu"]`;
    const rowsOf = (selector) => run(`[...document.querySelectorAll(${JSON.stringify(selector)})].map((row) => ({ group: row.closest(".home-group").dataset.group, name: row.querySelector(".agent-name").textContent,
      word: row.querySelector(".row-state").textContent, line: row.querySelector(".row-line")?.textContent ?? null, label: row.getAttribute("aria-label") }))`);
    await run("navigate('home'); true");
    await sizePhone(390, 844);
    await until("state.phone === true && Boolean(document.querySelector('#projects .home-row'))", "Home on a phone");
    await work("room", "Reading src/checkout/coupons.ts");
    await run("loadRooms(true)");
    await until(`Boolean(document.querySelector(${JSON.stringify(SEATED)}))`, "the room's row on a phone's Home");
    const roomRows = await rowsOf(SEATED);
    check("on a phone work in a room is one row under Working, by its project's name, which says In a room and its step", roomRows.length === 1 && roomRows[0].group === "working"
      && roomRows[0].name === "Storefront" && roomRows[0].word === "In a room" && Boolean(roomRows[0].line), JSON.stringify(roomRows));
    check("its label says which room", roomRows[0]?.label === "Storefront, In the room Checkout", JSON.stringify(roomRows));
    const own = await rowsOf(`#projects .home-row[data-project-id="${shop.id}"]:not([data-room])`);
    check("the project's own rows are all under Ready meanwhile", own.length > 0 && own.every((row) => row.group === "ready"), JSON.stringify(own));
    const lit = `({ dots: document.querySelectorAll("#projects .home-row .dot.pulse").length, lines: document.querySelectorAll(".lights .line.working").length, arcs: orbs.dock.orb.workers })`;
    const agrees = ({ dots, lines, arcs }) => dots > 0 && lines === dots && arcs === dots;
    await until(`(${agrees})(${lit})`, "a line and an arc for each live dot").catch(() => {});
    const lights = await run(lit);
    check("there are as many lines and arcs as live dots", agrees(lights), JSON.stringify(lights));
    await shot("menu-work-phone-room");
    const long = await run(`(() => {
      const before = selectedIds(), row = document.querySelector(${JSON.stringify(SEATED)});
      const held = !row.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true }));
      return { held, before, after: selectedIds(), view: state.view, open: state.openCard };
    })()`);
    check("a long press on it picks nobody and opens nothing", long.held && JSON.stringify(long.before) === JSON.stringify(long.after) && long.view === "home" && !long.open, JSON.stringify(long));
    // A tap is a press of its own, so it begins with the finger coming down.
    await run(`(() => { const row = document.querySelector(${JSON.stringify(SEATED)}); row.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true })); row.click(); return true; })()`);
    await until("state.view === 'rooms' && !state.openCard && document.getElementById('room')?.dataset.roomId === 'room-menu'", "the room on a phone");
    check("a tap on it opens the room", true);
    await run("navigate('home'); true");
    await work("terminal", "Running npm test");
    await until(`Boolean(document.querySelector(${JSON.stringify(TYPED)}))`, "the terminal's row on a phone's Home");
    const typedRows = await rowsOf(TYPED);
    check("work in a terminal, in no conversation, is one row there too, which says In a terminal", typedRows.length === 1 && typedRows[0].group === "working"
      && typedRows[0].name === "Storefront" && typedRows[0].word === "In a terminal" && Boolean(typedRows[0].line), JSON.stringify(typedRows));
    await shot("menu-work-phone-terminal");
    await work(null, "Thinking");
    await until(`!document.querySelector(${JSON.stringify(`${SEATED}, ${TYPED}`)})`, "the terminal's row gone");
    check("its work over, the row goes", true);
  } finally {
    await cdp("Emulation.clearDeviceMetricsOverride", {});
    await run("window.fixture = null; true").catch(() => {});
    await cdp("Page.removeScriptToEvaluateOnNewDocument", { identifier: fixture.result.identifier });
  }
};

/**
 * The first time Home follows the work on a device, an agent idle on an older conversation starts in the sidebar's list,
 * though nothing moves to History; agents at work or waiting stay on Home. It happens once per project.
 */
checks.clean = async () => {
  await openDemo();
  await sleep(400);
  // The demo is left alone, so this stands in for a device's own machines.
  const result = await run(`(() => {
    const before = state.cards.map((card) => [card.id, card.stage]);
    localStorage.removeItem('unimatrix.home-follows');
    state.session.demo = false;
    startClean();
    state.session.demo = true;
    paint();
    const busy = (project) => project.busy || state.cards.some((card) => card.project_id === project.id && card.stage !== 'history' && !card.room_id && (card.ask || ['queued', 'running'].includes(card.stage)))
      || state.activity.some((item) => item.project_id === project.id);
    // A project on a machine that is off waits until the machine answers, so its conversations are known.
    const online = state.projects.filter(projectOnline);
    return {
      wrong: online.filter((project) => onHome(project) !== busy(project)).map((project) => project.name),
      out: online.filter(onHome).map((project) => project.name),
      listed: [...document.querySelectorAll('.sidebar .nav-item.project')].map((row) => row.dataset.project),
      moved: before.filter(([id, stage]) => state.cards.find((card) => card.id === id)?.stage !== stage).length,
      seen: JSON.parse(localStorage.getItem('unimatrix.home-follows') || '[]').sort().join(),
      online: online.map((project) => project.id).sort().join(),
    };
  })()`);
  check("only agents at work or waiting stay on Home; the idle ones are in the sidebar's list", result.wrong.length === 0 && result.out.length > 0 && result.listed.length > 0, JSON.stringify(result));
  check("nothing moved to History, and every project on a machine that answers is seen once", result.moved === 0 && result.seen === result.online, JSON.stringify(result));
  await sleep(600);
  await shot("home-clean");
  const again = await run(`(() => { const out = state.projects.filter(onHome).length; state.session.demo = false; startClean(); state.session.demo = true; return out === state.projects.filter(onHome).length; })()`);
  check("it happens once", again === true);
};

/**
 * History's Conversations lists the open conversations and the sessions started in a terminal beside the closed ones, so
 * one whose agent went into the sidebar's list at the first start is there, and a press on it opens it.
 */
checks.sessions = async () => {
  await openDemo();
  await sleep(400);
  const idle = await run(`(() => {
    localStorage.removeItem('unimatrix.home-follows');
    state.session.demo = false;
    startClean();
    state.session.demo = true;
    paint();
    const project = state.projects.filter(projectOnline).find((project) => !onHome(project)
      && state.cards.some((card) => card.project_id === project.id && card.stage !== 'history' && !card.room_id));
    if (!project) return null;
    const card = state.cards.filter((card) => card.project_id === project.id && card.stage !== 'history' && !card.room_id).sort((a, b) => b.updated_at - a.updated_at)[0];
    return { project: project.id, name: project.name, machine: project.machine_name, card: card.id };
  })()`);
  check("an agent idle on an older conversation is in the sidebar's list after the first start", Boolean(idle), JSON.stringify(idle));
  if (!idle) return;
  await run("navigate('history'); true");
  await until("state.sessions !== null && Boolean(document.querySelector('.history-page .list-row[data-session]'))", "the sessions started in a terminal");
  const listed = await run(`(() => {
    const rows = [...document.querySelectorAll('.history-page .group > .list-row')];
    const cards = (closed) => state.cards.filter((card) => (card.stage === 'history') === closed && (closed || !card.room_id)).map((card) => card.id).sort().join();
    const shown = (closed) => rows.filter((row) => row.dataset.historyId && (row.dataset.stage === 'history') === closed).map((row) => row.dataset.historyId).sort().join();
    const times = rows.map((row) => (row.dataset.session ? state.sessions.find((one) => one.id === row.dataset.session) : state.cards.find((card) => card.id === row.dataset.historyId)).updated_at);
    const live = state.sessions.find((one) => one.live && !one.card_id);
    const [, place] = rows.find((row) => row.dataset.historyId === ${JSON.stringify(idle.card)})?.children ?? [];
    return {
      open: shown(false) === cards(false), closed: cards(true) !== '' && shown(true) === cards(true),
      live: rows.find((row) => row.dataset.session === live?.id)?.querySelector('.state-label').textContent ?? null,
      newestFirst: times.every((at, index) => index === 0 || times[index - 1] >= at),
      project: place?.textContent ?? null, machine: place?.dataset.tip ?? null,
    };
  })()`);
  check("Conversations lists every open conversation and the live terminal session beside the closed ones, newest first",
    listed.open && listed.closed && listed.live === "Live" && listed.newestFirst, JSON.stringify(listed));
  check("the idle agent's conversation is there, with its project, and its machine as the tooltip", listed.machine === idle.machine && listed.project === idle.name, JSON.stringify({ listed, idle }));
  await shot("sessions");
  await run(`document.querySelector('.history-page .list-row[data-history-id="${idle.card}"]').click(); true`);
  await until(`state.openCard === ${JSON.stringify(idle.card)} && Boolean(document.querySelector('.detail'))`, "the conversation open");
  check("pressed, it opens that conversation", true);
  await run("closeCard(); navigate('home'); true");
  await sleep(700);
  const back = await run(`({
    card: Boolean(document.querySelector('.hub .project-card[data-project-id="${idle.project}"]')),
    entry: Boolean(document.querySelector('.sidebar .menu-agent[data-card="${idle.card}"]')),
    holds: conversationFor(state.projects.find((project) => project.id === ${JSON.stringify(idle.project)}))?.id ?? null,
  })`);
  check("read and left, it stays off Home, in the side menu, and its project talks to that conversation", !back.card && back.entry && back.holds === idle.card, JSON.stringify(back));
};

/**
 * Spoken lists what agents said aloud, newest first: who, the words and when. Lines older than where a machine's page
 * ends wait for Earlier, a line plays from its speaker however old it is, and a press opens it in its conversation,
 * with that agent at the orb.
 */
checks.spoken = async () => {
  const SAID = {
    "Fix the flaky checkout test": "I found it. The test doesn't wait long enough for the payment, and the fix is one line.",
    "Faster home page": "The home page is faster now. It scores 94 on a phone.",
  };
  const fixture = await cdp("Page.addScriptToEvaluateOnNewDocument", { source: FIXTURE });
  try {
    await openDemo();
    await run("navigate('spoken'); true");
    await until("document.querySelectorAll('#spoken .spoken-row').length > 1", "the lines said aloud");
    const listed = await run(`(() => {
      const rows = [...document.querySelectorAll('#spoken .spoken-row')];
      const times = rows.map((row) => state.spoken.lines.get(row.dataset.line).created_at);
      return {
        newestFirst: times.every((at, index) => index === 0 || times[index - 1] >= at),
        seeded: Object.entries(${JSON.stringify(SAID)}).map(([title, words]) => {
          const card = state.cards.find((one) => one.title === title);
          const index = rows.findIndex((row) => row.querySelector('.spoken-words').textContent === words);
          const row = rows[index];
          const when = row?.querySelector('.spoken-when');
          return {
            title, card: row?.dataset.card === card.id, name: row?.querySelector('.spoken-open').textContent === agentLabel(card) && row?.dataset.name === agentLabel(card),
            when: when?.textContent === saidAt(times[index]) && when?.dataset.tip === fullTime(times[index]),
          };
        }),
      };
    })()`);
    check("Spoken lists what agents said, each with its agent's name, its words and its time, newest first",
      listed.newestFirst && listed.seeded.every((one) => one.card && one.name && one.when), JSON.stringify(listed));
    await shot("spoken");

    // One machine has more than its first page, which ends a minute back. The other has a line from before that.
    await run(`(() => {
      const one = [...state.spoken.lines.values()].find((line) => line.text === ${JSON.stringify(SAID["Faster home page"])});
      const other = state.machines.find((machine) => machine.id !== one.machine_id).id;
      const at = Math.floor(Date.now() / 1000);
      const line = (id, text, ago, extra = {}) => ({ ...one, id, text, created_at: at - ago, ...extra });
      window.askedUntil = [];
      window.fixture = { spoken: (answer, path) => {
        const until = new URLSearchParams(path.split("?")[1]).get("until");
        if (until === null) return [line(4, "Newest", 0), line(3, "End of the page", 60, { more: true }), line(9, "Elsewhere", 30, { machine_id: other }), line(8, "Elsewhere, before", 90, { machine_id: other })];
        askedUntil.push(Number(until) - at);
        return [...(window.machineOff ? [] : [line(3, "End of the page", 60), line(2, "Oldest", 120)]), line(8, "Elsewhere, before", 90, { machine_id: other })];
      } };
      state.spoken = null;
      loadSpoken();
      return true;
    })()`);
    const words = () => run("[...document.querySelectorAll('#spoken .spoken-words')].map((node) => node.textContent).join()");
    await until("Boolean(document.getElementById('spoken-earlier'))", "Earlier");
    const first = await words();
    check("lines from where a machine's page ends and before wait for Earlier", first === "Newest,Elsewhere", first);
    await run("document.getElementById('spoken-earlier').click(); true");
    await until("!document.getElementById('spoken-earlier')", "the page before");
    const all = await words();
    const asked = await run("askedUntil.join()");
    check("Earlier asks for the page up to there and lists it, and goes once there is no more", all === "Newest,Elsewhere,End of the page,Elsewhere, before,Oldest" && asked === "-60", JSON.stringify({ all, asked }));

    // The machine that has more goes off before Earlier is pressed. The newest page still has what it last sent, and for a
    // moment it still counts as online.
    await run("window.machineOff = true; state.spoken = null; loadSpoken().then(() => true)");
    await until("Boolean(document.getElementById('spoken-earlier'))", "Earlier again");
    await run("document.getElementById('spoken-earlier').click(); true");
    await until("!document.getElementById('spoken-earlier')", "the page before, from the machine that answers");
    const without = await words();
    await run("loadSpoken().then(() => true)");
    const still = await words();
    check("with that machine off, Earlier goes on with the other's lines, and a refresh leaves them",
      without === "Newest,Elsewhere,End of the page,Elsewhere, before" && still === without, JSON.stringify({ without, still }));
    await run("window.machineOff = false; loadSpoken().then(() => true)");
    await until("Boolean(document.getElementById('spoken-earlier'))", "Earlier, once the machine answers again");
    await run("document.getElementById('spoken-earlier').click(); true");
    await until("!document.getElementById('spoken-earlier')", "the lines skipped");
    const caughtUp = await words();
    check("once it answers again, Earlier brings the lines that were skipped", caughtUp === all, caughtUp);

    // The demo's machines have no voice, so for this they are said to have one, and what would play is noted.
    const played = await run(`(async () => {
      window.fixture = null;
      state.spoken = null;
      state.voice = { ...state.voice, ready: true };
      for (const machine of state.machines) Object.defineProperty(speaksOn, machine.id, { get: () => true, set: () => {}, configurable: true });
      await loadSpoken();
      const row = [...document.querySelectorAll('#spoken .spoken-row')].find((one) => one.querySelector('.spoken-words').textContent === ${JSON.stringify(SAID["Faster home page"])});
      const line = state.spoken.lines.get(row.dataset.line);
      const said = [], named = [];
      const speak = speakLine, name = playName;
      speakLine = (text, voice, projectId) => { said.push([text, projectId === line.project_id]); };
      playName = (who) => { named.push(who); return Promise.resolve(); };
      try {
        row.querySelector('.spoken-play[aria-label="Play"]').click();
        return { said, named, name: agentLabel(state.cards.find((card) => card.id === line.card_id), true), age: Date.now() / 1000 - line.created_at, open: state.openCard };
      } finally {
        speakLine = speak;
        playName = name;
      }
    })()`);
    check("a line older than two minutes plays from its speaker, named first, and opens nothing",
      played.age > 120 && JSON.stringify(played.said) === JSON.stringify([[SAID["Faster home page"], true]]) && played.named.join() === played.name && played.open === null, JSON.stringify(played));

    const ids = await run(`(() => {
      const of = (title) => state.cards.find((card) => card.title === title).id;
      const [other, card] = [of("Fix the flaky checkout test"), of("Faster home page")];
      selectProject(other);
      const before = selectedIds().join();
      document.querySelector('#spoken .spoken-row[data-card="' + card + '"] .spoken-open').click();
      return { other, card, before };
    })()`);
    await until(`state.openCard === ${JSON.stringify(ids.card)} && !state.detail.shown && Boolean(document.querySelector('.message.said'))`, "the line's conversation");
    const opened = await run(`({
      picked: selectedIds().join(),
      line: [...document.querySelectorAll('.message.said .body')].some((body) => { const box = body.getBoundingClientRect(); return body.textContent === ${JSON.stringify(SAID["Faster home page"])} && box.top >= 0 && box.bottom <= innerHeight; }),
    })`);
    check("pressed, a line opens in its conversation, with its agent at the orb", ids.before === ids.other && opened.picked === ids.card && opened.line, JSON.stringify({ ids, opened }));
  } finally {
    await cdp("Page.removeScriptToEvaluateOnNewDocument", { identifier: fixture.result.identifier });
  }
};

/**
 * The name of the person using the App: asked once in a sheet, kept in Settings, and shown above another person's words
 * in a conversation, where the user's own stay as they were.
 */
checks.names = async () => {
  await openDemo();
  await run("showSettings('general'); true");
  await until("Boolean(document.getElementById('your-name'))", "the name row in Settings");
  const row = await run("({ first: document.querySelector('.settings > .group')?.id, value: document.getElementById('your-name').value, save: document.getElementById('save-name').disabled })");
  check("Settings starts with Your name, empty, with nothing to save", row.first === "name-settings" && row.value === "" && row.save, JSON.stringify(row));
  await typeInto("your-name", "  Robin  ");
  await run("document.getElementById('save-name').click(); true");
  await until("state.session.name === 'Robin'", "the name saved");
  check("Save keeps the name, tidied", (await run("document.getElementById('your-name').value")) === "Robin");
  await shot("settings-name");

  // Asked once, while no name is kept: the demo itself is never asked, so this stands in for a device's own machines.
  const asked = await run(`(() => {
    state.session.name = ''; state.session.demo = false; localStorage.removeItem('unimatrix.name-asked');
    askName();
    const shown = Boolean(document.getElementById('ask-name'));
    closeSheet();
    askName();
    const again = Boolean(document.getElementById('ask-name'));
    closeSheet();
    state.session.demo = true;
    return { shown, again };
  })()`);
  check("with no name kept, a sheet asks for it once", asked.shown && !asked.again, JSON.stringify(asked));
  await run("state.session.name = 'Robin'; true");

  // Another person's words are named, on the left; the user's own are not.
  const words = await run(`(() => {
    const card = state.cards.find((one) => one.stage !== 'history' && !one.room_id);
    const other = messageView({ role: 'reply', text: 'Can we ship it today?', author: 'Anna' }, card);
    const own = messageView({ role: 'reply', text: 'Fix the cart', author: 'Robin' }, card);
    const plain = messageView({ role: 'reply', text: 'Fix the cart' }, card);
    return { otherWho: other.querySelector('.who')?.textContent ?? null, otherClass: other.className, otherLabel: other.getAttribute('aria-label'),
      ownWho: own.querySelector('.who')?.textContent ?? null, ownClass: own.className, plainWho: plain.querySelector('.who')?.textContent ?? null };
  })()`);
  check("another person's words carry their name and sit apart", words.otherWho === "Anna" && words.otherClass.includes("other") && words.otherLabel === "Anna", JSON.stringify(words));
  check("the user's own words stay as they were", words.ownWho === null && !words.ownClass.includes("other") && words.plainWho === null, JSON.stringify(words));

  // In a conversation: Anna's words under her name on the left, Robin's own on the right, and the agent answering both.
  const id = await run("state.cards.find((one) => one.stage === 'your_turn' && !one.ask && !one.room_id)?.id ?? null");
  if (!id) return;
  await run(`openCard(${JSON.stringify(id)})`);
  await until(`state.detail?.card.id === ${JSON.stringify(id)} && Boolean(document.getElementById('message'))`, "a conversation");
  await sleep(300);
  const shown = await run(`(() => {
    const at = Math.floor(Date.now() / 1000);
    state.detail.messages.push(
      { id: 'two-1', role: 'reply', text: 'Can we ship the coupon fix today?', author: 'Anna', created_at: at - 60, queued: false },
      { id: 'two-2', role: 'reply', text: 'Yes, once the tests pass.', author: 'Robin', created_at: at - 30, queued: false },
      { id: 'two-3', role: 'project_agent', text: 'Anna, the tests pass now. Robin, it is ready for your Proceed.', created_at: at, queued: false });
    paintDetail();
    return [...document.querySelectorAll('.messages .message')].slice(-3).map((message) => [message.querySelector('.who')?.textContent ?? '', message.classList.contains('other')]);
  })()`);
  check("in a conversation, another person's words are under their name and the user's are not", JSON.stringify(shown.slice(0, 2)) === JSON.stringify([["Anna", true], ["", false]]), JSON.stringify(shown));
  await shot("names-conversation");
  await run("closeCard(); true");
};

// An image the demo does not have, or a list of them, before its own in Files when `window.extraFile` is set. Their copies
// cannot be read, as when their machine is off and this device kept none of them.
const EXTRA_FILE = `(() => {
  let real = null;
  const wrapped = async (command, args) => {
    const answer = await real(command, args);
    return command === "files_list" && window.extraFile ? [...[window.extraFile].flat(), ...answer] : answer;
  };
  Object.defineProperty(window, "invokeStandIn", { configurable: true, get: () => (real ? wrapped : undefined), set: (value) => { real = value; } });
})();`;

/**
 * Files lists every image agents showed, newest first, and counts those that came since it was last looked at. A row
 * opens the display copy full screen, with the conversation a press away. Zooming in brings the original, and an image that
 * cannot be read says why in its place. In its conversation the image is a number, which opens the whiteboard on it.
 */
checks.files = async () => {
  const extra = await cdp("Page.addScriptToEvaluateOnNewDocument", { source: EXTRA_FILE });
  try {
    await openDemo();
    await until("state.files?.length === 1", "the demo's image in Files");
    const demo = await run("state.files[0]");
    check("on a first run no image counts as new", (await run("document.querySelector('#nav-files .badge') === null")) === true);

    const EXTRA = "a7d0c1e2-5b3f-4c6d-8e9f-0a1b2c3d4e5f";
    await run(`window.extraFile = { ...state.files[0], id: ${JSON.stringify(EXTRA)}, name: "cart-empty.png", caption: "", created_at: Math.floor(Date.now() / 1000) + 5 }; loadFiles(); true`);
    await until("document.querySelector('#nav-files .badge')?.textContent === '1'", "the new image counted beside Files");
    check("an image that arrives is counted beside Files", true);

    await run("navigate('files'); true");
    await until("document.querySelectorAll('#files .file-row').length === 2", "the rows");
    const rows = await run(`[...document.querySelectorAll('#files .file-row')].map((row) => ({ id: row.dataset.file, tip: row.dataset.tip ?? null, cells: [...row.children].slice(1).map((cell) => cell.textContent) }))`);
    check("Files lists the newest first: what it shows, its project and when, with its file name in the tooltip",
      rows[0].id === EXTRA && rows[0].cells[0] === "cart-empty.png" && rows[1].id === demo.id && rows[1].cells[0] === demo.caption && rows[1].cells[1] === demo.project_name && rows[1].tip === demo.name, JSON.stringify(rows));
    check("looking at Files clears its count", (await run("document.querySelector('#nav-files .badge') === null")) === true);
    await until(`Boolean(document.querySelector('#file-thumb-${demo.id} img')) && document.getElementById('file-thumb-${EXTRA}').classList.contains('failed')`, "the thumbnails");
    check("a row shows its thumbnail, and one that cannot be read says it failed", true);
    await shot("files");
    const alone = await run(`(() => { const kept = state.projects; state.projects = []; paint();
      const seen = { hint: Boolean(document.getElementById('no-projects')), rows: document.querySelectorAll('#files .file-row').length };
      state.projects = kept; paint(); return seen; })()`);
    check("with no project to work on, the images kept here stand without a hint above them", !alone.hint && alone.rows === 2, JSON.stringify(alone));

    await run(`document.querySelector('#files .file-row[data-file="${demo.id}"]').click(); true`);
    await until(VIEWED, "the display copy");
    const open = await run(`({ copy: document.querySelector('#image-view img').dataset.copy, close: document.querySelector('#image-viewer #image-close')?.getAttribute('aria-label'), conversation: document.querySelector('#image-viewer #image-conversation')?.textContent })`);
    check("the viewer shows the display copy, with Close and Conversation", open.copy === "display" && open.close === "Close" && open.conversation === "Conversation", JSON.stringify(open));
    await shot("files-viewer");
    await clickAt(await middleOf("#image-view img"), 2);
    await until("document.querySelector('#image-view img')?.dataset.copy === 'original'", "the original");
    check("a double-click zooms in and brings the image as the agent sent it", (await run("document.getElementById('image-viewer').classList.contains('zoomed') && document.querySelector('#image-view img').src.startsWith('data:image/png')")) === true);

    await run("document.getElementById('image-conversation').click(); true");
    await until(`state.openCard === ${JSON.stringify(demo.card_id)} && !document.querySelector('.scrim')`, "its conversation");
    check("Conversation opens the conversation it was shown in", true);
    // Its machine keeps whiteboards, so the conversation names the image by its number there, which opens the board.
    await until("Boolean(document.querySelector('[data-action=\"open-whiteboard\"][data-number=\"1\"]'))", "the image's number");
    check("the conversation names the image by its number on the whiteboard, with no strip", (await run("!document.querySelector('.image-strip:not([hidden])')")) === true);
    await run("document.querySelector('[data-action=\"open-whiteboard\"][data-number=\"1\"]').click(); true");
    await until(`state.view === 'whiteboard' && !state.openCard && wb.loaded === ${JSON.stringify(demo.card_id)}`, "the whiteboard from the number");
    check("and the number opens the whiteboard on it", (await run("inView(wb.pieces.find((piece) => piece.number === 1))")) === true);

    await run("navigate('files'); true");
    await until(`Boolean(document.querySelector('#files .file-row[data-file="${EXTRA}"]'))`, "Files again");
    await run(`document.querySelector('#files .file-row[data-file="${EXTRA}"]').click(); true`);
    await until("document.getElementById('image-notice')?.hidden === false", "why it cannot be shown");
    const failed = await run(`({ why: document.getElementById('image-notice').textContent, picture: Boolean(document.querySelector('#image-view img')), next: document.getElementById('image-next')?.disabled })`);
    check("an image that cannot be read says why in its place, and one can go on to the next", failed.why === "That image is no longer on its machine." && !failed.picture && failed.next === false, JSON.stringify(failed));
    await run("closeSheet(); true");
  } finally {
    await cdp("Page.removeScriptToEvaluateOnNewDocument", { identifier: extra.result.identifier });
  }
};
/** A machine's tile on Home, off, without projects or not paired, is minimised into the sidebar and brought back. */
checks.machines = async () => {
  const extra = await cdp("Page.addScriptToEvaluateOnNewDocument", { source: EXTRA_MACHINES });
  try {
    await openDemo();
    await until("document.querySelectorAll('.hub .machine-card').length === 3", "the three machine tiles");
    const tiles = { nas: "machine-nas", build: "machine-build", guest: "machine-guest" };
    const tile = (id) => `document.querySelector('.hub .machine-card[data-machine-id="${id}"]')`;
    const row = (id) => `document.querySelector('.nav-machine[data-machine-id="${id}"]')`;
    const states = await run(`[...document.querySelectorAll('.hub .machine-card')].map((tile) => tile.dataset.state).sort().join(' ')`);
    check("Home shows an offline, an empty and an unpaired machine", states === "empty offline unpaired", states);
    const buttons = await run(`[...document.querySelectorAll('.hub .machine-card .card-minimise')].map((button) => [button.dataset.action, button.dataset.machine, button.getAttribute('aria-label'), button.dataset.tip].join('|'))`);
    check("each tile has Minimise", buttons.length === 3 && buttons.every((line) => /^minimise\|[A-Z-]+\|Minimise\|Minimise$/.test(line)), JSON.stringify(buttons));
    await shot("machines-on-home");

    for (const id of Object.values(tiles)) {
      await run(`${tile(id)}.querySelector('.card-minimise').click(); true`);
      await until(`!${tile(id)} && Boolean(${row(id)})`, `the ${id} tile in the sidebar`);
    }
    check("all three left Home", (await run("document.querySelectorAll('.hub .machine-card').length")) === 0);
    const rows = await run(`({
      nas: [${row(tiles.nas)}.dataset.state, Boolean(${row(tiles.nas)}.querySelector('.dot.offline')), ${row(tiles.nas)}.dataset.action],
      build: [${row(tiles.build)}.dataset.state, ${row(tiles.build)}.querySelector('.state-badge')?.textContent ?? null],
      guest: [${row(tiles.guest)}.dataset.state, ${row(tiles.guest)}.querySelector('.state-badge, .dot') === null],
      chevrons: document.querySelectorAll('.nav-machine[data-action="bring-back"] .nav-chevron').length,
    })`);
    check("the offline one has its dot in the sidebar", rows.nas.join() === "offline,true,bring-back", JSON.stringify(rows));
    check("the empty one is green", rows.build.join() === "online,Online", JSON.stringify(rows));
    check("the unpaired one is neither", rows.guest.join() === "unpaired,true", JSON.stringify(rows));
    check("rows put away have nothing to collapse", rows.chevrons === 0, JSON.stringify(rows));
    const kept = await run("JSON.parse(localStorage.getItem('unimatrix.home-away')).sort().join(' ')");
    check("they are kept by machine", kept === "machine:machine-build machine:machine-guest machine:machine-nas", kept);
    await sleep(600);
    await shot("machines-in-sidebar");

    await reloadDemo();
    check("they stay away after a reload", (await run(`document.querySelectorAll('.hub .machine-card').length === 0 && Boolean(${row(tiles.nas)}) && Boolean(${row(tiles.build)}) && Boolean(${row(tiles.guest)})`)) === true);

    // Back by a press, and by a drag onto Home, as a project comes back.
    await run(`${row(tiles.nas)}.click(); true`);
    await until(`Boolean(${tile(tiles.nas)}) && !${row(tiles.nas)}`, "the NAS tile back on Home");
    check("a press brings a tile back", true);
    await sleep(500);
    // Below the projects and their agents, the side menu scrolls to it.
    await run(`${row(tiles.build)}.scrollIntoView({ block: 'nearest' }); true`);
    await dragFrom(await middleOf(`.nav-machine[data-machine-id="${tiles.build}"]`), await middleOf(".hub"));
    await until(`Boolean(${tile(tiles.build)}) && !${row(tiles.build)}`, "the BUILD-BOX tile back after the drag");
    check("a drag onto Home brings a tile back", true);
    await sleep(500);

    // A machine that gets a project loses its tile, and what was kept for it goes.
    {
      const project ={ id: "project-on-guest", name: "Backups", harness: "claude", machine_id: tiles.guest, machine_name: "GUEST-PC", online: true, last_seen: Math.floor(Date.now() / 1000), busy: false, access: "edit_folder" };
      await run(`window.extraProject = ${JSON.stringify(project)}; loadAll()`);
      await sleep(400);
      const left = await run("localStorage.getItem('unimatrix.home-away')");
      check("a machine with a project is no longer kept as away", left === null, left);
    }
  } finally {
    await cdp("Page.removeScriptToEvaluateOnNewDocument", { identifier: extra.result.identifier });
  }
};

/**
 * A project has as many agents as its folder could have terminals: each open conversation is one, with a tile of its
 * own on Home, named with its project and "#1" to "#3" while there is more than one. A click on its name renames it,
 * on its machine too, and an emptied name gives its number back. Two picked are both talked to, the other not, and a
 * phone lists a row for each.
 */
checks.many = async () => {
  await openDemo();
  await sleep(1200);
  const site = await run("state.projects.find((project) => project.name === 'Marketing Site').id");
  // Two more conversations in Marketing Site, whose agent is Codex, beside the one it has: three Codex agents at once.
  await run(`(async () => { for (let i = 0; i < 2; i++) await api('POST', '/v1/cards', { project_id: ${JSON.stringify(site)} }); await loadAll(); return true; })()`);
  await until(`document.querySelectorAll('.menu-agent[data-project-id="${site}"]').length === 3`, "three agents of one project in the side menu");
  // Each in the side menu, under its project.
  const entries = () => run(`[...document.querySelectorAll('.menu-agent[data-project-id="${site}"]')].map((entry) => ({
    key: entry.dataset.agent, card: entry.dataset.card, name: entry.textContent, harness: state.cards.find((card) => card.id === entry.dataset.card)?.harness ?? null, picked: entry.classList.contains('picked') }))`);
  const tiles = () => run(`[...document.querySelectorAll('.hub .project-card[data-project-id="${site}"]')].map((tile) => ({ card: tile.dataset.card, name: tile.querySelector('.agent-name').textContent }))`);
  const three = await entries();
  check("three conversations of one project are three agents in the side menu, #1 to #3, each with Codex",
    three.map((entry) => entry.name).join() === "Marketing Site #1,Marketing Site #2,Marketing Site #3" && three.every((entry) => entry.harness === "codex" && entry.key === entry.card), JSON.stringify(three));
  // Home shows the one with a reply not read; the two new ones, with nothing said in them, are in the side menu alone.
  const [first, second, third] = three.map((entry) => entry.card);
  check("Home shows the agent with a reply not read, not the new ones", (await tiles()).map((tile) => tile.card).join() === first, JSON.stringify(await tiles()));
  await shot("many-home");

  // Renamed in place on its card, at once, and on its machine.
  await run(`document.querySelector('.hub .project-card[data-card="${first}"] [data-action="rename"]').click(); true`);
  await until("document.activeElement?.id === 'agent-rename'", "the name's box");
  await shot("many-rename");
  await run("document.getElementById('agent-rename').select(); true");
  await cdp("Input.insertText", { text: "Reviewer" });
  await press("Enter");
  await until(`api('GET', '/v1/cards/${first}').then((detail) => detail.card.name === 'Reviewer')`, "the name on its machine");
  const renamed = await entries();
  check("a click on its name renames it at once, the others keep their numbers",
    renamed.map((entry) => entry.name).join() === "Reviewer,Marketing Site #2,Marketing Site #3" && (await tiles())[0]?.name === "Reviewer" && !(await run("Boolean(document.getElementById('agent-rename'))")), JSON.stringify(renamed));
  const head = await run(`openCard(${JSON.stringify(first)}).then(() => ({ place: document.getElementById('card-place')?.textContent, box: document.getElementById('message')?.placeholder }))`);
  check("its conversation is named so too", head.place === "Reviewer" && head.box === "Message Reviewer", JSON.stringify(head));
  // From its conversations' list, emptied, it has its project's name and number back.
  await run(`nameSheet(state.cards.find((card) => card.id === ${JSON.stringify(first)})); true`);
  await until("Boolean(document.getElementById('agent-name-input'))", "the Rename sheet");
  await run("document.getElementById('agent-name-input').value = ''; document.getElementById('agent-name-save').click(); true");
  await until(`api('GET', '/v1/cards/${first}').then((detail) => detail.card.name === null)`, "the name gone on its machine");
  await run("closeCard(); true");
  await until("!state.openCard", "Home again");
  check("emptied, its name is its project's and number again", (await entries()).map((entry) => entry.name).join() === "Marketing Site #1,Marketing Site #2,Marketing Site #3");
  // Its reply read, its card leaves Home once its conversation is left.
  check("its reply read, its card leaves Home once its conversation is left", (await tiles()).length === 0, JSON.stringify(await tiles()));

  // Picked in the side menu, then a second with Ctrl: both are talked to, under their own names.
  await run(`document.querySelector('.menu-agent[data-card="${first}"]').click(); true`);
  await run(`document.querySelector('.menu-agent[data-card="${third}"]').dispatchEvent(new MouseEvent('click', { bubbles: true, ctrlKey: true })); true`);
  const picked = await run(`({ ids: selectedIds(), to: [...document.querySelectorAll('#targets .target')].map((badge) => badge.textContent), box: document.getElementById('message').placeholder,
    entries: [...document.querySelectorAll('.menu-agent.picked')].map((entry) => entry.dataset.card) })`);
  check("two agents of one project are picked, each by its name", picked.ids.join() === [first, third].join() && picked.to.join() === "Marketing Site #1,Marketing Site #3"
    && picked.box === "Message Marketing Site #1 and Marketing Site #3" && picked.entries.join() === [first, third].join(), JSON.stringify(picked));
  await typeInto("message", "Run the tests");
  await run("document.getElementById('send').click(); true");
  const said = (id) => `api('GET', '/v1/cards/${id}').then((detail) => detail.messages.some((message) => message.role === 'reply' && message.text === 'Run the tests'))`;
  await until(`Promise.all([${said(first)}, ${said(third)}]).then((both) => both.every(Boolean))`, "the message in both conversations");
  check("Send reaches both, and not the one left out", !(await run(said(second))));
  await until(`[${JSON.stringify(first)}, ${JSON.stringify(third)}].every((id) => document.querySelector('.hub .project-card[data-card="' + id + '"]'))`, "both at work on Home");
  check("both come out onto Home as they work", true);
  await shot("many-picked");

  // A machine on a Bridge from before numbers no agents: they are still told apart, #1 to #3.
  const unnumbered = await run(`(() => {
    const cards = state.cards.filter((card) => card.project_id === ${JSON.stringify(site)} && card.stage !== 'history');
    const numbers = cards.map((card) => card.number);
    cards.forEach((card) => { delete card.number; });
    const names = cards.map((card) => agentLabel(card));
    cards.forEach((card, i) => { card.number = numbers[i]; });
    return names;
  })()`);
  check("agents from a Bridge without numbers are still told apart", new Set(unnumbered).size === 3 && unnumbered.every((name) => /^Marketing Site #[123]$/.test(name)), JSON.stringify(unnumbered));

  // An idle conversation resting off Home is back while its session is open in a terminal, as a terminal beside the
  // others would be, and has no Clear there, since its machine would bring it back.
  const count = `document.querySelectorAll('.hub .project-card[data-project-id="${site}"]').length`;
  await run(`(() => { rest([state.cards.find((one) => one.id === ${JSON.stringify(second)})]); paintMain(false); return true; })()`);
  await until(`${count} === 2`, "the resting conversation off Home");
  await run(`(() => {
    const card = state.cards.find((one) => one.id === ${JSON.stringify(second)});
    const standIn = window.invokeStandIn;
    window.invokeStandIn = async (command, args) => {
      const answer = await standIn(command, args);
      if (command !== "api" || args?.method !== "GET" || args.path !== "/v1/activity") return answer;
      return [...answer, { source: "terminal", project_id: card.project_id, project_name: card.project_name, harness: "codex", machine_id: card.machine_id,
        machine_name: card.machine_name, card_id: card.id, session_id: "term-codex", title: card.title, working: false, started_at: null, steps: [], now: Math.floor(Date.now() / 1000) }];
    };
    live.at = 0;
    return loadActivity().then(() => true);
  })()`);
  await until(`${count} === 3`, "its tile back while its terminal is open");
  const back = await run(`(() => {
    const tile = document.querySelector('.hub .project-card[data-card="${second}"]');
    return { status: tile?.querySelector('.status-text').textContent, clear: Boolean(tile?.querySelector('[data-action="clear"]')) };
  })()`);
  check("open in a terminal, a resting conversation has its tile, saying so, without Clear", back.status === "In a terminal" && !back.clear, JSON.stringify(back));

  // A phone lists a row for each agent.
  await cdp("Emulation.setDeviceMetricsOverride", { width: 390, height: 844, deviceScaleFactor: 2, mobile: true });
  try {
    await until("state.phone === true", "a phone");
    await sleep(400);
    const rows = await run(`[...document.querySelectorAll('#projects .home-row[data-project-id="${site}"]')].map((row) => row.querySelector('.agent-name').textContent).sort()`);
    check("a phone lists a row for each agent", rows.join() === "Marketing Site #1,Marketing Site #2,Marketing Site #3", JSON.stringify(rows));
    await shot("many-phone");
  } finally {
    await cdp("Emulation.clearDeviceMetricsOverride", {});
    await until("state.phone === false", "the desktop layout");
  }
};

/**
 * On a desktop with Answers aloud on, what one of a project's several agents says aloud is asked of its machine and
 * played, after its name as its tile shows it, without the page throwing. A line is cut at its natural breaks, and its
 * parts are asked for one ahead, until Skip or Mute ends it. An agent at work is read before the lists are, and once
 * more after its turn ended during a read.
 */
checks.narration = async () => {
  await openDemo();
  await sleep(1200);
  await run(`(() => {
    // The demo's machines have no voice: here they speak, each sentence a moment of silence.
    window.spoken = [];
    window.played = 0;
    const standIn = window.invokeStandIn;
    window.invokeStandIn = async (command, args) => {
      if (command === "voice_speak") {
        spoken.push({ text: args.text, voice: args.voice, lang: args.lang ?? null });
        return { rate: 24000, pcm: btoa(String.fromCharCode(...new Uint8Array(960))), voice: args.voice ?? "default" };
      }
      const answer = await standIn(command, args);
      return command === "api" && args?.method === "GET" && /^\\/v1\\/cards\\/[^/]+$/.test(args.path) ? { ...answer, voice_speaks: true } : answer;
    };
    const play = playPcm;
    playPcm = (...given) => { played++; return play(...given); };
    localStorage.setItem("unimatrix.answers-aloud", "on");
    state.voice = { ...(state.voice ?? {}), ready: true };
    return true;
  })()`);
  // Marketing Site is given a second agent, and its first is spoken to, as a recording is.
  const target = await run(`(async () => {
    const project = state.projects.find((one) => one.name === 'Marketing Site');
    const card = agentsOf(project).find((one) => one.stage === 'your_turn' && !one.ask);
    await api('POST', '/v1/cards', { project_id: project.id });
    await loadAll();
    return { id: card.id, agents: agentsOf(project).length, label: agentLabel(card, true) };
  })()`);
  check("the project has several agents", target.agents > 1, JSON.stringify(target));
  await run(`sendMessage(${JSON.stringify(target.id)}, 'Check the cart.\\n\\n' + TRANSCRIBED_NOTE)`);
  await until("spoken.some((line) => line.voice !== 'announcer') && played > 0", "the agent's line asked of its machine and played", 15000).catch(async (error) => {
    throw new Error(`${error.message}: ${JSON.stringify(await run("({ spoken, played, lines: speech.lines, sources: speech.sources.size, queue: speech.queue.length, voice: state.voice })"))}`);
  });
  const heard = await run("({ spoken, played })");
  check("the agent's line is asked of its machine and played, after its name in the announcer's voice",
    heard.spoken.some((line) => line.voice === "announcer" && line.text === `${target.label}.` && line.lang === "en") && heard.played > 0, JSON.stringify({ heard, target }));
  // A said message with a language tag passes that language through to voice_speak.
  await run(`(() => {
    hush();
    const project = state.projects.find((one) => one.name === 'Marketing Site');
    const card = agentsOf(project).find((one) => one.id === ${JSON.stringify(target.id)});
    hearSaid({ card, voice_speaks: true, messages: [{ role: 'said', text: 'Alle Tests sind bestanden.', lang: 'de', created_at: Date.now() / 1000 }] });
    return true;
  })()`);
  await until("spoken.some((line) => line.lang === 'de' && line.text.includes('Tests'))", "German said line forwarded with lang", 10000);
  const deHeard = await run("spoken.find((line) => line.lang === 'de')");
  check("a said message carries its language tag to voice_speak", deHeard?.lang === "de" && deHeard?.text === "Alle Tests sind bestanden.", JSON.stringify(deHeard));

  const cut = await run(`${JSON.stringify(CUT_LINES)}.map(([lang, line]) => partsOf(line, lang))`);
  const wrong = CUT_LINES.map(([lang, line, parts = line], index) => ({ lang, line, parts: parts.split(" | "), cut: cut[index] }))
    .filter((row) => JSON.stringify(row.parts) !== JSON.stringify(row.cut));
  const odd = await run("({ empty: partsOf(''), dash: partsOf('—'), long: partsOf('word '.repeat(150)) })");
  check("a line is cut at its natural breaks", wrong.length === 0 && odd.empty.length === 0 && odd.dash.length === 0
    && odd.long.length > 1 && odd.long.every((part) => part.length <= 500) && odd.long.join(" ") === "word ".repeat(150).trim(), JSON.stringify({ wrong, odd }));

  await run(`(${slowVoice})()`);
  const three = "The first part is short. The second part comes after it. The third part ends the line.";
  const other = "The other agent is done.";
  const parts = await run(`partsOf(${JSON.stringify(three)}, "en")`);
  const names = await run("voiceTest.speakers.map((project) => `${project.name}.`)");
  check("the line said here has three parts, and two agents can speak", parts.length === 3 && names.length === 2 && names[0] !== names[1], JSON.stringify({ parts, names }));
  const [first, second, third] = parts;
  const heardSoFar = () => run("voiceTest.heard.slice()");
  const said = (lines) => lines.filter((line) => !names.some((name) => line.endsWith(` ${name}`)));
  const allSaid = (what) => until("!speaking() && !speech.queue.length", what);

  await run(`voiceTest.say([[0, ${JSON.stringify(three)}]]); true`);
  await allSaid("the line said");
  const order = await heardSoFar();
  check("a line's parts are asked for and played in order, one ahead", JSON.stringify(order) === JSON.stringify([
    `ask ${first}`, `made ${first}`, `ask ${second}`, `play ${first}`, `made ${second}`, `ask ${third}`, `play ${second}`, `made ${third}`, `play ${third}`,
  ]), JSON.stringify(order));

  const ended = [];
  for (const [how, press] of [["Skip", "skipLine()"], ["Mute", "muteProject(voiceTest.speakers[0].id, true)"]]) {
    // Pressed while the first part is being made. The other agent's line waits behind it.
    const before = await run(`(() => { voiceTest.say([[0, ${JSON.stringify(three)}], [1, ${JSON.stringify(other)}]]); const before = voiceTest.heard.slice(); ${press}; return before; })()`);
    await until(`voiceTest.heard.includes(${JSON.stringify(`play ${other}`)})`, `the other agent's line after ${how}`);
    await allSaid(`the lines ended after ${how}`);
    // Long enough for the part on its way to have come, and for a next one to have been asked for.
    await sleep(600);
    const after = await heardSoFar();
    ended.push({ how, before, after, ok: JSON.stringify(before) === JSON.stringify([`ask ${first}`])
      && !after.some((line) => [`ask ${second}`, `ask ${third}`, `play ${first}`].includes(line)) });
  }
  await run("muteProject(voiceTest.speakers[0].id, false); true");
  check("Skip and Mute end a line between its parts", ended.every((one) => one.ok), JSON.stringify(ended));

  await run(`voiceTest.say([[0, ${JSON.stringify(three)}]]); true`);
  await allSaid("the line said once");
  await run("voiceTest.heard.length = 0; againLine(); true");
  await allSaid("the line said again");
  const again = await heardSoFar();
  check("Replay says every part again", JSON.stringify(said(again).filter((line) => line.startsWith("ask "))) === JSON.stringify(parts.map((part) => `ask ${part}`))
    && JSON.stringify(again.filter((line) => line.startsWith("play "))) === JSON.stringify([names[0], ...parts].map((part) => `play ${part}`)), JSON.stringify(again));

  // With its agent's name first, and without.
  const silent = [];
  for (const named of [true, false]) {
    await run(`voiceTest.say([[0, "—"], [0, ""], [0, ${JSON.stringify(other)}]], ${named}); true`);
    await until(`voiceTest.heard.includes(${JSON.stringify(`play ${other}`)}) && !speaking()`, "the line after one with nothing to say");
    silent.push(await run("({ heard: voiceTest.heard.slice(), lines: speech.lines, waiting: speech.queue.length })"));
  }
  check("a line with nothing to say lets the next one play", silent.every(({ heard, lines, waiting }) => lines === 0 && waiting === 0
    && JSON.stringify(said(heard)) === JSON.stringify([`ask ${other}`, `made ${other}`, `play ${other}`])), JSON.stringify(silent));

  const early = await run(`(${readsWhileListsAreSlow})()`);
  check("an agent at work is read before the lists are back", early.atOnce.includes(early.conversation)
    && early.order.indexOf(early.conversation) < early.order.findIndex((line) => line.startsWith("came ")), JSON.stringify(early));

  const last = await run(`(${turnEndsDuringARead})()`);
  check("the last words of a turn that ended during a read are still heard",
    last.underWay && JSON.stringify(last.reads) === JSON.stringify([1, 2, 2]) && last.asked === 1, JSON.stringify(last));
};

// Lines as they are cut before they are said: the language, the line, and its parts with | at each cut, left out where it stays whole.
const CUT_LINES = [
  ["en", "Ok, I'll check this. The way it works is simple.", "Ok, I'll check this. | The way it works is simple."],
  ["en", "Done. All twelve tests pass on Windows and Linux.", "Done. | All twelve tests pass on Windows and Linux."],
  ["en", "I looked at the cart code — the total ignores the coupon.", "I looked at the cart code, | the total ignores the coupon."],
  ["en", "The build—the new one—passed.", "The build, the new one, passed."],
  ["en", "The three files are changed; the tests come right after that.", "The three files are changed; | the tests come right after that."],
  ["en", "Here is what I will do next: three files change, and each gets a test.", "Here is what I will do next: | three files change, and each gets a test."],
  ["en", "I changed the cart, the coupon, the total and the receipt on both of the pages."],
  ["en", "When the coupon is applied twice in the same cart, the total goes below zero and the order fails.", "When the coupon is applied twice in the same cart, | the total goes below zero and the order fails."],
  ["en", "Version 0.8 of voice.js is out at 10:30, e.g. Robin has it. Shall I go on?", "Version 0.8 of voice.js is out at 10:30, e.g. Robin has it. | Shall I go on?"],
  ["en", "Dr. Robin met J. Robin in the U.S. Senate, i.e. Robin. Next one.", "Dr. Robin met J. Robin in the U.S. Senate, i.e. Robin. | Next one."],
  ["en", "No. See No. 5 on the list, it is done.", "No. | See No. 5 on the list, it is done."],
  ["en", "1. Check the cart. 2. Run the tests.", "1. Check the cart. | 2. Run the tests."],
  ["en", 'Robin said "Stop. Go home." and left the room.'],
  ["en", "Open 9–17 or 9 – 17... your choice."],
  ["en", "St. Robin Shop 2 finished its task."],
  ["de", "Wir treffen uns am 3. Dezember um 10:30 Uhr. Danach geht es weiter.", "Wir treffen uns am 3. Dezember um 10:30 Uhr. | Danach geht es weiter."],
  ["de", "Das betrifft z.B. Robin, d.h. Nr. 5 – der Rest ist fertig und läuft.", "Das betrifft z.B. Robin, d.h. Nr. 5, | der Rest ist fertig und läuft."],
  ["fr", "Ça marche ? Oui : tous les tests passent, même celui du panier.", "Ça marche ? | Oui : tous les tests passent, | même celui du panier."],
  ["fr", "Robin a dit « Stop. Attends. » et puis elle est partie."],
  ["es", "¿Listo? ¡Sí! El Sr. Robin ya lo tiene.", "¿Listo? | ¡Sí! El Sr. Robin ya lo tiene."],
  ["pt", "Terminei o carrinho — agora vou rodar os testes no Windows.", "Terminei o carrinho, | agora vou rodar os testes no Windows."],
];

/**
 * Runs in the page. From here a machine takes 200 ms to say a part, and `voiceTest.heard` keeps in order what is asked
 * for, made and played. A part plays for 50 ms without the page's own sound, which stays still until a real press. The
 * demo's agents say nothing meanwhile. `voiceTest.say` queues lines, each `[which speaker, text]`, and starts them, the
 * first speaker's name before its line only when `named`.
 */
async function slowVoice() {
  const heard = [], made = new Map();
  const standIn = window.invokeStandIn;
  window.invokeStandIn = async (command, args) => {
    if (command === "voice_speak") {
      heard.push(`ask ${args.text}`);
      await new Promise((done) => setTimeout(done, 200));
      const pcm = `sound ${made.size}`;
      made.set(pcm, args.text);
      heard.push(`made ${args.text}`);
      return { rate: 24000, pcm, voice: args.voice ?? "default" };
    }
    const answer = await standIn(command, args);
    return command === "api" && args?.method === "GET" && /^\/v1\/cards\/[^/]+$/.test(args.path) ? { ...answer, voice_speaks: false } : answer;
  };
  for (const machine of state.machines) speaksOn[machine.id] = false;
  playPcm = (context, pcm) => {
    heard.push(`play ${made.get(pcm)}`);
    const source = { stop() {} };
    speech.sources.add(source);
    setTimeout(() => { if (speech.sources.delete(source)) nextLine(); }, 50);
  };
  hush();
  speech.queue.length = 0;
  // Names still being fetched ahead would be asked for between the lines.
  while (preparingNames) await new Promise((done) => setTimeout(done, 50));
  nameClips.clear();
  const speakers = state.projects.filter((project) => !isMuted(project.id)).slice(0, 2);
  const say = (lines, named = false) => {
    hush();
    heard.length = 0;
    speech.said = null;
    speech.speaker = named ? null : speakers[lines[0][0]].name;
    speech.queue.splice(0, speech.queue.length, ...lines.map(([who, text]) => (
      { cardId: null, projectId: speakers[who].id, name: speakers[who].name, text, lang: "en", queuedAt: Date.now() })));
    nextLine();
  };
  window.voiceTest = { heard, speakers, say };
}

/**
 * Runs in the page. With a conversation's agent at work and read a moment ago, everything is read while the lists take
 * 1.5 s: `order` is what was asked for and which lists came, and `atOnce` what was asked for before anything else ran,
 * which the regular look at a working conversation cannot be part of.
 */
async function readsWhileListsAreSlow() {
  const wait = (ms) => new Promise((done) => setTimeout(done, ms));
  const id = state.cards.find((card) => card.stage !== "history" && !card.terminal && !card.room_id && !card.ask && card.id !== state.detail?.card.id).id;
  const atWork = (card) => (card.id === id ? { ...card, stage: "running", ask: null } : card);
  const order = [];
  let slow = false;
  const standIn = window.invokeStandIn;
  window.invokeStandIn = async (command, args) => {
    const path = command === "api" && args?.method === "GET" ? args.path : null;
    if (path) order.push(`ask ${path}`);
    const answer = await standIn(command, args);
    if (path === `/v1/cards/${id}`) return { ...answer, card: atWork(answer.card) };
    if (!["/v1/cards", "/v1/projects", "/v1/machines"].includes(path)) return answer;
    if (slow) await wait(1500);
    order.push(`came ${path}`);
    return path === "/v1/cards" ? answer.map(atWork) : answer;
  };
  try {
    while (loading.now) await loading.now;
    state.cards = state.cards.map(atWork);
    followConversations();
    while (loading.now || following.get(id).asking) await wait(20);
    following.get(id).at = Date.now();
    order.length = 0;
    slow = true;
    const all = loadAll();
    const atOnce = order.slice();
    await all;
    return { conversation: `ask /v1/cards/${id}`, atOnce, order };
  } finally {
    window.invokeStandIn = standIn;
  }
}

/**
 * Runs in the page, after `slowVoice`. A conversation's turn ends, with a last line said aloud, while a read of it that
 * set out before is under way. That read comes after 600 ms, and not before the lists, without the line. `reads` is how
 * often the conversation had been asked for once the lists were back (`underWay` says its read was still out), once the
 * next look had been answered, and after one more look. `asked` is how often its line was asked of the machine's voice.
 */
async function turnEndsDuringARead() {
  const wait = (ms) => new Promise((done) => setTimeout(done, ms));
  // The lists as they are, without what an earlier check made of them.
  while (loading.now) await loading.now;
  await loadAll();
  const { id } = state.cards.find((card) => card.stage === "your_turn" && !card.terminal && !card.room_id && !card.ask && !agentWorking(card)
    && !isMuted(card.project_id, card.id) && card.id !== state.detail?.card.id);
  const line = { role: "said", text: "The total counts the coupon now.", lang: "en", created_at: Date.now() / 1000 };
  let ended = false, asks = 0, listsBack;
  const lists = new Promise((done) => { listsBack = done; });
  const asItIs = (card, over) => (card.id === id ? { ...card, stage: over ? "your_turn" : "running", ask: null } : card);
  const standIn = window.invokeStandIn;
  window.invokeStandIn = async (command, args) => {
    const path = command === "api" && args?.method === "GET" ? args.path : null;
    if (path === "/v1/cards") return (await standIn(command, args)).map((card) => asItIs(card, ended));
    if (path !== `/v1/cards/${id}`) return standIn(command, args);
    // What the conversation held when it was asked for.
    const over = ended;
    asks++;
    const answer = await standIn(command, args);
    if (!over) await Promise.all([wait(600), lists]);
    return { ...answer, card: asItIs(answer.card, over), voice_speaks: true, messages: over ? [...answer.messages, line] : answer.messages };
  };
  const answered = async () => { while (following.get(id).asking) await wait(20); };
  try {
    while (loading.now) await loading.now;
    voiceTest.heard.length = 0;
    state.cards = state.cards.map((card) => asItIs(card, false));
    // Read as one just seen at work is.
    following.delete(id);
    asks = 0;
    const all = loadAll();
    ended = true;
    await all;
    const underWay = following.get(id).asking;
    const reads = [asks];
    listsBack();
    await answered();
    followConversations();
    await answered();
    reads.push(asks);
    followConversations();
    reads.push(asks);
    for (const since = Date.now(); Date.now() - since < 5000 && !voiceTest.heard.includes(`play ${line.text}`);) await wait(50);
    return { underWay, reads, asked: voiceTest.heard.filter((one) => one === `ask ${line.text}`).length };
  } finally {
    listsBack();
    window.invokeStandIn = standIn;
  }
}

/**
 * The button beside the usage rings mutes everything: it ends what plays and drops what waits, and until it is pressed
 * again no line and no notice sound plays, also after a reload. What was said meanwhile stays as text, an agent's own
 * switch stays as it is, and a voice tried in a project's sheet still plays.
 */
checks.mute = async () => {
  // Answers aloud on, with the stand-in voice, the notes of the notice sound counted, and what is sent kept.
  const listen = () => run(`(async () => {
    localStorage.setItem("unimatrix.answers-aloud", "on");
    state.voice = { ready: true };
    await (${slowVoice})();
    const card = state.cards.find((one) => one.stage === "your_turn" && !one.terminal && !one.room_id && !one.ask && !agentWorking(one) && !agentMuted(one.project_id));
    window.muteTest = { notes: 0, sent: [], card };
    const make = AudioContext.prototype.createOscillator, standIn = window.invokeStandIn;
    AudioContext.prototype.createOscillator = function () { muteTest.notes++; return make.call(this); };
    window.invokeStandIn = (command, args) => { if (command === "send_instruction") muteTest.sent.push(args.text); return standIn(command, args); };
    return true;
  })()`);
  // An agent says a line and both notice sounds are due, in one moment: whether the line plays or waits, and the notes made.
  const stir = (text) => run(`(() => {
    const before = muteTest.notes;
    hearSaid({ card: muteTest.card, voice_speaks: true, messages: [{ role: "said", text: ${JSON.stringify(text)}, lang: "en", created_at: Date.now() / 1000 }] });
    const line = speaking() || speech.queue.length > 0;
    playNotice();
    playDone();
    return { line, notes: muteTest.notes - before };
  })()`);
  const played = (text) => until(`voiceTest.heard.includes(${JSON.stringify(`play ${text}`)}) && !speaking()`, `"${text}" played`);
  const typed = () => run("(() => { muteTest.sent.length = 0; speaksOn[muteTest.card.machine_id] = true; sendMessage(muteTest.card.id, 'Check the cart.'); return muteTest.sent[0]?.endsWith(LISTENING_NOTE) ?? null; })()");
  const look = () => run("(() => { const button = document.querySelector('.account #mute-all'); return [button.getAttribute('aria-label'), button.getAttribute('aria-pressed'), button.classList.contains('on'), button.dataset.tip].join(); })()");
  const on = "Mute everything,false,false,Mute everything", off = "Mute everything,true,true,Unmute";

  await openDemo();
  await listen();
  const before = { look: await look(), ...await stir("Heard before.") };
  await played("Heard before.");
  check("with the sound on, a line and both notice sounds play", before.look === on && before.line && before.notes === 4, JSON.stringify(before));

  // Pressed while one line plays and another waits.
  const pressed = await run(`(() => {
    voiceTest.say([[0, "This one is cut off."], [1, "This one waits."]]);
    const was = [speaking(), speech.queue.length];
    document.getElementById("mute-all").click();
    return { was, now: [speaking(), speech.queue.length], again: Boolean(replayable()), agents: document.querySelectorAll(".card-mute.on").length };
  })()`);
  check("a press ends the line playing, drops the one waiting, and leaves each agent's own switch as it is",
    JSON.stringify(pressed) === JSON.stringify({ was: [true, 1], now: [false, 0], again: false, agents: 0 }) && (await look()) === off, JSON.stringify({ pressed, look: await look() }));
  await shotOf("mute-all", ".account", { pad: 6, scale: 4 });
  const muted = { ...await stir("Said while muted."), listening: await typed() };
  check("muted, no line and no notice sound plays, and a typed message does not say its sender is listening",
    !muted.line && muted.notes === 0 && muted.listening === false, JSON.stringify(muted));
  await run("sampleVoice(state.projects[0]); true");
  await played("This is how I sound.");
  // One agent's project is muted by itself meanwhile.
  const alone = await run("(() => { const { id } = state.projects.find((project) => project.id !== muteTest.card.project_id); muteProject(id, true); return id; })()");

  await reloadDemo();
  await listen();
  const reloaded = { look: await look(), ...await stir("Said after the reload.") };
  check("it is still muted after a reload", reloaded.look === off && !reloaded.line && reloaded.notes === 0, JSON.stringify(reloaded));

  await run("document.getElementById('mute-all').click(); true");
  const after = { look: await look(), ...await stir("Heard again.") };
  await played("Heard again.");
  Object.assign(after, { listening: await typed(), ...await run(`({ missed: voiceTest.heard.filter((line) => line.includes("Said ")), alone: isMuted(${JSON.stringify(alone)}) })`) });
  check("pressed again, new lines and notice sounds play, what was said meanwhile does not, and an agent muted by itself stays muted",
    after.look === on && after.line && after.notes === 4 && after.listening === true && after.missed.length === 0 && after.alone === true, JSON.stringify(after));
};

/**
 * Gemini (Antigravity's `agy`) is an agent program like the others: its card shows Google's mark, named
 * in the tooltip, and Settings has a row to pick its model, next to Claude Code's and Codex's.
 */
checks.agents = async () => {
  await openDemo();
  // Once the cards have come out of the orb.
  await sleep(1500);
  await shot("agents-home");
  // A card names its agent program in its sheet, which a right click opens, and in its name's tooltip. The demo's
  // Gemini project has nothing going on, so it is in the sidebar's list, whose row names it too.
  const gemini = await run("state.projects.find((project) => project.harness === 'agy')");
  await run(`openCardFacts(state.projects.find((project) => project.id === ${JSON.stringify(gemini.id)})); true`);
  await until("Boolean(document.getElementById('card-facts'))", "the Gemini project's sheet");
  const agent = await run("[...document.querySelectorAll('#card-facts .fact')].map((fact) => [fact.querySelector('.fact-label').textContent, fact.querySelector('.fact-value').textContent]).find(([label]) => label === 'Agent')?.[1] ?? null");
  const tip = await run(`(document.querySelector('.hub .project-card[data-project-id="${gemini.id}"] .agent-name') ?? document.querySelector('.sidebar .nav-item.project[data-project-id="${gemini.id}"]')).dataset.tip`);
  check("a Gemini project's sheet and tooltip name its agent Gemini", agent === "Gemini" && tip.includes("Gemini"), JSON.stringify({ agent, tip }));
  await run("closeSheet(); true");
  await run("showSettings('agents'); true");
  await until("Boolean(document.getElementById('model-agy'))", "Gemini's model row");
  const row = await run(`(() => {
    const picker = document.getElementById('model-agy');
    return { label: picker.closest('.setting-row').querySelector('.setting-label').textContent, shown: picker.textContent.trim(), rows: [...document.querySelectorAll('#model-settings .setting-label')].map((label) => label.textContent) };
  })()`);
  check("Settings has a Gemini row that leaves its model to the Bridge", row.label === "Gemini" && row.shown === "Default model", JSON.stringify(row));
  check("next to Claude Code and Codex, above the row that reads the models again", row.rows.join(",") === "Claude Code,Codex,Gemini,Models", JSON.stringify(row));
  const execSettings = await run(`(async () => {
    const hasClaudeEffort = Boolean(document.getElementById('effort-claude'));
    const hasCodexEffort = Boolean(document.getElementById('effort-codex'));
    const hasAgyEffort = Boolean(document.getElementById('effort-agy'));
    await chooseEffort('claude', 'xhigh');
    return {
      hasClaudeEffort, hasCodexEffort, hasAgyEffort,
      claudeEffort: state.session?.efforts?.claude ?? null,
      claudeEffortShown: document.getElementById('effort-claude')?.textContent?.trim() ?? null,
      hasRoleSettings: Boolean(document.getElementById('role-settings')),
    };
  })()`);
  check("Settings exposes reasoning pickers for Claude/Codex (not Gemini), supports Claude Extra high, and has no unwired role rows",
    execSettings.hasClaudeEffort && execSettings.hasCodexEffort && !execSettings.hasAgyEffort
    && execSettings.claudeEffort === "xhigh" && execSettings.claudeEffortShown === "Extra high" && !execSettings.hasRoleSettings,
    JSON.stringify(execSettings));
  // Board card sheet lets the owner override harness, model and reasoning per card without secondary labels.
  await run("navigate('board'); true");
  await until("Boolean(document.querySelector('.lane .task'))", "Board loaded");
  const cardRunner = await run(`(async () => {
    const task = (board.tasks ?? []).find((t) => t.lane === 'todo' || t.lane === 'ideas');
    openTask(task);
    await new Promise((r) => setTimeout(r, 80));
    const hasRunner = Boolean(document.getElementById('task-runner') && document.getElementById('task-run-harness'));
    const hasSecondaryLabel = Boolean(document.querySelector('.task-runner-label'));
    await changeTask(task, { run_harness: 'codex', run_model: 'gpt-6.1-sol', run_effort: 'high' });
    const updated = board.tasks.find((t) => t.id === task.id);
    closeSheet();
    return { hasRunner, hasSecondaryLabel, run_harness: updated?.run_harness, run_model: updated?.run_model, run_effort: updated?.run_effort };
  })()`);
  check("Board card sheet exposes clean override pickers without secondary labels and saves overrides",
    cardRunner.hasRunner && !cardRunner.hasSecondaryLabel && cardRunner.run_harness === "codex" && cardRunner.run_model === "gpt-6.1-sol" && cardRunner.run_effort === "high",
    JSON.stringify(cardRunner));
  await run("showSettings('agents'); true");
  await until("Boolean(document.getElementById('model-settings'))", "back on Settings");
  await run("document.getElementById('model-settings').scrollIntoView({ block: 'center' }); true");
  await shot("agents-settings");

  // Home & sidebar multi-agent fixes: pinned harness before session_id, no Thinking leak on idle first tile,
  // same-project spawned_by tree nesting, and auto-resting idle spawned children off Home.
  await run("navigate('home'); true");
  await until("Boolean(document.getElementById('projects'))", "back on Home");
  const tree = await run(`(() => {
    const project = state.projects.find((p) => p.harness === 'codex') ?? state.projects[0];
    const now = Math.floor(Date.now() / 1000);
    const parentId = '00000000-0000-4000-8000-000000000101';
    const childId = '00000000-0000-4000-8000-000000000102';
    project.harness = 'codex';
    project.busy = true;
    state.cards = state.cards.filter((c) => c.project_id !== project.id);
    state.activity = state.activity.filter((a) => a.project_id !== project.id);
    state.cards.push(
      {
        id: parentId, project_id: project.id, machine_id: project.machine_id, project_name: project.name,
        machine_name: project.machine_name, machine_last_seen: now, harness: 'claude', title: 'Parent agent',
        stage: 'your_turn', outcome: null, session_id: 'sess-parent', last_agent_message: 'Waiting for review.',
        updated_at: now, current_instruction: null, terminal: false, ask: null, room_id: null, task_end: null,
        number: 1, name: null, whiteboard: true,
      },
      {
        id: childId, project_id: project.id, machine_id: project.machine_id, project_name: project.name,
        machine_name: project.machine_name, machine_last_seen: now, harness: 'claude', title: 'Spawned reviewer',
        stage: 'running', outcome: null, session_id: null, last_agent_message: null,
        updated_at: now + 1, current_instruction: null, terminal: false, ask: null, room_id: null, task_end: null,
        number: 2, name: null, spawned_by: parentId, whiteboard: true,
      },
    );
    paintSidebar();
    paintMain(false);
    const parentCard = document.querySelector('.hub .project-card[data-card="' + parentId + '"]');
    // On Home the child is a row at the foot of its parent's card, with no card of its own.
    const childRow = document.querySelector('.hub .project-card[data-card="' + parentId + '"] .child-row[data-card="' + childId + '"]');
    const menuIds = [...document.querySelectorAll('.sidebar .menu-agent[data-project-id="' + project.id + '"]')].map((el) => ({
      id: el.dataset.card, depth: el.dataset.depth ?? '0', spawnedBy: el.dataset.spawnedBy ?? null,
    }));
    const whileRunning = {
      parentState: parentCard?.dataset.state,
      parentStatus: parentCard?.querySelector('.card-head .status-text')?.textContent.trim(),
      childHarness: childRow?.dataset.harness,
      childMark: childRow?.querySelector('.harness-mark')?.dataset.harness,
      childSpawnedBy: childRow?.dataset.spawnedBy ?? null,
      childEmbedded: Boolean(childRow) && !document.querySelector('.hub .project-card[data-card="' + childId + '"]'),
      menuIds,
    };
    // Once the spawned child finishes and goes idle, it rests off Home while staying nested in the sidebar.
    state.cards.find((c) => c.id === childId).stage = 'your_turn';
    state.cards.find((c) => c.id === childId).last_agent_message = 'Looks good.';
    project.busy = false;
    paintSidebar();
    paintMain(false);
    return {
      whileRunning,
      afterIdleOnHome: Boolean(document.querySelector('.hub .project-card[data-card="' + childId + '"], .hub .child-row[data-card="' + childId + '"]')),
      afterIdleInMenu: document.querySelector('.sidebar .menu-agent[data-card="' + childId + '"]')?.dataset.depth ?? null,
    };
  })()`);
  check("idle first tile stays Ready (not Thinking) while sibling runs and project.busy is true",
    tree.whileRunning.parentState === "ready" && tree.whileRunning.parentStatus === "Ready", JSON.stringify(tree));
  check("newly spawned card shows its pinned harness immediately before session_id arrives",
    tree.whileRunning.childHarness === "claude" && tree.whileRunning.childMark === "claude", JSON.stringify(tree));
  check("same-project spawned child nests under parent: depth 1 in the sidebar, a row in its parent's card on Home",
    tree.whileRunning.childEmbedded
    && tree.whileRunning.childSpawnedBy === "00000000-0000-4000-8000-000000000101"
    && tree.whileRunning.menuIds.length === 2
    && tree.whileRunning.menuIds[1].depth === "1", JSON.stringify(tree));
  check("idle spawned child rests off Home automatically while staying nested in the sidebar",
    !tree.afterIdleOnHome && tree.afterIdleInMenu === "1", JSON.stringify(tree));
};

// Exercise the real sidebar, nested Home tiles and phone rows in a single paint cycle.
function speakerSnapshots(ids) {
  const cards = state.cards;
  const { said, lines } = speech;
  const director = cards.find(card => card.id === ids.director);
  const agent = cards.find(card => card.id === ids.agent);
  const children = Array.from({ length: 9 }, (_, i) => ({
    ...agent, id: "speaker-child-" + i, number: i + 1, name: null, stage: "running", director_agent: true,
  }));
  const child = children[4];
  const past = { ...child, id: "speaker-history", stage: "history" };
  try {
    state.cards = [...cards.filter(card => card.project_id !== ids.project), director, ...children, past];
    paintSidebar();
    paintMain(false);
    const orbs = [...document.querySelectorAll(".sidebar .mini-orb, .hub .mini-orb")]
      .filter(orb => orb.dataset.orbProject === ids.project);
    const tiles = [...document.querySelectorAll(".hub .project-card")].filter(tile => tile.dataset.projectId === ids.project);
    const read = (cardId, active = true) => {
      speech.said = active ? { cardId, projectId: ids.project, name: agentLabel(past, true) } : null;
      speech.lines = active ? 1 : 0;
      paintMoods();
      layoutLights();
      return {
        orbs: orbs.filter(orb => orb.dataset.mood === "speaking").map(orb => orb.dataset.orbCard),
        tiles: tiles.filter(tile => tile.classList.contains("speaking")).map(tile => tile.dataset.card),
        rows: [...document.querySelectorAll(".hub .child-row.speaking")].map(row => row.dataset.card),
        routes: tiles.filter(tile => lights.lines.get(tile.dataset.agent)?.classList.contains("speaking")).map(tile => tile.dataset.card),
      };
    };
    return {
      phone: state.phone, same: agentLabel(past, true) === agentLabel(child, true),
      sidebar: orbs.filter(orb => orb.closest(".sidebar")).length,
      rows: document.querySelectorAll(".hub .child-row[data-spawned-by='" + ids.director + "']").length,
      missing: read(past.id), visible: read(child.id), room: read(null), stopped: read(null, false),
      child: child.id, host: state.phone ? child.id : director.id,
    };
  } finally {
    state.cards = cards;
    Object.assign(speech, { said, lines });
    paintSidebar();
    paintMain(false);
    paintMoods();
    layoutLights();
  }
}

/**
 * On a desktop's Home an agent another one started is a row at the foot of its parent's card: its small orb, its mark,
 * its name and what it is doing, its board card's title under them, and no line to the orb of its own. Its voice and
 * picking light the row alone, and its light goes along the line of its parent's card, which takes their colour. A click
 * opens its conversation, and a plan its Director holds keeps it a row. It has a card of its own while it waits for the
 * user. Its parent's card is on Home as long as it is there itself, also while the parent is at rest. One started by a
 * row is a row in the same card.
 */
checks.nesting = async () => {
  const fixture = await cdp("Page.addScriptToEvaluateOnNewDocument", { source: FIXTURE });
  try {
    await cdp("Emulation.setDeviceMetricsOverride", { width: 1400, height: 820, deviceScaleFactor: 1, mobile: false });
    await openDemo();
    // The demo's Admin Dashboard Director (D) and the agent it started (A), whose plan is kept here at once: the demo's
    // Director proceeds it after a while.
    const ids = await run(`(() => {
      const project = state.projects.find((one) => one.name === "Admin Dashboard");
      const director = state.cards.find((card) => card.project_id === project.id && isDirector(card) && card.stage !== "history");
      const agent = state.cards.find((card) => card.project_id === project.id && card.spawned_by === director?.id && card.stage !== "history");
      window.nestPlan = agent?.ask ?? null;
      return { project: project.id, machine: project.machine_id, machineName: project.machine_name, harness: project.harness,
        director: director?.id ?? null, agent: agent?.id ?? null, plan: agent?.ask?.kind ?? null };
    })()`);
    check("the demo's Admin Dashboard Director has an agent it started, with a plan", Boolean(ids.director && ids.agent) && ids.plan === "plan", JSON.stringify(ids));
    const [P, D, A] = [ids.project, ids.director, ids.agent].map((id) => JSON.stringify(id));
    const CARD_D = `.hub .project-card[data-card="${ids.director}"]`;
    const CARD_A = `.hub .project-card[data-card="${ids.agent}"]`;
    const ROW = `${CARD_D} .child-row[data-card="${ids.agent}"]`;
    // Both are pinned against the demo's own timers, which run A and give it a secret: `window.nest` lays each one's stage
    // and asks over the demo's, and `window.runs` names whose runs are under way, each on one step.
    await run(`(() => {
      const ids = ${JSON.stringify(ids)};
      const at = Math.floor(Date.now() / 1000);
      window.nest = {};
      window.runs = [];
      const over = (card) => (window.nest[card.id] ? { ...card, ...window.nest[card.id] } : card);
      const runOf = (id) => ({ source: "run", project_id: ids.project, project_name: "Admin Dashboard", harness: ids.harness, machine_id: ids.machine,
        machine_name: ids.machineName, card_id: id, session_id: null, title: null, working: true, started_at: at - 60, now: Math.floor(Date.now() / 1000), carrying: false,
        steps: [{ text: id === ids.director ? "Searching the board for the export card" : "Reading admin/orders/export.ts", at: at - 5 }] });
      window.fixture = {
        cards: (cards) => cards.map(over),
        card: (detail) => (detail?.card ? { ...detail, card: over(detail.card) } : detail),
        activity: (items) => [...items.filter((item) => item.project_id !== ids.project), ...window.runs.map(runOf)],
      };
      return true;
    })()`);
    // How D and A stand next, read again, then drawn with their lines.
    const stage = async (director, agent, runs, ready, what) => {
      await run(`(() => {
        const plan = window.nestPlan;
        window.nest = { [${D}]: ${director}, [${A}]: ${agent} };
        window.runs = ${JSON.stringify(runs)};
        return true;
      })()`);
      await run("loadAll()");
      await run("live.at = 0; loadActivity()");
      await until(ready, what);
      await sleep(500);
    };
    const RUNNING = `{ stage: "running", ask: null, ask_with: null }`;
    const RESTING = `{ stage: "your_turn", ask: null, ask_with: null }`;
    const look = () => run(`(() => {
      const card = document.querySelector(${JSON.stringify(CARD_D)});
      const own = document.querySelector(${JSON.stringify(CARD_A)});
      const row = document.querySelector(${JSON.stringify(ROW)});
      const box = (node) => (node ? node.getBoundingClientRect() : null);
      const middle = (node) => (node ? Math.round(box(node).top + box(node).height / 2) : null);
      return {
        director: card ? { state: card.dataset.state, status: card.querySelector('.card-head .status-text')?.textContent ?? null, picked: card.classList.contains('picked'),
          proceed: Boolean(card.querySelector('[data-action="proceed"]')), busy: card.hasAttribute('data-busy') } : null,
        own: own ? { state: own.dataset.state, depth: own.dataset.depth ?? null, proceed: Boolean(own.querySelector('[data-action="proceed"]')) } : null,
        rows: document.querySelectorAll(${JSON.stringify(`.hub .child-row[data-card="${ids.agent}"]`)}).length,
        row: row ? {
          agent: row.dataset.agent, spawnedBy: row.dataset.spawnedBy ?? null, state: row.dataset.state, name: row.dataset.name ?? null, label: row.getAttribute('aria-label'),
          harness: row.dataset.harness ?? null, heldBy: row.dataset.heldBy ?? null, picked: row.classList.contains('picked'),
          orbs: [...row.querySelectorAll('.mini-orb')].map((orb) => [orb.dataset.orbCard ?? null, orb.dataset.mood]), marks: row.querySelectorAll('.harness-mark').length,
          status: row.querySelector('.card-status .status-text')?.textContent ?? null, weight: getComputedStyle(row.querySelector('.card-status')).fontWeight,
          extras: row.matches('[data-action]') || Boolean(row.querySelector('[data-action], .card-acts, .card-words')),
          title: row.querySelector('.child-task')?.textContent ?? null, titleTop: Math.round(box(row.querySelector('.child-task'))?.top ?? 0), nameFoot: Math.round(box(row.querySelector('.child-name')).bottom),
          height: Math.round(box(row).height), nameHeight: Math.round(box(row.querySelector('.child-name')).height),
          nameMiddle: middle(row.querySelector('.child-name')), statusMiddle: middle(row.querySelector('.card-status .status-text')),
        } : null,
        lines: document.querySelectorAll('.lights .line').length, cards: document.querySelectorAll('.hub .project-card[data-agent]').length,
        routes: { director: lights.routes.has(${D}), agent: lights.routes.has(${A}) },
      };
    })()`);

    // 1. Both at work: A is a row in D's card, and D's card says only what D does.
    await stage(RUNNING, RUNNING, [ids.director, ids.agent],
      `document.querySelector(${JSON.stringify(`${ROW} .status-text`)})?.textContent === "Reading a file…" && document.querySelector(${JSON.stringify(`${CARD_D} .card-head .status-text`)})?.textContent === "Searching the project…"`,
      "the agent as a row at work in its Director's card");
    const working = await look();
    check("at work under its Director at work, the agent is a row in the Director's card, with no card of its own",
      Boolean(working.director) && !working.own && working.rows === 1 && Boolean(working.row), JSON.stringify(working));
    check("the row is the agent's: its key, who started it, at work, named and labelled Admin Dashboard Agent #1, with its agent program",
      working.row?.agent === ids.agent && working.row.spawnedBy === ids.director && working.row.state === "working"
        && working.row.name === "Admin Dashboard Agent #1" && working.row.label === "Admin Dashboard Agent #1" && Boolean(working.row.harness), JSON.stringify(working.row));
    check("it has one small orb, its own, at work, and one mark",
      working.row?.orbs.length === 1 && working.row.orbs[0][0] === ids.agent && ["working", "thinking"].includes(working.row.orbs[0][1]) && working.row.marks === 1, JSON.stringify(working.row));
    check("it reads what it does, Reading a file…, in the status's plain weight, with no button, decision or words of a card",
      working.row?.status === "Reading a file…" && working.row.weight === "400" && !working.row.extras, JSON.stringify(working.row));
    check("its name and its status are side by side on one line, its board card's title on a second under them, no higher than 64 px in all",
      working.row?.title === "Export orders as a spreadsheet" && working.row.titleTop >= working.row.nameFoot - 2 && working.row.height > 44 && working.row.height <= 64
        && working.row.nameHeight < 24 && Math.abs(working.row.nameMiddle - working.row.statusMiddle) <= 3, JSON.stringify(working.row));
    check("the Director's card reads its own step, with no one more at work, no With and no Proceed, and its line pulses",
      working.director?.status === "Searching the project…" && working.director.state === "working" && !working.director.proceed && working.director.busy, JSON.stringify(working.director));
    check("busy rows share one working route and dial arc per parent", await run(`
      lights.lines.get(${D}).classList.contains('working') && !lights.trails.has(${A})
      && orbs.dock.orb.workers === document.querySelectorAll('.hub .project-card[data-agent][data-busy]:not(.offline)').length`));
    await shot("nesting-home");
    await shotOf("nesting-card", CARD_D, { scale: 3 });
    await shotOf("nesting-row", ROW, { scale: 4 });

    // 2. One line, to the Director's card.
    check("one line runs to the Director's card and none to the row, a line for each card",
      working.routes.director && !working.routes.agent && working.lines === working.cards, JSON.stringify({ routes: working.routes, lines: working.lines, cards: working.cards }));

    // 3. Light goes by the card the row is in, and the voice lights the row.
    const found = await run(`(() => {
      const row = document.querySelector(${JSON.stringify(ROW)});
      return { tile: tileElement(${A}) === row, host: cardElement(${P}, ${A})?.closest('.hub .project-card')?.dataset.card ?? null };
    })()`);
    check("the agent's tile is its row, and light to or from it runs along the Director's card's line", found.tile && found.host === ids.director, JSON.stringify(found));
    // Its voice, as a line it says plays, until the lines are drawn again a frame later; then quiet again.
    const spoken = await run(`(async () => {
      speech.said = { cardId: ${A}, projectId: ${P}, name: "Admin Dashboard Agent #1" };
      speech.lines = 1;
      repaintOrb();
      await new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(done)));
      const seen = { orb: document.querySelector(${JSON.stringify(`${ROW} .mini-orb`)})?.dataset.mood ?? null,
        green: lights.lines.get(${D}).matches(".working.speaking") && lights.trails.get(${D})?.path.matches(".speaking"),
        row: document.querySelector(${JSON.stringify(ROW)})?.classList.contains('speaking') ?? null,
        director: document.querySelector(${JSON.stringify(CARD_D)})?.classList.contains('speaking') ?? null,
        directorOrb: document.querySelector(${JSON.stringify(`${CARD_D} .card-head > .mini-orb`)})?.dataset.mood ?? null };
      speech.said = null;
      speech.lines = 0;
      repaintOrb();
      return seen;
    })()`);
    await sleep(200);
    check("while the agent speaks, its row is lit and its small orb speaks, and of the Director's card only the line is green",
      spoken.orb === "speaking" && spoken.row === true && spoken.director === false && spoken.green && spoken.directorOrb !== "speaking", JSON.stringify(spoken));

    // 4. Picking: the row alone is blue, and so is the card's line; Ctrl adds it to the Director without opening it.
    await run(`selectProject(${A}); true`);
    await sleep(200);
    const picked = await look();
    const line = await run(`lights.lines.get(${D})?.matches('.working.picked') && lights.trails.get(${D})?.path.matches('.picked')`);
    check("picked, the row is blue and the Director's card is not, and the card's line is blue",
      picked.row?.picked && !picked.director?.picked && line === true, JSON.stringify({ row: picked.row?.picked, director: picked.director?.picked, line }));
    await shotOf("nesting-picked", CARD_D, { scale: 3 });
    await run(`selectProject(${D}); document.querySelector(${JSON.stringify(ROW)}).dispatchEvent(new MouseEvent("click", { bubbles: true, cancelable: true, ctrlKey: true })); true`);
    await sleep(200);
    const both = await look();
    const opened = await run("state.openCard");
    check("Ctrl on the row adds the agent to the Director picked, and opens nothing",
      both.row?.picked && both.director?.picked && opened === null, JSON.stringify({ row: both.row?.picked, director: both.director?.picked, opened }));

    // 5. One click opens its conversation beside Home, and the bar talks to it.
    await run(`document.querySelector(${JSON.stringify(ROW)}).click(); true`);
    await until(`state.openCard === ${A} && document.getElementById('card-place')?.textContent === "Admin Dashboard Agent #1"`, "the agent's conversation from its row");
    await sleep(400);
    const open = await look();
    check("a click on the row opens the agent's conversation, and picks its row", open.row?.picked === true && !open.director?.picked, JSON.stringify({ row: open.row?.picked, director: open.director?.picked }));
    await run("closeCard(); true");
    await until("!state.openCard", "the conversation closed");
    await sleep(500);

    // 6. A plan its Director holds is the Director's to decide: the agent stays a row, and the Director's card offers no Proceed.
    await stage(RUNNING, `{ stage: "your_turn", ask: plan, ask_with: "Admin Dashboard Director" }`, [ids.director],
      `document.querySelector(${JSON.stringify(`${ROW} .status-text`)})?.textContent === "With Admin Dashboard Director"`, "the held plan on the row");
    const held = await look();
    check("with its plan held by its Director, the agent stays a row reading With Admin Dashboard Director",
      held.row?.status === "With Admin Dashboard Director" && held.row.state === "waiting-on" && held.row.heldBy === "Admin Dashboard Director" && !held.own, JSON.stringify(held.row));
    check("and the Director's card offers no Proceed and says only what it does",
      Boolean(held.director) && !held.director.proceed && !/^With/.test(held.director.status ?? "") && !(held.director.status ?? "").includes("more at work"), JSON.stringify(held.director));
    await shotOf("nesting-held", ROW, { scale: 4 });

    // 7. The user's own decision gives the agent a card of its own, under its Director's, with a line of its own.
    await stage(RUNNING, `{ stage: "your_turn", ask: plan, ask_with: null }`, [ids.director],
      `document.querySelector(${JSON.stringify(CARD_A)})?.dataset.state === "asking"`, "the agent's own card with its plan");
    const asks = await look();
    check("waiting for the user, the agent has a card of its own under its Director's, with Proceed, and no row",
      asks.own?.state === "asking" && asks.own.depth === "1" && asks.own.proceed && asks.rows === 0, JSON.stringify(asks));
    check("with a line of its own, a line for each card", asks.routes.agent && asks.lines === asks.cards, JSON.stringify({ routes: asks.routes, lines: asks.lines, cards: asks.cards }));
    await shot("nesting-asks");

    // 8. Its Director at rest: the Director's card stays on Home for the agent, which is its row at work, or has a card of
    // its own under it while it waits for the user.
    await stage(RESTING, RUNNING, [ids.agent],
      `document.querySelector(${JSON.stringify(CARD_D)})?.dataset.state === "ready" && document.querySelector(${JSON.stringify(ROW)})?.dataset.state === "working"`, "the agent as a row at work in its resting Director's card");
    const resting = await look();
    check("with its Director at rest, the Director's card is on Home, ready, with the agent at work as its one row, and its line pulses",
      resting.director?.state === "ready" && resting.director.busy && resting.rows === 1 && resting.row?.state === "working" && !resting.own && !resting.routes.agent, JSON.stringify(resting));
    await shot("nesting-parent-resting");
    await stage(RESTING, `{ stage: "your_turn", ask: plan, ask_with: null }`, [],
      `document.querySelector(${JSON.stringify(CARD_A)})?.dataset.state === "asking"`, "the agent's own card with its plan, its Director at rest");
    const alone = await look();
    check("waiting for the user with its Director at rest, the agent has a card of its own with Proceed, and the Director's card stays, ready",
      alone.own?.state === "asking" && alone.own.depth === "1" && alone.own.proceed && alone.rows === 0 && alone.director?.state === "ready", JSON.stringify(alone));

    // 9. One the agent started is a row in the same card, after it, flat.
    await stage(RUNNING, RUNNING, [ids.director, ids.agent],
      `Boolean(document.querySelector(${JSON.stringify(ROW)}))`, "the agent as a row again");
    const grand = await run(`(() => {
      const kept = state.cards;
      const agent = kept.find((one) => one.id === ${A});
      state.cards = [...kept, { ...agent, id: "grandchild", spawned_by: agent.id, stage: "running", ask: null, ask_with: null }];
      const tiles = homeTiles(state.projects.find((one) => one.id === ${P}));
      paintMain(false);
      const card = document.querySelector(${JSON.stringify(CARD_D)});
      const seen = {
        tiles: tiles.map((tile) => ({ card: tile.card?.id ?? null, children: (tile.children ?? []).map((child) => child.id) })),
        rows: card ? [...card.querySelectorAll('.child-row')].map((row) => row.dataset.card) : null,
        tip: card?.querySelector('.child-row[data-card="grandchild"]')?.dataset.tip ?? null,
        own: Boolean(document.querySelector('.hub .project-card[data-card="grandchild"]')),
      };
      state.cards = kept;
      paintMain(false);
      return seen;
    })()`);
    check("an agent started by the row is a row in the same card, after it: one tile, the Director's, with both",
      grand.tiles.length === 1 && grand.tiles[0].card === ids.director && JSON.stringify(grand.tiles[0].children) === JSON.stringify([ids.agent, "grandchild"]), JSON.stringify(grand));
    check("the Director's card has both rows, and the second says it was spawned by Admin Dashboard Agent #1",
      JSON.stringify(grand.rows) === JSON.stringify([ids.agent, "grandchild"]) && !grand.own && (grand.tip ?? "").includes("Spawned by Admin Dashboard Agent #1"), JSON.stringify(grand));
    for (const phone of [false, true]) {
      if (phone) {
        await cdp("Emulation.setDeviceMetricsOverride", { width: 390, height: 844, deviceScaleFactor: 1, mobile: false });
        await until("state.phone && document.querySelector('.hub .home-row')", "phone Home rows");
      }
      const view = await run(`(${speakerSnapshots})(${JSON.stringify(ids)})`);
      const label = phone ? "phone" : "desktop";
      const quiet = frame => !frame.orbs.length && !frame.tiles.length && !frame.rows.length && !frame.routes.length;
      const { visible, room } = view;
      check(label + " ignores a historical speaker with the same number",
        view.phone === phone && view.same && (phone || (view.sidebar === 10 && view.rows === 9)) && quiet(view.missing), JSON.stringify(view));
      // A desktop shows the child as a row in the Director's card, and a phone as a row of its own.
      check(label + " lights just the child and its Home route",
        (phone || (visible.orbs.length === 2 && visible.orbs.every(id => id === view.child))) &&
        visible.tiles.join() === (phone ? view.child : "") && visible.rows.join() === (phone ? "" : view.child) && visible.routes.join() === view.host, JSON.stringify(view));
      check(label + " keeps project fallback for room audio and clears on stop",
        (phone || room.orbs.length === 20) && room.tiles.length === (phone ? 10 : 1) &&
        room.routes.join() === room.tiles.join() && quiet(view.stopped), JSON.stringify(view));
    }
  } finally {
    await run("window.fixture = null; speech.said = null; speech.lines = 0; if (state.openCard) closeCard(); true").catch(() => {});
    await cdp("Page.removeScriptToEvaluateOnNewDocument", { identifier: fixture.result.identifier });
    await cdp("Emulation.clearDeviceMetricsOverride", {});
  }
};

/**
 * What an agent works on: its board card's title takes the place of its last words on its Home card and on a phone's row,
 * stands under its name in its Director's card, and is in its conversation, where a press opens the board card over it.
 * One with no board card shows none. The text of a desktop's card is part of the card: a pull moves it, a click picks the
 * agent, and Details opens the conversation.
 */
checks.board_card = async () => {
  const fixture = await cdp("Page.addScriptToEvaluateOnNewDocument", { source: FIXTURE });
  const [IMAGES, EXPORT, SEARCH] = ["Compress product images", "Export orders as a spreadsheet", "Find why search is slow"];
  // The agents this is about, whose ids are new each time the demo opens. The images' conversation has a title of its own.
  const known = () => run(`(() => {
    const titled = (title) => state.cards.find((card) => card.title === title && card.stage !== "history").id;
    return { images: titled("Compress product images on upload"), agent: titled(${JSON.stringify(EXPORT)}), search: titled(${JSON.stringify(SEARCH)}),
      lead: state.cards.find((card) => isDirector(card) && card.stage !== "history").id };
  })()`);
  const press = async (selector) => {
    const [x, y] = await middleOf(selector);
    await cdp("Input.dispatchMouseEvent", { type: "mousePressed", x, y, button: "left", buttons: 1, clickCount: 1 });
    await cdp("Input.dispatchMouseEvent", { type: "mouseReleased", x, y, button: "left", buttons: 0, clickCount: 1 });
  };
  const opened = (id, what) => until(`state.openCard === ${JSON.stringify(id)} && state.detail?.card.id === ${JSON.stringify(id)} && !state.detail.shown && Boolean(document.getElementById("conversations"))`, what);
  /** The title in the open conversation, and the control beside it that lists the project's others. */
  const head = () => run(`(() => {
    const link = document.getElementById("board-link"), others = document.getElementById("conversations"), place = document.getElementById("card-place").getBoundingClientRect();
    const box = link?.getBoundingClientRect();
    return { title: link?.textContent ?? null, task: link?.dataset.task ?? null, others: others.textContent, label: others.getAttribute("aria-label"),
      under: box ? Math.round(box.top - place.bottom) : null, height: box ? Math.round(box.height) : null, inside: box ? box.left >= 0 && box.right <= innerWidth : null };
  })()`);
  /** Presses the title in the open conversation, and says what its sheet shows. */
  const sheet = async () => {
    await run(`document.getElementById("board-link").click(); true`);
    await until(`Boolean(document.querySelector("#task-sheet .task-brief"))`, "the board card's sheet");
    await sleep(300);
    const seen = await run(`(() => {
      const sheet = document.getElementById("task-sheet");
      return { task: sheet.dataset.task, brief: sheet.querySelector(".task-brief").textContent, open: state.openCard, grey: document.getElementById("board-link").hasAttribute("aria-busy") };
    })()`);
    await run("closeSheet(); true");
    await until(`!document.querySelector(".scrim")`, "the sheet closed");
    await sleep(300);
    return seen;
  };
  const briefed = (seen, id, task) => seen.task === task && seen.brief.includes("Resize to 2000 px") && seen.open === id && !seen.grey;
  try {
    // ---- a desktop's Home, with the Director and its agent at work ---------------------
    await openStill(1400, 900);
    let ids = await known();
    await run(`(() => {
      const ids = ${JSON.stringify(ids)};
      window.frozen = window.frozen.map((card) => ([ids.lead, ids.agent].includes(card.id) ? { ...card, stage: "running", ask: null, ask_with: undefined } : card));
      return loadAll();
    })()`);
    const tile = (id) => `.hub .project-card[data-card="${id}"]`;
    await until(`Boolean(document.querySelector('${tile(ids.lead)} .child-row[data-card="${ids.agent}"]'))`, "the Director's agent as a row in its card");
    await sleep(700);
    const home = await run(`(() => {
      const words = (selector) => {
        const node = document.querySelector(selector + " .card-words");
        return node && { text: node.textContent, task: node.dataset.task ?? null, tip: node.dataset.tip ?? null, button: Boolean(node.closest("button")) };
      };
      const row = document.querySelector('${tile(ids.lead)} .child-row[data-card="${ids.agent}"]'), under = row.querySelector(".child-task"), name = row.querySelector(".child-name").getBoundingClientRect();
      const box = under?.getBoundingClientRect();
      return { images: words('${tile(ids.images)}'), search: words('${tile(ids.search)}'), lead: words('${tile(ids.lead)}'),
        row: under && { text: under.textContent, task: under.dataset.task, below: box.top >= name.bottom - 2, shift: Math.round(box.left + parseFloat(getComputedStyle(under).paddingLeft) - name.left) } };
    })()`);
    check("an agent's card on Home shows its board card's title, as text, with its last words in the tooltip",
      home.images?.text === IMAGES && home.images.task && !home.images.button && (home.images.tip ?? "").includes("resizes on upload"), JSON.stringify(home.images));
    check("one with no board card shows none, and neither does a Director", home.search && home.search.task === null && home.lead && home.lead.task === null, JSON.stringify([home.search, home.lead]));
    check("an agent of a Director's shows its title under its name in the Director's card", home.row?.text === EXPORT && home.row.task && home.row.below && Math.abs(home.row.shift) <= 1, JSON.stringify(home.row));
    await shot("board-card-home");

    // Its text is no button: a click on it picks the agent, also when the hand slips a little, and a pull moves the card.
    const WORDS = `${tile(ids.images)} .card-words`;
    const stands = () => run(`({ picked: [...document.querySelectorAll(".hub .project-card.picked")].map((card) => card.dataset.card), open: state.openCard, over: Boolean(document.querySelector(".scrim, #panel")),
      placed: Object.keys(cardPlaces()), free: Boolean(document.querySelector('#free-cards ${tile(ids.images).replace(".hub ", "")}')) })`);
    const other = () => run(`selectProject(${JSON.stringify(ids.search)}); true`);
    await other();
    await press(WORDS);
    await sleep(400);
    const clicked = await stands();
    check("a click on the title picks the agent, and opens nothing", clicked.picked.join() === ids.images && !clicked.open && !clicked.over && !clicked.placed.length, JSON.stringify(clicked));
    await other();
    const [slipX, slipY] = await middleOf(WORDS);
    await dragFrom([slipX, slipY], [slipX + 8, slipY]);
    await sleep(400);
    const slipped = await stands();
    check("so does one that slips 8 px, and the card stays where it is", slipped.picked.join() === ids.images && !slipped.open && !slipped.over && !slipped.placed.length, JSON.stringify(slipped));
    await other();
    const [fromX, fromY] = await middleOf(WORDS);
    await dragFrom([fromX, fromY], [fromX, fromY + 72]);
    await sleep(700);
    const pulled = await stands();
    check("a pull at the title moves the card, and neither picks nor opens anything", pulled.placed.join() === ids.images && pulled.free && pulled.picked.join() === ids.search && !pulled.open && !pulled.over, JSON.stringify(pulled));

    const foot = await run(`(() => {
      const card = [...document.querySelectorAll(".hub .project-card")].find((one) => one.querySelector('.card-answers [data-action="proceed"]')), box = (selector) => card.querySelector(selector).getBoundingClientRect();
      const [details, answers, whole] = [box('[data-action="open"]'), box(".card-answers"), card.getBoundingClientRect()];
      return { word: card.querySelector('[data-action="open"]').textContent, left: Math.round(details.left - whole.left), foot: Math.round(whole.bottom - details.bottom), below: details.bottom >= answers.bottom - 1 };
    })()`);
    check("Details stands at a card's bottom left, beside or under what it lets the user decide", foot.word === "Details" && foot.left <= 20 && foot.foot <= 20 && foot.below, JSON.stringify(foot));
    await press(`${tile(ids.images)} [data-action="open"]`);
    await opened(ids.images, "the conversation from Details");
    check("Details opens the conversation", (await run("state.openCard")) === ids.images);
    await sleep(500);

    // ---- the conversation on a desktop -------------------------------------------------
    const beside = await head();
    check("the conversation shows the board card's title, with the control beside it down to its icon, which still says its own",
      beside.title === IMAGES && beside.task === home.images.task && beside.others === "" && (beside.label ?? "").includes("Compress product images on upload"), JSON.stringify(beside));
    await shot("board-card-conversation");
    const desk = await sheet();
    check("a press on it opens the board card's sheet over the conversation, with its brief", briefed(desk, ids.images, home.images.task), JSON.stringify(desk));
    await run(`openCard(${JSON.stringify(ids.search)}); true`);
    await opened(ids.search, "a conversation with no board card");
    const bare = await head();
    check("a conversation with no board card shows its own title alone", bare.title === null && bare.others === SEARCH, JSON.stringify(bare));
    await run("closeCard(); saveCardPlaces({}); true");

    // ---- a phone -----------------------------------------------------------------------
    await sizePhone(390, 844);
    await reloadDemo();
    await until("state.phone === true && Boolean(document.querySelector('#projects .home-row'))", "Home on a phone");
    ids = await known();
    await run(`window.fixture = { cards: (cards) => cards.map((card) => (card.id === ${JSON.stringify(ids.agent)} ? { ...card, stage: "running", ask: null, ask_with: undefined } : card)) }; loadAll()`);
    await sleep(500);
    const rows = await run(`(() => {
      const line = (id) => { const node = document.querySelector('#projects .home-row[data-card="' + id + '"] .row-line'); return node && { text: node.textContent, task: node.dataset.task ?? null }; };
      return { images: line(${JSON.stringify(ids.images)}), agent: line(${JSON.stringify(ids.agent)}), search: line(${JSON.stringify(ids.search)}) };
    })()`);
    check("on a phone's Home the rows show the titles, the Director's agent's too, and none without a board card",
      rows.images?.text === IMAGES && rows.images.task === home.images.task && rows.agent?.text === EXPORT && rows.agent.task === home.row.task && !rows.search?.task, JSON.stringify(rows));
    await shot("board-card-phone-home");
    await run(`openCard(${JSON.stringify(ids.images)}); true`);
    await opened(ids.images, "the conversation on a phone");
    await sleep(500);
    const below = await head();
    check("in the conversation the title is under the name, with room to tap", below.title === IMAGES && below.under >= -8 && below.under <= 8 && below.height >= 44 && below.inside, JSON.stringify(below));
    check("it is hidden while the keyboard is up", await run(`(() => {
      const root = document.documentElement, had = root.classList.contains("keyboard");
      root.classList.add("keyboard");
      const hidden = document.getElementById("board-link").getClientRects().length === 0;
      root.classList.toggle("keyboard", had);
      return hidden;
    })()`));
    await shot("board-card-phone-conversation");
    const phone = await sheet();
    check("a tap on it opens the board card's sheet over the conversation, with its brief", briefed(phone, ids.images, home.images.task), JSON.stringify(phone));
    await run(`openCard(${JSON.stringify(ids.search)}); true`);
    await opened(ids.search, "a conversation with no board card on a phone");
    check("one with no board card has no line under its name", (await head()).title === null);
  } finally {
    await run("window.fixture = null; saveCardPlaces({}); if (state.openCard) closeCard(); true").catch(() => {});
    await cdp("Page.removeScriptToEvaluateOnNewDocument", { identifier: fixture.result.identifier });
    await cdp("Emulation.clearDeviceMetricsOverride", {});
  }
};

// What `checks.overlaps`, `checks.widths` and `checks.resize` read in the page. `standing()` is how Home's cards stand: each one's box on
// screen by its key, and what is `wrong`: a card on another, on the orb or past Home's edge, or one whose line is missing
// or ends off its edge. `glides()` counts the cards on their way to a new place.
const STANDING = `(() => {
  window.glides = () => document.getAnimations().filter((one) => one.playState === "running" && one.effect?.target?.matches?.(".hub .agent")
    && one.effect.getKeyframes().some((frame) => "translate" in frame)).length;
  window.standing = () => {
    const hub = document.querySelector(".hub");
    const page = hub.closest(".hub-page");
    const layer = document.getElementById("free-cards");
    const edges = (node) => { const { left, top, right, bottom } = node.getBoundingClientRect(); return { left, top, right, bottom }; };
    const cut = (box, to) => ({ left: Math.max(box.left, to.left), top: Math.max(box.top, to.top), right: Math.min(box.right, to.right), bottom: Math.min(box.bottom, to.bottom) });
    const over = (a, b) => Math.min(a.right, b.right) - Math.max(a.left, b.left) > 1 && Math.min(a.bottom, b.bottom) - Math.max(a.top, b.top) > 1;
    const cards = [...hub.querySelectorAll(".project-card[data-agent]")].map((node) => {
      const [box, side] = [edges(node), node.closest(".side")];
      return { node, key: node.dataset.agent, name: node.dataset.name, box, seen: side ? cut(box, edges(side)) : box };
    });
    const wrong = [];
    cards.forEach((one, index) => { for (const other of cards.slice(index + 1)) if (over(one.seen, other.seen)) wrong.push(one.name + " on " + other.name); });
    if (!(${dialGeometry})()) wrong.push("misaligned dial");
    const orb = edges(document.getElementById("dock-orb"));
    const pad = (orb.right - orb.left) * .08 + 10;
    const zone = { left: orb.left - pad, top: orb.top - pad, right: orb.right + pad, bottom: orb.bottom + pad };
    const caption = [...document.querySelectorAll("#voice-dock .orb-caption, #voice-dock .orb-caption > *")].map(edges);
    const area = layer && edges(layer);
    for (const { node, name, box, seen } of cards) {
      if (over(seen, zone) || caption.some(b => over(seen, b))) wrong.push(name + " on the orb");
      if (layer?.contains(node) && (box.left < area.left - 1 || box.top < area.top - 1 || box.right > area.right + 1 || box.bottom > area.bottom + 1)) wrong.push(name + " past the edge");
    }
    // Where each line shown ends, from the page's coordinates to the screen's, and how far that is from its card's edge.
    const at = page.getBoundingClientRect();
    let off = 0;
    for (const { key, name, box } of cards) {
      const [line, route] = [lights.lines.get(key), lights.routes.get(key)];
      if (!line?.isConnected || !route) { wrong.push("no line to " + name); continue; }
      const trail = lights.trails.get(key)?.path;
      const busy = route.card.matches("[data-busy]:not(.offline)");
      if (!/^M[^A-Z]+C[^A-Z]+$/.test(line.getAttribute("d")) || route.d !== line.getAttribute("d")) wrong.push("curve to " + name);
      if (Boolean(trail) !== (busy && route.shown && !lessMotion.matches && !document.hidden)
        || (trail && trail.getAttribute("d") !== route.d)) wrong.push("highlight to " + name);
      if (!route.shown) continue;
      const [endX, endY] = line.getAttribute("d").match(/-?[\\d.]+/g).slice(-2).map(Number);
      const [x, y] = [at.left - page.scrollLeft + endX, at.top - page.scrollTop + endY];
      const outside = Math.hypot(Math.max(box.left - x, 0, x - box.right), Math.max(box.top - y, 0, y - box.bottom));
      const gap = outside || Math.min(x - box.left, box.right - x, y - box.top, box.bottom - y);
      off = Math.max(off, gap);
      if (gap > 1.5) wrong.push("the line to " + name + " ends " + gap.toFixed(1) + " px off");
    }
    const tenth = (value) => Math.round(value * 10) / 10;
    return {
      wrong, off: tenth(off), count: cards.length,
      boxes: Object.fromEntries(cards.map(({ key, box }) => [key, [box.left, box.top, box.right - box.left, box.bottom - box.top].map(tenth)])),
      free: layer ? cards.filter(({ node }) => node.parentNode === layer).map(({ key }) => key) : null,
      guests: cards.filter(({ node }) => node.dataset.guest !== undefined).length,
      nudged: cards.filter(({ node }) => node.closest(".side.left") && node.style.translate).length,
      panel: Boolean(document.getElementById("panel")), places: localStorage.getItem(CARD_PLACES),
    };
  };
  return true;
})()`;

/** Gives the window a size, until the metrics are cleared. */
const sizeWindow = (width, height) => cdp("Emulation.setDeviceMetricsOverride", { width, height, deviceScaleFactor: 1, mobile: false });

/**
 * Opens the demo in a window of this size and keeps its conversations as they are, so no agent finishing its work moves
 * a card. The page has `standing()`, and Home's cards have come out of the orb. FIXTURE has to be on the page.
 */
async function openStill(width, height) {
  await sizeWindow(width, height);
  await openDemo();
  await run("window.extra = []; window.frozen = structuredClone(state.cards); window.fixture = { cards: () => [...window.frozen, ...window.extra], activity: (items) => (window.still ??= items) }; loadAll()");
  await run(STANDING);
  await sleep(2800);
}

/**
 * On a desktop's Home no card lies on another, on the orb or past Home's edge: as one comes out, grows, goes or is
 * dropped, with a conversation beside Home, and in windows of every size. Those in the way glide aside and go back, in
 * the same places every time, and only a drop changes what is stored. A placed card with no room waits in a column.
 */
checks.overlaps = async () => {
  const fixture = await cdp("Page.addScriptToEvaluateOnNewDocument", { source: FIXTURE });
  const calm = (on) => cdp("Emulation.setEmulatedMedia", { features: on ? [{ name: "prefers-reduced-motion", value: "reduce" }] : [] });
  try {
    // The cards on Home's left and right, by key: new ones on every load.
    let [L, R] = [[], []];
    const fresh = async (width, height) => {
      await openStill(width, height);
      [L, R] = await run("['left', 'right'].map((side) => [...document.querySelectorAll('.side.' + side + ' .project-card[data-agent]')].map((card) => card.dataset.agent))");
      check(`Home at ${width}×${height} has the demo's eight cards, four on a side`, L.length === 4 && R.length === 4, JSON.stringify([L.length, R.length]));
    };
    const clear = async (what, ms = 700) => {
      await sleep(ms);
      const seen = await run("standing()");
      check(`${what}: the cards are clear of each other, of the orb and of Home's edge, and each line ends at its card`, seen.count > 0 && !seen.wrong.length, JSON.stringify(seen.wrong));
      return seen;
    };
    const place = (places) => run(`saveCardPlaces(${JSON.stringify(places)}); paintMain(false); true`);
    // More agents at work like the one with `key`, numbered after the demo's own, in place of those added before.
    const like = (key, count, more = {}) => `window.extra = Array.from({ length: ${count} }, (_, index) => ({ ...window.frozen.find((card) => card.id === ${JSON.stringify(key)}),
      id: "00000000-0000-4000-8000-0000000002" + (10 + index), number: 21 + index, stage: "running", ask: null, ...${JSON.stringify(more)} }))`;
    const EXTRA = "00000000-0000-4000-8000-000000000210";
    /** Reads the cards in again after `change`, and says how they stand `ms` after that. */
    const soon = (change, ms) => run(`(async () => {
      ${change};
      await loadAll();
      await new Promise((done) => setTimeout(done, ${ms}));
      return { glides: glides(), ...standing() };
    })()`);
    /** The cards that are not where they were, to a pixel, or not as large. */
    const moved = (before, after) => Object.keys({ ...before.boxes, ...after.boxes })
      .filter((key) => !before.boxes[key] || !after.boxes[key] || before.boxes[key].some((value, index) => Math.abs(value - after.boxes[key][index]) > 1));
    const unchanged = (before, after) => !moved(before, after).length && before.places === after.places;
    const both = (before, after) => JSON.stringify({ moved: moved(before, after), before: before.boxes, after: after.boxes, places: [before.places, after.places] });

    await fresh(1400, 900);
    // 1. A card placed over its column, then one more agent comes out in it.
    await place({ [L[0]]: { x: 0, y: 0.5, h: 127 } });
    const placed = await clear("a card placed over its column");
    check("the column's own cards made room for it", placed.free.join() === L[0] && placed.nudged > 0, JSON.stringify({ free: placed.free, nudged: placed.nudged }));
    const gliding = await soon(like(L[1], 1), 90);
    check("as another comes out the others glide, and their lines follow them", gliding.glides > 0 && gliding.off <= 3, JSON.stringify({ glides: gliding.glides, off: gliding.off }));
    const popped = await clear("another agent's card come out");
    const onLeft = (seen) => Object.entries(seen.boxes).filter(([, [left]]) => left < 700).sort(([, a], [, b]) => a[1] - b[1]).map(([key]) => key);
    check("it is last on the left, the others keep their order", onLeft(popped).join() === [...onLeft(placed), EXTRA].join(), JSON.stringify([onLeft(placed), onLeft(popped)]));
    const far = Math.max(...Object.entries(placed.boxes).map(([key, [left, top]]) => (popped.boxes[key] ? Math.hypot(popped.boxes[key][0] - left, popped.boxes[key][1] - top) : Infinity)));
    check("and none moved over 60 px for it", far <= 60, String(far));
    await shot("overlaps-popped-in");

    // 2. Gone again, the others go back.
    await run("window.extra = []; loadAll()");
    const back = await clear("that card gone again");
    check("the others are back where they were, and what is stored is as it was", unchanged(placed, back), both(placed, back));

    // 3. Home made again moves nothing.
    const again = await run("(() => { paintMain(false); return { glides: glides(), ...standing() }; })()");
    check("Home made again has every card in its place at once, with no glide", unchanged(back, again) && again.glides === 0, both(back, again));

    // 4. The placed card gets a plan, so it grows where it is.
    await run(`(() => {
      const id = ${JSON.stringify(L[0])};
      const { ask } = window.frozen.find((card) => card.ask?.kind === "plan" && card.id !== id);
      window.frozen = window.frozen.map((card) => (card.id === id ? { ...card, ask, stage: "your_turn", updated_at: card.updated_at + 5 } : card));
      return loadAll();
    })()`);
    const plan = await clear("the placed card grown with a plan");
    const [was, now] = [back.boxes[L[0]], plan.boxes[L[0]]];
    const lower = L.slice(1).filter((key) => back.boxes[key][1] > was[1]);
    check("it is higher, with its top where it was, and a card below it moved down",
      now[3] > was[3] + 10 && Math.abs(now[1] - was[1]) <= 1 && lower.some((key) => plan.boxes[key][1] > back.boxes[key][1] + 5), both(back, plan));
    await shot("overlaps-plan");

    // 5. With reduced motion they are in their places at once.
    await calm(true);
    const still = await soon(like(L[1], 1), 60);
    check("with reduced motion nothing glides", still.glides === 0, String(still.glides));
    await clear("another card come out with reduced motion");
    await calm(false);
    await run("window.extra = []; loadAll()");
    await sleep(700);

    // 6. Every card dropped on one spot.
    const all = [...L, ...R];
    await place(Object.fromEntries(all.map((key) => [key, { x: 0.5, y: 0.1, h: 127 }])));
    const spot = await clear("all eight placed on one spot");
    check("there is room for all eight where cards are placed", spot.free.length === 8 && spot.guests === 0, JSON.stringify({ free: spot.free.length, guests: spot.guests }));
    await shot("overlaps-one-spot");

    // 7. Beside a conversation: in a column where Home is narrow, and placed where it is still wide.
    await run(`openCard(${JSON.stringify(L[1])})`);
    const column = await clear("beside a conversation", 1200);
    check("there Home is too narrow for placed cards", column.panel && column.free === null, JSON.stringify({ panel: column.panel, free: column.free }));
    await run("closeCard(); true");
    await sizeWindow(2560, 1440);
    await sleep(700);
    await run(`openCard(${JSON.stringify(L[1])})`);
    const beside = await clear("beside a conversation in a 2560 px window", 1200);
    check("there the cards stay placed beside the panel", beside.panel && beside.free?.length > 0, JSON.stringify({ panel: beside.panel, free: beside.free }));
    await shot("overlaps-beside");
    await run("closeCard(); true");
    await sizeWindow(1400, 900);
    await sleep(700);

    // 8. More placed cards than Home has room for.
    await place({});
    await run(`${like(L[1], 7)}; loadAll()`);
    await sleep(700);
    const keys = await run("[...document.querySelectorAll('.hub .project-card[data-agent]')].map((card) => card.dataset.agent)");
    const crowd = Object.fromEntries(keys.map((key, i) => [key, { x: (i % 5) / 5, y: (i % 3) / 3, h: 127 }]));
    await place(crowd);
    const full = await clear("fifteen cards placed, more than there is room for");
    check("all fifteen are on Home, those with no room in their column, and what is stored is as it was",
      full.count === 15 && full.guests > 0 && full.places === JSON.stringify(crowd), JSON.stringify({ count: full.count, guests: full.guests, places: full.places }));
    await shot("overlaps-full");

    // 9. Home opened again.
    await run("navigate('board'); true");
    await sleep(700);
    await run("navigate('home'); true");
    const reopened = await clear("Home opened again", 2800);
    check("every card is where it was, and what is stored is as it was", unchanged(full, reopened), both(full, reopened));

    // Force the solver's null result independently of platform font metrics.
    await calm(true);
    try {
      const fallback = await run(`(() => {
        const solve = spreadOut;
        try {
          spreadOut = () => null;
          spread.asked = spread.hub = null;
          spreadCards();
          return { guests: document.querySelectorAll(".hub [data-guest]").length, saved: localStorage.getItem(CARD_PLACES) };
        } finally {
          spreadOut = solve;
          spread.asked = spread.hub = null;
          spreadCards();
          layoutLights();
        }
      })()`);
      check("a failed layout returns every placed card to its column and preserves storage",
        fallback.guests === full.count && fallback.saved === full.places, JSON.stringify(fallback));
    } finally {
      await calm(false);
    }

    // 10. A placed card grows by the agents it started.
    await fresh(1920, 1080);
    await place({ [R[2]]: { x: 0, y: 0.3, h: 127 } });
    // It can have rows already, as the demo's Director has.
    const children = () => run(`document.querySelectorAll('#free-cards .project-card[data-agent="${R[2]}"] .child-row').length`);
    const had = await children();
    await run(`${like(R[2], 3, { spawned_by: R[2], role: null })}; loadAll()`);
    const rows = await clear("a placed card with three more agents it started");
    const has = await children();
    check("they are three more rows in it, and it is still where it was placed", has === had + 3 && rows.free.join() === R[2], JSON.stringify({ had, has, free: rows.free }));
    await shot("overlaps-rows");

    // 11. Dropped by hand: a card stays where it is let go, to the grid of 24 px, and an older one gives way to it.
    await fresh(1920, 1080);
    // Drags a card by a point 60 px from its left and 5 px above its foot, and lets go with its corner at `x`, `y`. A
    // card keeps its width in the hand, so it is held at that point all the way.
    const drop = async (key, x, y) => {
      const [left, top, , height] = (await run("standing()")).boxes[key];
      await dragFrom([left + 60, top + height - 5], [x + 60, y + height - 5]);
    };
    const stays = ([left, top], x, y) => Math.abs(left - x) <= 12.5 && Math.abs(top - y) <= 12.5;
    const [x, y] = await run(`(() => { const box = standing().boxes[${JSON.stringify(L[1])}]; return [box[0], box[1] + 30]; })()`);
    await drop(R[0], x, y);
    const first = await clear("a card dropped in the other column");
    check("it stays where it was dropped, and the column makes room", stays(first.boxes[R[0]], x, y) && first.free.join() === R[0] && first.nudged > 0,
      JSON.stringify({ dropped: [x, y], box: first.boxes[R[0]], free: first.free, nudged: first.nudged }));
    const [x2, y2] = first.boxes[R[0]].slice(0, 2).map((value) => value + 40);
    await drop(R[1], x2, y2);
    const second = await clear("a second card dropped on the first");
    check("it stays where it was dropped, the older one gives way, and it is kept as the newest",
      stays(second.boxes[R[1]], x2, y2) && moved(first, second).includes(R[0]) && Object.keys(JSON.parse(second.places)).join() === [R[0], R[1]].join(),
      JSON.stringify({ dropped: [x2, y2], box: second.boxes[R[1]], older: [first.boxes[R[0]], second.boxes[R[0]]], places: second.places }));
    await shot("overlaps-dropped");

    // 12. The orb takes no card.
    const [orbX, orbY] = await middleOf("#dock-orb");
    await drop(L[0], orbX - 150, orbY - second.boxes[L[0]][3] / 2);
    const refused = await clear("a card let go on the orb");
    check("it goes back, and nothing else moved or is stored", unchanged(second, refused), both(second, refused));

    const diameter = await run("orbs.dock.button.offsetWidth");
    await drop(L[0], orbX + diameter / 2 + 13, orbY - second.boxes[L[0]][3] / 2);
    const rim = await clear("a drop touching only the outer guide");
    check("the outer guide refuses the drop without saving it", unchanged(refused, rim), both(refused, rim));

    // 13. The window made smaller, and as large as before.
    for (const [width, height] of [[1400, 820], [1300, 700], [1920, 1080]]) {
      await sizeWindow(width, height);
      const seen = await clear(`the window at ${width}×${height}`);
      check("the saved placements survive resizing", seen.places === refused.places);
      if (width === 1920) check("every card is back where it was before the window changed", unchanged(refused, seen), both(refused, seen));
    }
  } finally {
    await run("window.fixture = null; if (state.openCard) closeCard(); true").catch(() => {});
    await calm(false);
    await cdp("Page.removeScriptToEvaluateOnNewDocument", { identifier: fixture.result.identifier });
    await cdp("Emulation.clearDeviceMetricsOverride", {});
  }
};

/**
 * On a desktop's Home every card is as wide as Home allows, 30% of it and 520 px at most, in its column, placed and in the
 * hand, whatever the number of cards. It shrinks beside a conversation and comes back, with every name whole on a large screen.
 */
checks.widths = async () => {
  const fixture = await cdp("Page.addScriptToEvaluateOnNewDocument", { source: FIXTURE });
  const look = async (ms = 900) => {
    await sleep(ms);
    return run(`(async () => {
      // A repaint makes the page again, and the orb's rings are drawn a frame later. Nothing comes between this and the rest.
      for (const since = performance.now(); !document.querySelector(".orb-guides .guide:last-child") && performance.now() - since < 2000;) await new Promise((done) => setTimeout(done, 16));
      const hub = document.querySelector('.hub');
      const edge = hub.getBoundingClientRect();
      const wide = (node) => Math.round(node.getBoundingClientRect().width * 10) / 10;
      const row = hub.querySelector('.top-row');
      const { wrong, boxes, panel } = standing();
      const { width, height } = hub.querySelector(".presence").getBoundingClientRect();
      const desktop = Math.max(288, Math.min(320, .96 * width));
      const cap = edge.width <= 680 ? Math.min(220, (width - 24) / 1.16)
        : Math.min(desktop, edge.width <= 1000 ? width / 1.16 : width);
      const expected = Math.max(0, Math.min(cap, (height - 104) / 1.16));
      const button = document.querySelector("#dock-orb").getBoundingClientRect();
      if (Math.abs(button.width - expected) > 1 || Math.abs(button.height - expected) > 1) wrong.push("expected diameter " + expected);
      const ring = document.querySelector(".orb-guides .guide:last-child").getBoundingClientRect();
      if (ring.left < edge.left - 1 || ring.right > edge.right + 1 || ring.top < edge.top - 1 || ring.bottom > edge.bottom + 1) wrong.push("guide clipped");
      return {
        hub: wide(hub), middle: wide(hub.querySelector('.presence')), orb: wide(document.getElementById('dock-orb')), wrong, boxes, panel,
        cards: [...hub.querySelectorAll('.side .project-card:not([data-depth]), .free-cards > .project-card')].map(wide),
        top: row ? [...row.querySelectorAll('.project-card')].map(wide) : [], scrolls: row ? row.scrollWidth - row.clientWidth : 0,
        outside: [...hub.querySelectorAll('.side .project-card, .free-cards > .project-card')].filter((card) => { const box = card.getBoundingClientRect(); return box.left < edge.left - 1 || box.right > edge.right + 1; }).length,
        cut: [...hub.querySelectorAll('.agent-name, .card-head .status-text')].filter((node) => node.scrollWidth > node.clientWidth + 1).map((node) => node.textContent),
      };
    })()`);
  };
  const fits = ({ hub, cards }) => cards.length > 0 && cards.every((card) => (hub > 1000 ? Math.abs(card - Math.min(520, hub * 0.3)) <= 1 : card >= 219 && card <= 341));
  const clear = ({ wrong, outside }) => !wrong.length && !outside;
  // Home on what `change` says, from the demo's cards as they were at the start, once new cards have come out.
  const show = async (change) => { await run(`window.change = ${change}; loadAll()`); await sleep(900); };
  try {
    await sizeWindow(1400, 820);
    await openDemo();
    await run("window.frozen = structuredClone({ cards: state.cards, project: state.projects[0] }); window.change = {}; window.fixture = { cards: () => change.cards ?? frozen.cards, projects: (items) => change.projects?.(items) ?? items, activity: (items) => (change.cards ? [] : (window.still ??= items)) }; loadAll()");
    await run(STANDING);
    await sleep(2800); // the cards have come out of the orb
    let last = 0;
    for (const [width, height] of [[1100, 760], [1280, 800], [1400, 820], [1440, 900], [1600, 900], [1920, 1080], [2240, 1260], [2560, 1440], [3440, 1440]]) {
      await sizeWindow(width, height);
      const seen = await look();
      check(`at ${width} each card is ${seen.hub > 1000 ? "30% of Home, 520 px at most" : "as wide as the one column"}`, fits(seen), JSON.stringify(seen));
      check(`at ${width} the cards are clear of each other, of the orb and of Home's edge, and the orb is whole`, clear(seen) && (width !== 1920 || seen.orb === 320) && (width !== 1440 || seen.orb > 256), JSON.stringify(seen));
      if (seen.hub > 1000) { check(`at ${width} they are no narrower than in a smaller window`, seen.cards[0] >= last, JSON.stringify([last, seen.cards[0]])); last = seen.cards[0]; }
      if (width >= 1600) check(`at ${width} every name and status is whole`, !seen.cut.length, JSON.stringify(seen.cut));
      await shot(`widths-${width}`);
    }

    for (const target of [679, 681, 999, 1001, 1200]) {
      await run(`document.querySelector('.hub-page').style.width = '${target + 56}px'; true`);
      const seen = await look();
      check(`Home at ${target} fits its column`, Math.abs(seen.hub - target) < 1 && clear(seen) && fits(seen)
        && (target > 680 || seen.orb <= 220), JSON.stringify(seen));
    }
    await run("document.querySelector('.hub-page').style.width = ''; true");
    await sizeWindow(1440, 535);
    const short = await look();
    check("short Home leaves the dial whole", clear(short) && short.orb < 320, JSON.stringify(short));
    await run("document.querySelector('.side.left').scrollTop = 180; true");
    const scrolled = await look();
    check("curves and highlights follow scrolling cards", clear(scrolled), JSON.stringify(scrolled));

    const id = await run("document.querySelector('.hub .side.left .project-card').dataset.card");
    const ID = JSON.stringify(id);
    for (const [width, height] of [[1400, 820], [1920, 1080], [2560, 1440]]) {
      await sizeWindow(width, height);
      const closed = await look();
      await run(`openCard(${ID})`);
      const beside = await look(1200);
      check(`at ${width} beside a conversation they shrink to the Home left`, beside.panel && fits(beside) && clear(beside) && beside.cards[0] < closed.cards[0], JSON.stringify(beside));
      await shot(`widths-${width}-panel`);
      await run("closeCard(); true");
      const back = await look(1200);
      check(`at ${width} with it closed each is as wide as before and where it was`, Object.entries(closed.boxes).every(([key, box]) => back.boxes[key] && box.every((value, index) => Math.abs(value - back.boxes[key][index]) <= 1)), JSON.stringify([closed.boxes, back.boxes]));
    }

    // In the hand, let go on the orb so nothing is stored, then placed at the right edge.
    const [left, top, across, high] = (await look()).boxes[id];
    const mouse = (type, x, y, buttons = 1) => cdp("Input.dispatchMouseEvent", { type, x, y, button: "left", buttons, clickCount: 1 });
    const [orbX, orbY] = await middleOf("#dock-orb");
    await mouse("mousePressed", left + 60, top + high - 5);
    for (const part of [0.1, 0.5, 1]) { await mouse("mouseMoved", left + 60 + (orbX - left - 60) * part, top + high - 5 + (orbY - top - high + 5) * part); await sleep(30); }
    const held = await run("document.querySelector('.hub .project-card.lifted')?.getBoundingClientRect().width ?? 0");
    await mouse("mouseReleased", orbX, orbY, 0);
    check("a card keeps its width in the hand", Math.abs(held - across) <= 1, JSON.stringify([across, held]));
    await run(`saveCardPlaces({ ${ID}: { x: 1, y: 0, h: 127 } }); paintMain(false); true`);
    for (const [width, height] of [[1920, 1080], [2560, 1440]]) {
      await sizeWindow(width, height);
      await sleep(900);
      // A line can still be on its way to its card's edge.
      await until("!standing().wrong.length", "the cards and their lines to settle", 2000).catch(() => {});
      const seen = await look(0);
      const off = await run("document.getElementById('free-cards').getBoundingClientRect().right - document.querySelector('#free-cards .project-card').getBoundingClientRect().right");
      check(`at ${width} a placed card is as wide as the others, and at the edge it was placed at`, fits(seen) && clear(seen) && Math.abs(off) <= 1, JSON.stringify({ off, seen }));
    }
    await shot("widths-placed");

    await run("saveCardPlaces({}); true");
    await show(`{ cards: frozen.cards.filter((card) => card.id === ${ID}), projects: (items) => items.filter((one) => one.id === frozen.cards.find((card) => card.id === ${ID}).project_id) }`);
    const one = await look();
    check("one card alone is as wide as each of eight", one.cards.length === 1 && fits(one), JSON.stringify(one));
    await shot("widths-one");

    // Two more machines, two agents on each: the second of them has the row along the top.
    await show(`(() => {
      const extra = ['Backups', 'Intranet'].map((name) => ({ ...frozen.project, id: 'project-' + name, name, machine_id: 'machine-' + name, machine_name: name }));
      const like = frozen.cards.find((card) => card.id === ${ID});
      return { projects: (items) => [...items, ...extra], cards: [...frozen.cards, ...extra.flatMap((project, at) => [1, 2].map((number) => ({ ...like, id: '00000000-0000-4000-8000-0000000003' + at + number,
        project_id: project.id, project_name: project.name, machine_id: project.machine_id, machine_name: project.machine_name, number, name: null, role: null, spawned_by: null })))] };
    })()`);
    for (const [width, height] of [[1400, 820], [1920, 1080], [2560, 1440]]) {
      await sizeWindow(width, height);
      const seen = await look();
      check(`at ${width} the row along the top has cards half as wide${width >= 1920 ? ", both in view with their names whole" : ""}`, seen.top.length === 2 && clear(seen)
        && seen.top.every((card) => Math.abs(card - Math.max(210, Math.min(320, seen.hub * 0.15))) <= 1) && (width < 1920 || (seen.scrolls <= 0 && !seen.cut.length)), JSON.stringify(seen));
      await shot(`widths-${width}-top`);
    }
  } finally {
    await run("window.fixture = null; saveCardPlaces({}); if (state.openCard) closeCard(); true").catch(() => {});
    await cdp("Page.removeScriptToEvaluateOnNewDocument", { identifier: fixture.result.identifier });
    await cdp("Emulation.clearDeviceMetricsOverride", {});
  }
};

/**
 * The side menu's right edge sets its width, by a drag or the arrow keys, and a double-click brings the usual one back.
 * The width is kept on this device, and a smaller window holds it back without changing it. Home's cards, a conversation
 * beside Home and the whiteboard follow it. Nothing shows of the edge until it is pointed at.
 */
checks.resize = async () => {
  const fixture = await cdp("Page.addScriptToEvaluateOnNewDocument", { source: FIXTURE });
  const mouse = (type, x, y, more = {}) => cdp("Input.dispatchMouseEvent", { type, x, y, button: "left", buttons: type === "mouseReleased" ? 0 : 1, clickCount: 1, ...more });
  /** Points somewhere with no button down. */
  const point = (x, y) => cdp("Input.dispatchMouseEvent", { type: "mouseMoved", x, y });
  /** The side menu's width, what is kept of it, and its edge with the line in it. `past` is how far the line ends from the menu's own edge. */
  const look = () => run(`(() => {
    const menu = document.querySelector('.sidebar')?.getBoundingClientRect();
    const edge = document.getElementById('sidebar-edge');
    const box = edge?.getClientRects()[0];
    const line = box && getComputedStyle(edge, '::after');
    return {
      width: menu?.width ?? null, kept: localStorage.getItem(SIDEBAR_WIDTH), sizing: document.documentElement.classList.contains('sizing'),
      edge: Boolean(box), top: box?.top ?? null, foot: box?.bottom ?? null,
      line: line ? Number(line.opacity) : null, past: line ? box.left + parseFloat(line.left) + parseFloat(line.width) - menu.right : null,
      told: edge ? ['min', 'max', 'now'].map((name) => edge.getAttribute('aria-value' + name)).join() : null,
      focus: document.activeElement?.id ?? null,
    };
  })()`);
  const say = (seen) => JSON.stringify(seen);
  // The edge in the hand: where it was taken, how wide the side menu was, and how far it was pulled.
  let hand = null;
  const grab = async () => {
    const [x, y] = await middleOf("#sidebar-edge");
    hand = { x: Math.round(x), y: Math.round(y), width: (await look()).width, by: 0 };
    await point(hand.x, hand.y);
    await mouse("mousePressed", hand.x, hand.y);
  };
  /** Pulls it to `by` pixels from where it was taken, and keeps hold of it. */
  const pull = async (by) => {
    const from = hand.by;
    for (let step = 1; step <= 6; step++) {
      await mouse("mouseMoved", hand.x + from + ((by - from) * step) / 6, hand.y);
      await sleep(16);
    }
    hand.by = by;
  };
  const letGo = async () => {
    await mouse("mouseReleased", hand.x + hand.by, hand.y);
    await sleep(100);
  };
  /** Drags the edge until the side menu is `width` wide. */
  const widen = async (width) => {
    await grab();
    await pull(width - hand.width);
    await letGo();
  };
  const doubleClick = async () => {
    const [x, y] = await middleOf("#sidebar-edge");
    const at = [Math.round(x), Math.round(y)];
    await point(...at);
    for (const clickCount of [1, 2]) {
      await mouse("mousePressed", ...at, { clickCount });
      await mouse("mouseReleased", ...at, { clickCount });
    }
    await sleep(100);
  };
  /** Chooses a width, or the usual one for null, as the edge does once let go. */
  const keep = (width) => run(`keepSidebarWidth(${width}); true`);
  /** Takes the pointer off the edge, so its line is gone, and saves what is on screen. */
  const still = async (name) => {
    await point(700, 20);
    await sleep(400);
    await shot(name);
  };
  // A name longer than the usual side menu has room for, on the first project: whether it is cut. A picture of it is
  // taken right after, as the demo's own name comes back with the next read.
  const cutName = () => run(`(() => {
    const project = state.projects[0];
    window.nameBefore ??= project.name;
    project.name = 'Spring campaign site for Robin';
    paintSidebar();
    const label = projectEntry(project.id).querySelector('.grow');
    return label.scrollWidth > label.clientWidth;
  })()`);
  const ownName = () => run("state.projects[0].name = window.nameBefore; paintSidebar(); true");

  try {
    await openStill(1400, 820);
    // 1. At rest there is nothing to see of it.
    await point(700, 20);
    await sleep(400);
    const rest = await look();
    check("at rest the side menu is 232 px wide, with nothing kept", rest.width === 232 && rest.kept === null, say(rest));
    check("its edge runs from under the title strip to the foot of the window, its line unseen on the menu's border", rest.edge && rest.top === 40 && rest.foot === 820 && rest.line === 0 && Math.abs(rest.past) < 0.1, say(rest));
    check("it tells a screen reader its width and its limits", rest.told === "188,440,232", say(rest));
    check("a long project name is cut at the usual width", (await cutName()) === true);
    await shot("resize-usual");
    await ownName();
    await point(232, 430);
    await sleep(600);
    const hover = await look();
    check("pointed at, its line shows", hover.line === 1 && hover.width === 232, say(hover));
    await shot("resize-hover");

    // 2. Dragged: the side menu follows, also when it is drawn again meanwhile, and the width is kept once let go.
    await run("window.edgeHeld = document.getElementById('sidebar-edge'); document.getElementById('message').focus(); true");
    await grab();
    await pull(60);
    const held = await look();
    check("dragged 60 px it is 292 px wide before it is let go, and nothing is kept yet", held.width === 292 && held.sizing && held.kept === null && held.told === "188,440,292", say(held));
    await run("paintSidebar(); true");
    await pull(80);
    const redrawn = await look();
    check("the side menu drawn again in mid-drag leaves the same edge in the hand", redrawn.width === 312 && redrawn.sizing && (await run("window.edgeHeld === document.getElementById('sidebar-edge')")) === true, say(redrawn));
    await letGo();
    const dropped = await look();
    check("let go, its width is kept and told", dropped.width === 312 && dropped.kept === "312" && !dropped.sizing && dropped.told === "188,440,312", say(dropped));
    check("and the message box kept its caret", dropped.focus === "message", say(dropped));

    // 3 and 4. Its limits, and a long name whole at the widest.
    await grab();
    await pull(700);
    await letGo();
    const most = await look();
    check("dragged far to the right it is 440 px wide", most.width === 440 && most.kept === "440" && most.told === "188,440,440", say(most));
    await point(700, 20);
    await sleep(400);
    check("there the long name is whole", (await cutName()) === false);
    await shot("resize-wide");
    await ownName();
    await grab();
    await pull(-400);
    await letGo();
    const least = await look();
    check("dragged far to the left it is 188 px wide", least.width === 188 && least.kept === "188" && least.told === "188,440,188", say(least));
    await still("resize-least");

    // 5. Home loses its three columns, and the layer of placed cards, as the drag passes 344 px, and gets them back.
    await keep(null);
    const key = await run("document.querySelector('.side.left .project-card[data-agent]').dataset.agent");
    await run(`saveCardPlaces({ [${JSON.stringify(key)}]: { x: 0, y: 0.5, h: 127 } }); paintMain(false); true`);
    const home = async () => {
      await sleep(1000);
      return run("({ layer: Boolean(document.getElementById('free-cards')), wide: homeWide(), sizing: document.documentElement.classList.contains('sizing'), ...standing() })");
    };
    const placed = await home();
    check("a card is placed on Home", placed.layer && placed.wide && placed.free.join() === key && !placed.wrong.length, say({ free: placed.free, wrong: placed.wrong }));
    await grab();
    await pull(130);
    const two = await home();
    check("past 344 px, before it is let go, Home has two columns and no layer for placed cards", two.sizing && !two.layer && !two.wide, say({ layer: two.layer, wide: two.wide, sizing: two.sizing }));
    check("its cards are clear of each other there, and what is stored is as it was", two.count > 0 && !two.wrong.length && two.places === placed.places, say({ wrong: two.wrong, places: [placed.places, two.places] }));
    await shot("resize-two-columns");
    await pull(60);
    const three = await home();
    check("back under it, still held, the three columns and the placed card are back", three.sizing && three.layer && three.wide && three.free.join() === key, say({ layer: three.layer, wide: three.wide, free: three.free }));
    check("the cards are clear of each other again, and what is stored is as it was", three.count === two.count && !three.wrong.length && three.places === placed.places, say({ wrong: three.wrong, places: [placed.places, three.places] }));

    // 6. The App opens at the width kept.
    await pull(88);
    await letGo();
    await reloadDemo();
    const again = await look();
    check("after a reload it is as wide as it was left", again.width === 320 && again.kept === "320" && again.told === "188,440,320", say(again));
    await run("saveCardPlaces({}); paintMain(false); true");

    // 7. A smaller window holds it back, and leaves what was chosen alone.
    await keep(400);
    await sizeWindow(1100, 820);
    await sleep(500);
    const small = await look();
    check("in a window 1100 px wide it gives way to 300 px, and says that is the most", small.width === 300 && small.told === "188,300,300" && small.kept === "400", say(small));
    await still("resize-window-1100");
    await grab();
    await letGo();
    check("a press without a move keeps the wider choice", (await look()).kept === "400", say(await look()));
    await grab();
    await pull(-40);
    const back = await look();
    await pull(0);
    await letGo();
    check("so does a drag that ends where it began", back.width === 260 && (await look()).kept === "400", say([back, await look()]));
    await run("document.getElementById('sidebar-edge').focus(); true");
    await press("ArrowRight");
    check("and an arrow key at the window's limit", (await look()).kept === "400", say(await look()));
    await sizeWindow(900, 820);
    await sleep(500);
    const tight = await look();
    check("at 900 px it is 188 px wide, with no edge to press", tight.width === 188 && !tight.edge && tight.kept === "400", say(tight));
    await sizeWindow(700, 820);
    await until("state.phone && Boolean(document.getElementById('tabbar'))", "the phone layout at 700 px");
    await sleep(300);
    const phone = await run("({ edge: Boolean(document.getElementById('sidebar-edge')), bar: document.getElementById('tabbar').getBoundingClientRect().width, kept: localStorage.getItem(SIDEBAR_WIDTH) })");
    check("at 700 px the phone layout has no edge, and its tab bar is as wide as the window", !phone.edge && phone.bar === 700 && phone.kept === "400", say(phone));
    await sizeWindow(1400, 820);
    await until("!state.phone && Boolean(document.getElementById('sidebar-edge'))", "the desktop layout again");
    await sleep(500);
    const grown = await look();
    check("in a window with room again it is as wide as it was chosen", grown.width === 400 && grown.edge && grown.kept === "400" && grown.told === "188,440,400", say(grown));

    // 8. A conversation beside Home keeps its place during a drag, and takes the page once the edge is let go with too little room left.
    await keep(null);
    const plan = await run("state.cards.find((card) => card.ask?.kind === 'plan' && card.title === 'Clearer message when a coupon has expired').id");
    await until(`Boolean(document.querySelector('.hub .project-card[data-card="${plan}"] [data-action="open"]'))`, "the card with a plan on Home");
    await run(`document.querySelector('.hub .project-card[data-card="${plan}"] [data-action="open"]').click(); true`);
    await until(`state.detail?.card.id === ${JSON.stringify(plan)} && !state.detail.shown && Boolean(document.getElementById('panel')) && Boolean(document.querySelector('#talk-bar #message'))`, "the conversation in the panel");
    await sleep(600);
    await typeInto("message", "Say which coupon it was");
    const talking = () => run(`({ open: state.openCard, panel: Boolean(document.getElementById('panel')), hub: Boolean(document.querySelector('.hub')), page: Boolean(document.querySelector('.main .detail-head')), words: document.getElementById('message')?.value ?? null, width: document.querySelector('.sidebar').getBoundingClientRect().width })`);
    await widen(300);
    await sleep(300);
    const beside = await talking();
    check("with the side menu 300 px wide the conversation stays beside Home", beside.width === 300 && beside.panel && beside.hub, say(beside));
    await still("resize-panel");
    await grab();
    await pull(60);
    await sleep(300);
    const pulled = await talking();
    check("at 360 px it is still there while the edge is held", pulled.width === 360 && pulled.panel && pulled.hub, say(pulled));
    await letGo();
    await sleep(400);
    const whole = await talking();
    check("let go, the conversation takes the page, with what was typed still in the box", whole.open === plan && !whole.panel && !whole.hub && whole.page && whole.words === "Say which coupon it was", say(whole));
    await run("closeCard(); true");
    await until("!state.openCard && Boolean(document.querySelector('.hub'))", "Home again");

    // 9. A double-click brings the usual width back, which is the window's.
    await sleep(600);
    await doubleClick();
    const usual = await look();
    check("a double-click brings 232 px back, and nothing is kept", usual.width === 232 && usual.kept === null && usual.told === "188,440,232", say(usual));
    await keep(280);
    await sizeWindow(1100, 820);
    await sleep(500);
    const chosen = await look();
    await doubleClick();
    const narrow = await look();
    check("in a window 1100 px wide it goes from the width chosen to the usual 188 px", chosen.width === 280 && narrow.width === 188 && narrow.kept === null, say([chosen, narrow]));

    // 10. The keyboard.
    await sizeWindow(1400, 820);
    await sleep(500);
    await run("document.getElementById('sidebar-edge').focus(); true");
    const keys = [];
    for (const key of ["ArrowRight", "ArrowLeft", "ArrowRight", "Enter", "ArrowRight", "Home"]) {
      await press(key);
      const seen = await look();
      keys.push([key, seen.width, seen.kept, seen.told.split(",")[2], seen.focus].join(" "));
    }
    check("the arrow keys move it 16 px, Enter and Home bring the usual width back, and the focus stays on it", keys.join("; ") === [
      "ArrowRight 248 248 248 sidebar-edge", "ArrowLeft 232 232 232 sidebar-edge", "ArrowRight 248 248 248 sidebar-edge", "Enter 232  232 sidebar-edge",
      "ArrowRight 248 248 248 sidebar-edge", "Home 232  232 sidebar-edge"].join("; "), keys.join("; "));

    // 11. A drag taken away, such as by the system.
    await keep(280);
    await grab();
    await pull(60);
    const taken = await look();
    await run("dispatchEvent(new PointerEvent('pointercancel')); true");
    const given = await look();
    await pull(90);
    await letGo();
    const after = await look();
    check("a drag that is cancelled goes back to the width before, and keeps nothing new", taken.width === 340 && [given, after].every((seen) => seen.width === 280 && seen.kept === "280" && !seen.sizing), say([taken, given, after]));

    // 12. The whiteboard is drawn for the room it has.
    const card = await run("state.cards.find((one) => one.title === 'Show delivery dates at checkout').id");
    await run(`selectProject(${JSON.stringify(card)}); navigate('whiteboard'); true`);
    await until(`state.view === 'whiteboard' && wb.loaded === ${JSON.stringify(card)} && Boolean(document.getElementById('wb-canvas'))`, "the whiteboard");
    await sleep(400);
    const board = () => run("(() => { const stage = wb.stage.getBoundingClientRect(); return { stage: stage.width, canvas: [wb.canvas.width, wb.canvas.height], room: [stage.width, stage.height].map((side) => Math.round(side * devicePixelRatio)) }; })()");
    const before = await board();
    await widen(360);
    await sleep(400);
    const smaller = await board();
    check("the whiteboard follows a drag, drawn at its new size", smaller.stage === before.stage - 80 && smaller.canvas.join() === smaller.room.join(), say([before, smaller]));
    await still("resize-whiteboard");
  } finally {
    await run("window.fixture = null; if (state.openCard) closeCard(); keepSidebarWidth(null); saveCardPlaces({}); true").catch(() => {});
    await cdp("Page.removeScriptToEvaluateOnNewDocument", { identifier: fixture.result.identifier });
    await cdp("Emulation.clearDeviceMetricsOverride", {});
  }
};

/**
 * A card's agent is its maker's mark, a button where its machine offers another agent. A pick shows at once, a
 * message sent meanwhile waits for the machine to take it and starts a new conversation with the new agent, and the
 * conversations before keep theirs. A refusal brings the agent before back, and a machine offering one agent shows
 * the mark alone.
 */
checks.switching = async () => {
  await openDemo();
  await sleep(1500);
  const shop = await run("state.projects.find((project) => project.name === 'Storefront').id");
  const markOf = (id) => `document.querySelector('.hub .project-card[data-project-id="${id}"] .agent-mark')`;
  const face = await run(`(() => { const mark = ${markOf(shop)}; return mark && { harness: mark.dataset.harness, label: mark.getAttribute('aria-label'), first: mark.parentElement.firstElementChild === mark.previousElementSibling && mark.previousElementSibling.classList.contains('mini-orb') }; })()`);
  check("a card starts with its agent's small orb and mark, a button naming the agent", face?.harness === "claude" && face.label === "Agent: Claude Code" && face.first, JSON.stringify(face));

  // The machine takes the pick only after a while, so a message sent meanwhile would otherwise reach the agent before.
  await run(`(() => {
    const standIn = window.invokeStandIn;
    window.invokeStandIn = (command, args) => command === 'set_harness' ? new Promise((done) => setTimeout(done, 1500)).then(() => standIn(command, args)) : standIn(command, args);
    return true;
  })()`);
  await run(`${markOf(shop)}.click(); true`);
  const menu = await run(`[...document.querySelectorAll('.menu[aria-label="Agent for Storefront"] .menu-item')].map((item) => ({ id: item.id, name: item.textContent, selected: item.classList.contains('selected') }))`);
  check("its mark lists the agents its machine offers, the current one picked", menu.map((item) => item.name).join() === "Claude Code,Codex,Gemini" && menu.find((item) => item.selected)?.id === "agent-claude", JSON.stringify(menu));
  await shot("switch-menu");
  // Its conversation has begun with Claude, so picking Codex starts a new agent beside it, with Codex.
  const pressed = await run(`(() => {
    document.getElementById('agent-codex').click();
    const mark = ${markOf(shop)};
    return { harness: mark?.dataset.harness, project: state.projects.find((project) => project.id === ${JSON.stringify(shop)}).harness, open: state.openCard };
  })()`);
  check("a pick on an agent that has begun opens a new agent with the pick, and the tile keeps its own",
    pressed.harness === "claude" && pressed.project === "codex" && pressed.open === "new:" + shop, JSON.stringify(pressed));
  await run("closeCard(); true");
  await until("!state.openCard", "Home again");

  // Said from Home at once: it waits for the switch, then starts a conversation with Codex.
  const said = "Add a size guide to product pages";
  await run(`selectProject(${JSON.stringify(shop)}); true`);
  await typeInto("message", said);
  await run("document.getElementById('send').click(); true");
  await until(`loadAll(), Boolean(state.cards.find((card) => card.title === ${JSON.stringify(said)})?.session_id)`, "Codex answering the new conversation", 15000);
  const after = await run(`(() => {
    const project = state.projects.find((one) => one.id === ${JSON.stringify(shop)});
    const fresh = state.cards.find((card) => card.title === ${JSON.stringify(said)});
    const old = state.cards.find((card) => card.title === 'Compress product images on upload');
    const mark = document.querySelector('.hub .project-card[data-card="' + fresh.id + '"] .agent-mark');
    return { project: project.harness, fresh: fresh.harness, old: old.harness, home: conversationFor(project)?.title ?? null, mark: mark?.dataset.harness, busy: mark?.getAttribute('aria-busy') ?? null };
  })()`);
  check("a message sent while the switch was on its way starts a new conversation with Codex", after.project === "codex" && after.fresh === "codex" && after.home === said, JSON.stringify(after));
  check("the conversation that was at work keeps Claude", after.old === "claude", JSON.stringify(after));
  check("the new agent's tile shows Codex, no longer grey once its machine has the pick", after.mark === "codex" && after.busy === null, JSON.stringify(after));
  const later = await run(`(() => {
    const old = state.cards.find((card) => card.title === 'Compress product images on upload');
    old.updated_at = Math.floor(Date.now() / 1000) + 60;
    return conversationFor(state.projects.find((one) => one.id === ${JSON.stringify(shop)}))?.title ?? null;
  })()`);
  check("Home keeps the Codex conversation when the Claude one moves on later", later === said, later);
  await shot("switch-home");

  // Each conversation shows whom it talks to before its name.
  const headOf = async (title) => {
    await run(`openCard(state.cards.find((card) => card.title === ${JSON.stringify(title)}).id); true`);
    await until(`state.detail?.card.title === ${JSON.stringify(title)} && Boolean(document.querySelector('.head-place .harness-mark'))`, `the conversation "${title}"`);
    return run("({ mark: document.querySelector('.head-place .harness-mark').dataset.harness, tip: document.getElementById('card-place').dataset.tip })");
  };
  const fresh = await headOf(said);
  check("the new conversation's head shows Codex's mark", fresh.mark === "codex" && fresh.tip.startsWith("Codex on"), JSON.stringify(fresh));
  await shot("switch-conversation");
  const old = await headOf("Compress product images on upload");
  check("and the earlier one still shows Claude's", old.mark === "claude" && old.tip.startsWith("Claude Code on"), JSON.stringify(old));
  await run("closeCard(); true");
  await until("!state.openCard", "Home again");

  // A machine that is off cannot take a pick, so the agent before comes back.
  // Off, with nothing at work, it is in the side menu alone.
  const billing = await run("state.projects.find((project) => project.name === 'Billing API').id");
  const menuMark = `document.querySelector('.sidebar .agent-mark[data-project-id="${billing}"]')`;
  await run(`${menuMark}.click(); true`);
  await run("document.getElementById('agent-agy').click(); true");
  await until(`!agentSwitches.has(${JSON.stringify(billing)})`, "the off machine's refusal");
  const refused = await run(`({ mark: ${menuMark}?.dataset.harness, project: state.projects.find((project) => project.id === ${JSON.stringify(billing)}).harness })`);
  check("a pick its machine cannot take puts the agent before back", refused.mark === "claude" && refused.project === "claude", JSON.stringify(refused));

  // On a phone the row starts with the mark too, and a machine offering one agent shows the mark without a menu.
  await cdp("Emulation.setDeviceMetricsOverride", { width: 390, height: 844, deviceScaleFactor: 2, mobile: true });
  await cdp("Emulation.setTouchEmulationEnabled", { enabled: true, maxTouchPoints: 5 });
  try {
    await until("state.phone === true", "a phone");
    await run(`(() => {
      const standIn = window.invokeStandIn;
      window.invokeStandIn = async (command, args) => {
        const answer = await standIn(command, args);
        if (command === 'api' && args?.method === 'GET' && args.path === '/v1/projects') return answer.map((project) => project.name === 'Marketing Site' ? { ...project, offered: ['codex'] } : project);
        return answer;
      };
      return true;
    })()`);
    await run("loadAll()");
    await sleep(400);
    const rows = await run(`(() => {
      const row = (name) => document.querySelector('#projects .home-row[data-project="' + name + '"]');
      const fresh = state.cards.find((card) => card.title === ${JSON.stringify(said)});
      return {
        shop: document.querySelector('#projects .home-row[data-card="' + fresh.id + '"] .agent-mark')?.dataset.harness ?? null,
        site: row('Marketing Site')?.querySelector('.harness-mark')?.dataset.harness ?? null,
        siteButton: Boolean(row('Marketing Site')?.querySelector('.agent-mark')),
      };
    })()`);
    check("a phone's row starts with its agent's mark, which switches it", rows.shop === "codex", JSON.stringify(rows));
    check("a machine offering one agent shows its mark without a menu", rows.site === "codex" && !rows.siteButton, JSON.stringify(rows));
    await shot("switch-phone");
  } finally {
    await cdp("Emulation.setTouchEmulationEnabled", { enabled: false });
    await cdp("Emulation.clearDeviceMetricsOverride", {});
  }
};

/** Lock: off changes nothing; on, the App hides behind its PIN pad until the PIN is right, on a desktop and a phone. */
checks.lock = async () => {
  await openDemo();
  const locked = () => run("Boolean(document.getElementById('lock-screen')) && document.getElementById('root').inert === true");
  const typed = () => run("document.getElementById('lock-pad-field')?.value.length ?? -1");
  const tap = async (pad, pin) => { for (const digit of pin) await run(`document.getElementById('${pad}-key-${digit}').click(); true`); };

  await run(hidePage);
  check("with Lock off, hiding the App changes nothing", !(await run("Boolean(document.getElementById('lock-screen'))")) && !(await run("document.getElementById('root').inert")));
  await run("showSettings('general'); true");
  await until("Boolean(document.getElementById('app-lock'))", "the Lock switch");
  check("Lock is off at first, with no PIN to change", (await run("document.getElementById('app-lock').getAttribute('aria-checked') === 'false' && !document.getElementById('change-pin')")) === true);

  // Turning it on asks for a new PIN twice.
  await run("document.getElementById('app-lock').click(); true");
  await until("Boolean(document.getElementById('pin-pad'))", "the new PIN's pad");
  await tap("pin-pad", "258");
  check("Next waits for four digits", (await run("document.getElementById('pin-next').disabled")) === true);
  await tap("pin-pad", "0");
  await shot("lock-new-pin");
  await run("document.getElementById('pin-next').click(); true");
  await until("document.getElementById('sheet-title')?.textContent === 'Repeat the PIN'", "the second pad");
  await tap("pin-pad", "1111");
  await until("document.getElementById('sheet-title')?.textContent === 'New PIN' && !document.getElementById('pin-error').hidden", "PINs that differ");
  check("PINs that differ are asked for again", (await run("document.getElementById('pin-error').textContent")) === "The PINs differ.");
  await tap("pin-pad", "2580");
  await run("document.getElementById('pin-next').click(); true");
  await until("document.getElementById('sheet-title')?.textContent === 'Repeat the PIN'", "the second pad again");
  await tap("pin-pad", "2580");
  await until("!document.querySelector('.scrim') && document.getElementById('app-lock')?.getAttribute('aria-checked') === 'true'", "Lock on");
  const kept = await run("({ record: JSON.parse(localStorage.getItem('unimatrix.lock')), plain: Object.keys(localStorage).some((key) => localStorage.getItem(key).includes('2580')) })");
  check("only a salted hash is kept", kept.record?.hash?.length > 20 && kept.record.salt?.length > 10 && !kept.plain, JSON.stringify(kept));
  check("and its PIN can be changed", (await run("Boolean(document.getElementById('change-pin'))")) === true);
  await run("document.getElementById('lock-settings').scrollIntoView({ block: 'center' }); true");
  await shot("lock-settings");

  // Hidden, it locks over a conversation whose agent asks a question. Keys 1 to 9 pick an answer and Escape
  // leaves a conversation, but behind the lock the keyboard reaches only the pad.
  const asking = await run("state.cards.find((card) => card.ask?.kind === 'question' && card.stage !== 'history').id");
  await run(`openCard(${JSON.stringify(asking)})`);
  await until("Boolean(document.getElementById('question-option-1'))", "the question's options");
  await sleep(300);
  const said = await run("state.detail.messages.length");
  await run("document.querySelector('.detail [data-tip]').dispatchEvent(new MouseEvent('mouseover', { bubbles: true })); true");
  await until("Boolean(document.querySelector('.tip:not([hidden])'))", "a tooltip");
  await run(hidePage);
  check("hidden, the App locks", await locked());
  check("a tooltip that was showing goes", !(await run("Boolean(document.querySelector('.tip:not([hidden])'))")));
  const covered = await run("[[10, 10], [innerWidth / 2, innerHeight / 2], [innerWidth - 20, innerHeight - 20], [120, innerHeight - 40]].every(([x, y]) => document.getElementById('lock-screen').contains(document.elementFromPoint(x, y)))");
  check("the lock covers the whole window", covered);
  await shot("lock-desktop");
  // A sheet that opens while locked, as an agent's ask can, is out of reach too.
  await run("window.behind = 0; openSheet('Behind the lock', h('div', { class: 'sheet-actions' }, h('button', { class: 'btn', id: 'behind', onClick: () => { window.behind++; } }, 'Behind'))); true");
  await sleep(100);
  const sheet = await run("({ inert: document.querySelector('.scrim').inert === true, focus: document.activeElement?.id ?? '', under: document.getElementById('lock-screen').contains(document.elementFromPoint(innerWidth / 2, innerHeight / 2)) })");
  await press(" ");
  await press("Enter");
  check("a sheet opened behind the lock is out of reach", sheet.inert && sheet.focus !== "behind" && sheet.under && (await run("window.behind")) === 0, JSON.stringify(sheet));
  await run("closeSheet(); true");
  await press("1");
  await press("Escape");
  await sleep(500);
  const still = await run(`({ open: state.openCard === ${JSON.stringify(asking)}, asks: state.detail?.card.ask?.kind ?? null, said: state.detail?.messages.length })`);
  check("keys type into the pad and never answer the question behind it", (await typed()) === 1 && still.open && still.asks === "question" && still.said === said, JSON.stringify(still));
  await press("Backspace");
  check("Backspace takes a digit away", (await typed()) === 0);

  await tap("lock-pad", "1111");
  await until("!document.getElementById('lock-error').hidden", "the wrong PIN");
  check("a wrong PIN says so and stays locked", (await run("document.getElementById('lock-error').textContent")) === "Wrong PIN." && (await locked()) && (await typed()) === 0);
  await shot("lock-wrong");
  for (const digit of "2580") await press(digit);
  await until("!document.getElementById('lock-screen')", "the right PIN typed");
  check("the right PIN, typed, unlocks", !(await run("document.getElementById('root').inert")));
  check("and the question still waits for its answer", (await run(`state.openCard === ${JSON.stringify(asking)} && state.detail?.card.ask?.kind === 'question' && Boolean(document.getElementById('question-option-1'))`)) === true);

  // Wrong again and again, the pad waits longer each time.
  await run(hidePage);
  await tap("lock-pad", "1111");
  await until("!document.getElementById('lock-error').hidden && document.getElementById('lock-pad-field').value === ''", "a first wrong PIN");
  await tap("lock-pad", "2222");
  await until("document.getElementById('lock-pad-field').value === '' && JSON.parse(localStorage.getItem('unimatrix.lock-tries') || '{}').count === 2", "a second wrong PIN");
  await tap("lock-pad", "3333");
  await until("document.getElementById('lock-error').textContent.startsWith('Try again in')", "the wait");
  await tap("lock-pad", "2580");
  check("the third wrong PIN makes the pad wait", (await run("document.getElementById('lock-pad-key-2').disabled")) && (await locked()) && (await typed()) === 0, await run("document.getElementById('lock-error').textContent"));
  await shot("lock-waiting");
  await until("!document.getElementById('lock-pad-key-2').disabled", "the end of the wait", 9000);
  await tap("lock-pad", "2580");
  await until("!document.getElementById('lock-screen')", "the right PIN after the wait");
  check("after the wait the right PIN unlocks", true);

  // Opened again, it starts locked.
  await reloadDemo();
  check("a fresh start is locked", await locked());
  await tap("lock-pad", "2580");
  await until("!document.getElementById('lock-screen')", "unlocked after the reload");

  // A phone: the pad fits, and the switch is there too.
  await cdp("Emulation.setDeviceMetricsOverride", { width: 390, height: 844, deviceScaleFactor: 2, mobile: true });
  await until("state.phone === true", "the phone layout");
  await sleep(400);
  await run(hidePage);
  const fits = await run("(() => { const keys = document.getElementById('lock-pad').getBoundingClientRect(); return keys.top > 0 && keys.bottom < innerHeight && keys.left > 0 && keys.right < innerWidth; })()");
  check("on a phone the pad fits the screen", (await locked()) && fits);
  await shot("lock-phone");
  await tap("lock-pad", "2580");
  await until("!document.getElementById('lock-screen')", "unlocked on the phone");
  await run("showSettings('general'); true");
  await until("Boolean(document.getElementById('app-lock'))", "the phone's Lock switch");
  await run("document.getElementById('change-pin').click(); true");
  await until("document.getElementById('sheet-title')?.textContent === 'Current PIN'", "the phone's PIN sheet");
  await sleep(600);
  check("the phone's PIN sheet fits, Cancel included", (await run("document.getElementById('pin-cancel').getBoundingClientRect().bottom <= innerHeight && document.querySelector('.sheet').scrollHeight <= document.querySelector('.sheet').clientHeight")) === true);
  await shot("lock-phone-sheet");
  await run("closeSheet(); true");
  await cdp("Emulation.clearDeviceMetricsOverride", {});
  await until("state.phone === false", "the desktop layout");
  await sleep(300);

  // Off again, with the current PIN.
  await run("showSettings('general'); true");
  await until("Boolean(document.getElementById('app-lock'))", "the Lock switch again");
  await run("document.getElementById('app-lock').click(); true");
  await until("document.getElementById('sheet-title')?.textContent === 'Current PIN'", "the current PIN's pad");
  await tap("pin-pad", "9999");
  await until("!document.getElementById('pin-error').hidden", "the wrong current PIN");
  check("turning it off needs the current PIN", (await run("localStorage.getItem('unimatrix.lock') !== null && document.getElementById('pin-error').textContent === 'Wrong PIN.'")) === true);
  await tap("pin-pad", "2580");
  await until("!document.querySelector('.scrim') && document.getElementById('app-lock')?.getAttribute('aria-checked') === 'false'", "Lock off");
  check("with it, Lock is off and the PIN gone", (await run("localStorage.getItem('unimatrix.lock') === null && localStorage.getItem('unimatrix.lock-tries') === null")) === true);
  await run(hidePage);
  check("and hiding the App no longer locks it", !(await run("Boolean(document.getElementById('lock-screen'))")));
};

/**
 * A phone, at a Pixel 9a's 411x923: four tab words that fit at a large text size on narrower ones too, the other sections under
 * More, the row of cards resting a card at a time in the middle, Home holding its repaint while the row is
 * touched, a conversation's header with nothing overlapping, and a board without panels or marks.
 */
checks.phone = async () => {
  await cdp("Emulation.setDeviceMetricsOverride", { width: 411, height: 923, deviceScaleFactor: 2.625, mobile: true });
  await cdp("Emulation.setTouchEmulationEnabled", { enabled: true, maxTouchPoints: 5 });
  // Nothing on a screen reaches past its right edge: a phone never scrolls sideways.
  const sideways = `(() => [...document.querySelectorAll('.main *, #tabbar *')].filter((node) => node.offsetParent !== null && node.getBoundingClientRect().right > innerWidth + 1 && !node.closest('.lights, .room-members')).map((node) => node.className || node.tagName).slice(0, 4))()`;
  // The orb in the tab bar's cradle, where it is on screen, and the bar's top.
  const orbPlace = `(() => {
    const bar = document.getElementById('tabbar');
    const orb = document.querySelector('#tabbar #cradle #dock-orb');
    if (!orb || bar.hidden || getComputedStyle(bar).display === 'none') return null;
    const box = orb.getBoundingClientRect();
    return { x: Math.round(box.left + box.width / 2), y: Math.round(box.top + box.height / 2), top: Math.round(bar.getBoundingClientRect().top), mid: Math.round(innerWidth / 2), size: Math.round(box.width) };
  })()`;
  const row = (name) => `document.querySelector('#projects .home-row[data-project=${JSON.stringify(name)}]')`;
  /**
   * The tab bar's words with their text at `scale` times its size, and a number of two digits on Decisions: whether each
   * is inside its own column and clear of the orb's disc, which reaches 54 px from its middle.
   */
  const tabWords = (scale) => run(`(() => {
    const tabs = [...document.querySelectorAll('#tabbar .tab')], own = document.querySelector('#nav-decisions .badge'), kept = own?.textContent;
    const number = own ?? document.querySelector('#nav-decisions .tab-label').appendChild(countBadge('decisions', 12));
    const scaled = [...tabs, number], sizes = scaled.map((node) => parseFloat(getComputedStyle(node).fontSize));
    scaled.forEach((node, index) => { node.style.fontSize = sizes[index] * ${scale} + 'px'; });
    number.textContent = '12';
    const cradle = document.getElementById('cradle').getBoundingClientRect();
    const lift = parseFloat(getComputedStyle(document.documentElement).getPropertyValue('--orb-lift'));
    const disc = { x: cradle.left + cradle.width / 2, y: cradle.top - lift };
    // How near a box comes to the disc's middle. A line has room above and below its letters, a fifth of it each.
    const off = (box, room) => Math.hypot(Math.max(box.left - disc.x, 0, disc.x - box.right), Math.max(box.top + box.height * room - disc.y, 0)) >= 54;
    const tenth = (value) => Math.round(value * 10) / 10;
    const words = tabs.map((tab) => {
      const word = tab.querySelector('.tab-label').firstChild, range = document.createRange();
      range.selectNodeContents(word);
      const box = range.getBoundingClientRect(), column = tab.getBoundingClientRect();
      return { word: word.textContent, width: tenth(box.width), column: tenth(column.width), inside: box.left >= column.left && box.right <= column.right, clear: off(box, 0.2) };
    });
    const box = number.getBoundingClientRect(), more = document.querySelector('#nav-more .tab-label').getBoundingClientRect();
    const badge = { left: tenth(box.left), right: tenth(box.right), more: tenth(more.left), inside: box.right <= Math.min(innerWidth, more.left), clear: off(box, 0) };
    scaled.forEach((node) => { node.style.fontSize = ''; });
    if (own) own.textContent = kept; else number.remove();
    return { words, badge };
  })()`);
  try {
    await openDemo();
    await until("state.phone === true && document.querySelectorAll('#projects .home-row').length > 2", "Home on a phone");
    await sleep(1800);

    // The tab bar: Home and Board, the orb's cradle, Decisions and More.
    const order = await run("[...document.getElementById('tabbar').children].map((node) => node.id)");
    check("the tab bar has Home and Board, the orb's cradle, then Decisions and More", order.join() === "nav-home,nav-board,cradle,nav-decisions,nav-more", JSON.stringify(order));
    const home = await run(orbPlace);
    check("the orb sits in the middle of the bar, half over the page", home && Math.abs(home.x - home.mid) <= 1 && home.y < home.top && home.y > home.top - home.size / 2, JSON.stringify(home));
    check("Home has no orb or box of its own", (await run("!document.querySelector('.main .orb-button, .main #message')")) === true);

    // Home lists what waits for the user first, then what works, what is ready, and last the machine that is off.
    const groups = await run("[...document.querySelectorAll('#projects .home-group')].map((group) => [group.dataset.group, [...group.querySelectorAll('.home-row')].map((one) => one.dataset.project || one.dataset.machine)])");
    const kinds = groups.map(([group]) => group.startsWith("machine:") ? "machine" : group);
    check("Home's groups come in order: waiting, working, ready, then the machine that is off", kinds.join() === "waiting,working,ready,machine", JSON.stringify(groups));
    // Storefront has three agents at work, each a row of its own, and so is its session in a terminal, which is in no
    // conversation; its idle conversations wait in its list.
    // Admin Dashboard's agent, whose plan is with its Director, waits on nothing of the user's: it is with those at work.
    check("Storefront and Mobile App wait, three Storefront agents and its terminal work beside Mobile App and Admin Dashboard's agent, its Director and Marketing Site are ready, MACBOOK's two are last",
      JSON.stringify(groups.map(([, rows]) => rows)) === JSON.stringify([["Storefront", "Mobile App"], ["Storefront", "Storefront", "Storefront", "Storefront", "Mobile App", "Admin Dashboard"], ["Admin Dashboard", "Marketing Site"], ["Billing API", "Data Pipeline"]]), JSON.stringify(groups));
    const decisions = await run(`({ storefront: [...${row("Storefront")}.querySelectorAll('.row-act')].map((button) => button.textContent), app: [...${row("Mobile App")}.querySelectorAll('.row-act')].map((button) => button.textContent),
      states: [...document.querySelectorAll('#projects .home-row .row-state')].map((word) => word.textContent) })`);
    check("the plan's row offers Proceed, the question's its two answers", decisions.storefront.join() === "Proceed" && decisions.app.join() === "Follow the phone,A switch of its own", JSON.stringify(decisions));
    check("each row says its state in a word or two, and the plan with its Director that it is with it", decisions.states.join() === "Brief,Question,Working,Working,Working,In a terminal,Working,With Director,Ready,Ready,Offline,Offline", JSON.stringify(decisions.states));
    // On the narrowest phone too that row keeps its agent's name, and says whose Director in its label and the word's tooltip.
    await sizePhone(360, 780);
    await sleep(500);
    const heldRow = await run(`(() => {
      const one = document.querySelector('#projects .home-row[data-held-by]'), name = one.querySelector('.agent-name'), word = one.querySelector('.row-state');
      one.scrollIntoView({ block: 'center' });
      return { by: one.dataset.heldBy, named: one.dataset.name, label: one.getAttribute('aria-label'), says: word.textContent, tip: word.dataset.tip ?? null, width: Math.round(name.getBoundingClientRect().width), whole: name.scrollWidth <= name.clientWidth };
    })()`);
    check("at 360 wide the held plan's row keeps its agent's name beside With Director", heldRow.says === "With Director" && (heldRow.width >= 120 || heldRow.whole), JSON.stringify(heldRow));
    check("and says whole whom it is with in its label and its tooltip", heldRow.by === "Admin Dashboard Director" && heldRow.label === `${heldRow.named}, With Admin Dashboard Director` && heldRow.tip === "With Admin Dashboard Director", JSON.stringify(heldRow));
    await shot("home-held-360");
    await run("document.querySelector('.main .page').scrollTop = 0; true");
    await cdp("Emulation.setDeviceMetricsOverride", { width: 411, height: 923, deviceScaleFactor: 2.625, mobile: true });
    await sleep(500);
    const named = await run("[...document.querySelectorAll('#projects .home-row[data-project=\"Storefront\"][data-card] .agent-name')].map((name) => name.textContent)");
    check("the rows of Storefront's agents are told apart by their numbers", new Set(named).size === named.length && named.every((name) => /^Storefront #\d$/.test(name)), JSON.stringify(named));

    // The agent at work: its live dot, a teal light along its foot, its line from the orb, and an arc on the orb's dial.
    const working = await run(`(() => {
      const one = document.querySelector('#projects .home-row .dot.pulse').closest('.home-row');
      const layer = document.querySelector('.lights').getBoundingClientRect();
      const orb = document.getElementById('dock-orb').getBoundingClientRect();
      const bar = document.getElementById('tabbar').getBoundingClientRect();
      return { dot: Boolean(one.querySelector('.dot.pulse')), sweep: getComputedStyle(one, '::after').animationName, lines: document.querySelectorAll('.lights .line.working').length,
        shown: [...document.querySelectorAll('.lights .line.working')].some((each) => each.style.display !== 'none'), arcs: orbs.dock.orb.workers,
        dots: document.querySelectorAll('#projects .home-row .dot.pulse').length, over: Number(getComputedStyle(document.querySelector('.lights')).zIndex) > Number(getComputedStyle(document.getElementById('tabbar')).zIndex),
        starts: [...document.querySelectorAll('.lights .line.working')].map((line) => line.getPointAtLength(0)).map((start) => ({ x: Math.round(start.x + layer.left - (orb.left + orb.width / 2)), y: Math.round(start.y + layer.top - bar.top) })) };
    })()`);
    check("phone keeps the gutter without desktop framing or trails", await run("!document.querySelector('.orb-guides, .trail')"));
    check("a row at work has its live dot and a light running along its foot", working.dot && working.sweep === "card-work", JSON.stringify(working));
    check("a line runs to each row at work from the orb, along the bar's top edge, over whatever passes under it", working.lines === working.dots && working.shown && working.over
      && working.starts.every((start) => start.x <= -40 && start.x >= -60 && start.y >= 0 && start.y <= 10), JSON.stringify(working));
    check("the orb's dial lights an arc for each row at work", working.arcs === working.dots && working.arcs >= 1, JSON.stringify(working));
    check("nothing on Home reaches past the screen's edge", (await run(sideways)).length === 0, JSON.stringify(await run(sideways)));
    await shot("phone-home");

    // A conversation waiting on a question: the question floats over the box, and the box is over the orb.
    await run("openCard(state.cards.find((card) => card.title === 'Dark mode for the settings screen').id); true");
    await until("Boolean(document.getElementById('question-panel')) && Boolean(document.getElementById('message-bar'))", "the question's conversation");
    await sleep(400);
    const asking = await run(`(() => {
      const panel = document.getElementById('question-panel').getBoundingClientRect();
      const box = document.getElementById('message-bar').getBoundingClientRect();
      const orb = document.getElementById('dock-orb').getBoundingClientRect();
      return { panel: Math.round(panel.bottom), box: [Math.round(box.top), Math.round(box.bottom)], orb: Math.round(orb.top + orb.height / 2 - 54), shadow: getComputedStyle(document.getElementById('question-panel')).boxShadow !== 'none' };
    })()`);
    check("what the agent waits on floats over the box, and the box is over the orb", asking.panel <= asking.box[0] && asking.box[1] <= asking.orb + 4 && asking.shadow, JSON.stringify(asking));
    // While a voice is heard, its chip sits beside the orb on the bar, clear of the box.
    const chip = await run(`(() => {
      const name = orbs.dock.targets.querySelector('.target'), was = name.textContent;
      orbs.dock.root.classList.add('active');
      name.textContent = 'Mobile App';
      const caption = orbs.dock.root.querySelector('.orb-caption').getBoundingClientRect();
      const box = document.getElementById('message-bar').getBoundingClientRect();
      orbs.dock.root.classList.remove('active');
      name.textContent = was;
      return { top: Math.round(caption.top), left: Math.round(caption.left), right: Math.round(caption.right), box: Math.round(box.bottom), width: innerWidth };
    })()`);
    check("in a conversation the voice chip sits beside the orb, clear of the box and on the screen", chip.top >= chip.box && chip.left >= 0 && chip.right <= chip.width / 2, JSON.stringify(chip));
    await shot("phone-conversation-ask");
    // Hide folds the question to one line above the box, so the conversation and its images show; a tap on the line opens it again.
    const folding = () => run(`(() => {
      const panel = document.getElementById('question-panel');
      return { folded: panel?.hasAttribute('data-folded') ?? null, height: Math.round(panel?.getBoundingClientRect().height ?? 0),
        options: document.querySelectorAll('#question-panel .question-option').length, messages: Math.round(document.getElementById('messages').getBoundingClientRect().height),
        gist: document.getElementById('question-gist')?.textContent ?? null };
    })()`);
    const unfolded = await folding();
    await run("document.getElementById('question-hide').click(); true");
    await until("Boolean(document.getElementById('question-show'))", "the folded question");
    const folded = await folding();
    check("Hide folds the question to one line, and the conversation gets the room", folded.folded && folded.height < 70 && folded.options === 0 && folded.messages > unfolded.messages + 100
      && folded.gist?.startsWith("Should the settings screen"), JSON.stringify({ unfolded, folded }));
    await run("loadAll(); true");
    await sleep(600);
    check("a refresh keeps the question folded", (await folding()).folded === true);
    await shot("phone-conversation-ask-folded");
    await run("document.getElementById('question-show').click(); true");
    await until("Boolean(document.getElementById('question-option-1'))", "the question opened again");
    const reopened = await folding();
    check("a tap on the line opens the question again", reopened.folded === false && reopened.options === unfolded.options && Boolean(await run("Boolean(document.getElementById('question-hide'))")), JSON.stringify(reopened));
    await run("closeCard(); true");
    await until("!state.openCard && Boolean(document.querySelector('#projects .home-row'))", "Home after the question");
    await sleep(400);

    // Deciding on Home: an answer's button answers, and Proceed proceeds, each through the same path as the conversation.
    const askOf = (name) => run(`(state.cards.find((card) => card.project_name === ${JSON.stringify(name)} && card.ask && card.ask.kind !== 'permission') ?? null)?.ask?.kind ?? null`);
    await run(`[...${row("Mobile App")}.querySelectorAll('.row-act')].find((button) => button.textContent === 'Follow the phone').click(); true`);
    await until(`(state.cards.find((card) => card.title === 'Dark mode for the settings screen')?.ask ?? null) === null`, "the question answered from Home");
    check("an answer's button on Home answers the question", (await askOf("Mobile App")) === null);
    await run(`${row("Storefront")}.querySelector('[data-action="proceed"]').click(); true`);
    await until(`(state.cards.find((card) => card.title === 'Clearer message when a coupon has expired')?.ask ?? null) === null`, "the plan proceeded from Home");
    check("Proceed on Home proceeds with the plan", (await run("['queued', 'running'].includes(state.cards.find((card) => card.title === 'Clearer message when a coupon has expired').stage)")) === true);
    await sleep(600);

    // A long press adds a row to whom the orb talks to, without opening it, and the blue ring shows on each.
    await run("selectProject(state.projects.find((project) => project.name === 'Marketing Site').id); true");
    await run(`${row("Admin Dashboard")}.dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, cancelable: true })); true`);
    await sleep(200);
    const held = await run("({ open: state.openCard, picked: [...document.querySelectorAll('#projects .home-row.picked')].map((one) => one.dataset.project), to: selectedIds().map((id) => state.projects.find((project) => project.id === projectOfKey(id)).name) })");
    check("a long press adds the row without opening it, ringed in blue", !held.open && held.picked.join() === "Admin Dashboard,Marketing Site" && held.to.join() === "Marketing Site,Admin Dashboard", JSON.stringify(held));
    await sleep(800);
    const ring = await run(`getComputedStyle(${row("Admin Dashboard")}).boxShadow`);
    check("the ring is the action blue", ring.includes("rgb(10, 109, 230)"), ring);

    // A tap opens the row's conversation and makes its agent the one the orb talks to. In the conversation the bar keeps only the cradle.
    await run(`${row("Marketing Site")}.scrollIntoView({ block: 'center' }); true`);
    await sleep(200);
    const [tapX, tapY] = await middleOf('#projects .home-row[data-project="Marketing Site"] .agent-name');
    await cdp("Input.dispatchTouchEvent", { type: "touchStart", touchPoints: [{ x: tapX, y: tapY }] });
    await cdp("Input.dispatchTouchEvent", { type: "touchEnd", touchPoints: [] });
    await until("Boolean(state.openCard) && Boolean(document.getElementById('message'))", "the conversation from a tap");
    await sleep(500);
    const opened = await run("({ title: state.detail.card.title, to: selectedIds().map((id) => state.projects.find((project) => project.id === projectOfKey(id)).name), tabs: document.querySelectorAll('#tabbar .tab').length, stage: Boolean(document.querySelector('.main .orb-button')) })");
    check("a tap opens its conversation, and the orb talks to it alone", opened.title === "Faster home page" && opened.to.join() === "Marketing Site", JSON.stringify(opened));
    const cradle = await run(orbPlace);
    check("in the conversation the bar keeps only the orb's cradle, and the page has no orb of its own", cradle && opened.tabs === 0 && !opened.stage, JSON.stringify({ cradle, opened }));
    const doc = await run(`(() => {
      const box = document.getElementById('message-bar').getBoundingClientRect();
      const mine = document.querySelector('.message.you');
      return { whos: [...document.querySelectorAll('.message .who')].map((who) => who.textContent), bubble: getComputedStyle(mine.querySelector('.body')).backgroundColor, boxBottom: Math.round(box.bottom) };
    })()`);
    check("the conversation reads as a document: who said it, then what, without bubbles", doc.whos[0] === "You" && doc.whos.includes("Marketing Site") && doc.bubble === "rgba(0, 0, 0, 0)", JSON.stringify(doc));
    check("the box sits above the orb", doc.boxBottom <= cradle.y - cradle.size / 2 + 4, JSON.stringify({ doc, cradle }));
    const head = await run(`(() => {
      const box = (id) => { const r = document.getElementById(id).getBoundingClientRect(); return { l: Math.round(r.left), r: Math.round(r.right), t: Math.round(r.top), b: Math.round(r.bottom) }; };
      return { back: box('back'), action: box('close-card'), title: box('card-place'), width: innerWidth };
    })()`);
    const apart = (a, b) => a.r <= b.l || b.r <= a.l || a.b <= b.t || b.b <= a.t;
    check("a conversation's Back, action and title don't overlap", apart(head.back, head.action) && apart(head.back, head.title) && apart(head.action, head.title) && head.action.r <= head.width, JSON.stringify(head));
    check("nothing in the conversation reaches past the screen's edge", (await run(sideways)).length === 0, JSON.stringify(await run(sideways)));
    await shot("phone-conversation");
    // The project's sheet, from its name, has what its desktop card has buttons for: its voice and auto-approve.
    await run("document.getElementById('conversations').click(); true");
    await until("Boolean(document.getElementById('about-project'))", "About in the conversations' menu");
    const menuIds = () => run("[...document.querySelectorAll('.menu .menu-item.action')].map((item) => item.id)");
    const alone = await menuIds();
    check("the only agent of its project has one About and Whiteboard",
      alone.join() === "new-conversation,rename-agent,about-project,whiteboard-link", JSON.stringify(alone));
    await run("document.getElementById('about-project').click(); true");
    await until("Boolean(document.getElementById('card-controls'))", "the project's sheet");
    const voiceSwitch = () => run("document.getElementById('card-voice').getAttribute('aria-checked')");
    const heard = await voiceSwitch();
    await run("document.getElementById('card-voice').click(); true");
    await sleep(100);
    const muted = { switch: await voiceSwitch(), kept: await run("isMuted(state.projects.find((project) => project.name === 'Marketing Site').id)") };
    check("the project's sheet has its voice and auto-approve, and its voice switches off", heard === "true" && muted.switch === "false" && muted.kept === true && (await run("Boolean(document.getElementById('card-auto'))")), JSON.stringify({ heard, muted }));
    await run("document.getElementById('card-voice').click(); closeSheet(); true");
    await sleep(300);
    await run("closeCard(); true");
    await until("!state.openCard && Boolean(document.querySelector('#projects .home-row'))", "Home again");
    await sleep(300);
    check("back on Home, the ring is on the agent last opened", (await run("[...document.querySelectorAll('#projects .home-row.picked')].map((one) => one.dataset.project).join()")) === "Marketing Site");
    // However a conversation was opened, the ring follows it.
    await run("openCard(state.cards.find((card) => card.project_name === 'Admin Dashboard' && card.stage !== 'history').id); true");
    await until("Boolean(state.openCard) && Boolean(document.getElementById('message'))", "a conversation opened without its row");
    await run("closeCard(); true");
    await until("!state.openCard && Boolean(document.querySelector('#projects .home-row'))", "Home once more");
    await sleep(300);
    check("a conversation opened any other way moves the ring too", (await run("[...document.querySelectorAll('#projects .home-row.picked')].map((one) => one.dataset.project).join()")) === "Admin Dashboard");

    // What a desktop has beside a conversation's title is in its menu, the agent's own sheet and its whiteboard, but for its
    // board card, whose title is under the name. Each leaves Back as it should be, with nothing left in the way.
    const talk = await run("(({ id, project_id }) => ({ id, project_id }))(state.cards.find((card) => card.title === 'Compress product images on upload'))");
    const openMenuOf = async (id) => {
      await run(`openCard(${JSON.stringify(id)}); true`);
      await until(`state.openCard === ${JSON.stringify(id)} && state.detail?.card.id === ${JSON.stringify(id)} && !state.detail.shown && Boolean(document.getElementById('conversations'))`, "a conversation on a phone");
      await sleep(500);
      await run("document.getElementById('conversations').click(); true");
      await until("Boolean(document.querySelector('.menu #about-project'))", "its menu");
      await sleep(250);
    };
    const chooseInMenu = async (id) => { await run(`document.querySelector('.menu #${id}').click(); true`); };
    const steps = () => run("({ entries: back.entries, quiet: back.quiet })");
    await openMenuOf(talk.id);
    const menu = await run(`(() => {
      const word = (id) => { const item = document.querySelector('.menu #' + id); return item && [...(item.children.length ? item.children : [item])].map((part) => part.textContent); };
      return { label: agentLabel(state.detail.card), agent: word('about-agent'), project: word('about-project'), whiteboard: word('whiteboard-link'), board: word('board-link'), cards: state.detail.tasks.map((task) => task.id),
        cut: [...document.querySelectorAll('.menu .menu-item.action')].filter((item) => item.scrollWidth > item.clientWidth + 1).map((item) => item.id), right: document.querySelector('.menu').getBoundingClientRect().right <= innerWidth };
    })()`);
    check("a phone's conversation has its agent's About, its project's and Whiteboard in its menu, and no board card",
      /^Storefront #\d$/.test(menu.label) && JSON.stringify([menu.agent, menu.project, menu.whiteboard, menu.board]) === JSON.stringify([[`About ${menu.label}`], ["About Storefront"], ["Whiteboard"], null])
        && menu.cut.length === 0 && menu.right, JSON.stringify(menu));
    await shot("conversation-menu-phone");
    const mutes = () => run(`(() => {
      const others = agentsOf(state.projects.find((one) => one.id === ${JSON.stringify(talk.project_id)})).filter((card) => card.id !== ${JSON.stringify(talk.id)});
      return { title: document.getElementById('sheet-title').textContent, agent: isMuted(${JSON.stringify(talk.project_id)}, ${JSON.stringify(talk.id)}), project: isMuted(${JSON.stringify(talk.project_id)}), others: others.filter((card) => isMuted(card.project_id, card.id)).length, of: others.length };
    })()`);
    const pressVoice = async () => { await run("document.getElementById('card-voice').click(); true"); await sleep(150); };
    await chooseInMenu("about-agent");
    await until("Boolean(document.getElementById('card-controls'))", "the agent's sheet");
    await pressVoice();
    const one = await mutes();
    check("its agent's About switches off that agent's voice alone", one.title === menu.label && one.agent && !one.project && one.others === 0 && one.of > 0, JSON.stringify(one));
    await pressVoice();
    await run("closeSheet(); true");
    await sleep(400);
    await openMenuOf(talk.id);
    await chooseInMenu("about-project");
    await until("Boolean(document.getElementById('card-controls'))", "the project's sheet from an agent of several");
    await pressVoice();
    const all = await mutes();
    check("its project's About still switches off every agent's", all.title === "Storefront" && all.project && all.others === all.of, JSON.stringify(all));
    await pressVoice();
    check("and on again", !(await mutes()).agent, JSON.stringify(await mutes()));
    await run("closeSheet(); true");
    await sleep(400);
    await run(`openCard(${JSON.stringify(talk.id)}); true`);
    await until(`state.openCard === ${JSON.stringify(talk.id)} && !state.detail?.shown && Boolean(document.getElementById('board-link'))`, "its board card's title under its name");
    await sleep(500);
    const inTalk = await steps();
    await run("document.getElementById('board-link').click(); true");
    await until("Boolean(document.getElementById('task-sheet'))", "its board card from its title");
    await sleep(500);
    const onSheet = { task: await run("board.openTask"), open: await run("state.openCard"), ...(await steps()) };
    check("the title under its name opens the card the conversation carries out, over the conversation", menu.cards.length === 1 && onSheet.task === menu.cards[0] && onSheet.open === talk.id
      && onSheet.entries === inTalk.entries + 1 && onSheet.quiet === 0, JSON.stringify({ inTalk, onSheet }));
    await run("pressBack(); true");
    await until("!document.querySelector('.scrim')", "the card's sheet closed by Back");
    await sleep(300);
    const offSheet = { open: await run("state.openCard"), ...(await steps()) };
    check("and one Back closes it, in the conversation", offSheet.open === talk.id && offSheet.entries === inTalk.entries, JSON.stringify({ inTalk, offSheet }));
    await openMenuOf(talk.id);
    await chooseInMenu("whiteboard-link");
    await until(`state.view === 'whiteboard' && wb.cardId === ${JSON.stringify(talk.id)}`, "its whiteboard from the menu");
    await sleep(600);
    const onWhiteboard = { open: await run("state.openCard"), ...(await steps()) };
    check("Whiteboard opens the conversation's own, with nothing left for Back to undo", !onWhiteboard.open && onWhiteboard.entries === 0 && onWhiteboard.quiet === 0, JSON.stringify(onWhiteboard));
    await run("navigate('home'); true");
    await until("Boolean(document.querySelector('#projects .home-row'))", "Home after the menu");
    await sleep(300);

    // What is said where the microphone was refused names what refused it: the phone's settings, or Windows.
    const refused = await run(`(() => {
      const kept = state.session.mobile;
      const said = (mobile) => { state.session.mobile = mobile; return microphoneMessage({ name: 'NotAllowedError' }); };
      try { return { phone: said(true), computer: said(false) }; } finally { state.session.mobile = kept; }
    })()`);
    check("a refused microphone points to the phone's settings on a phone and to Windows' on a computer",
      refused.phone === "Allow the microphone for UniMatrix in the phone's settings." && refused.computer === "Windows is blocking microphone access. Allow it in Privacy settings.", JSON.stringify(refused));

    // Before there is an agent to talk to, the bar is four words, with no orb.
    const bare = await run("(() => { const kept = state.projects; state.projects = []; paintSidebar(); const look = { bare: document.getElementById('tabbar').classList.contains('bare'), cradle: Boolean(document.getElementById('cradle')), tabs: document.querySelectorAll('#tabbar .tab').length }; state.projects = kept; paintSidebar(); return look; })()");
    check("with no agent to talk to, the bar has its four words and no orb", bare.bare && !bare.cradle && bare.tabs === 4, JSON.stringify(bare));

    // More holds the sections a phone opens less often.
    await run("document.getElementById('nav-more').click(); true");
    await until("Boolean(document.getElementById('more-list'))", "More's sheet");
    check("More lists Rooms, Whiteboard, Scheduled, Spoken, History and Files", (await run("[...document.querySelectorAll('#more-list .more-row')].map((one) => one.id).join()")) === "nav-rooms,nav-whiteboard,nav-scheduled,nav-spoken,nav-history,nav-files");
    await shot("phone-more");
    await sleep(500);
    await run("document.getElementById('nav-history').click(); true");
    await until("state.view === 'history' && !document.querySelector('.scrim')", "History from More");
    await sleep(300);
    check("its History opens History, with More the current tab", (await run("document.getElementById('nav-more').getAttribute('aria-current') === 'page' && !document.getElementById('nav-home').hasAttribute('aria-current')")) === true);
    // Files from More: a row an image, its thumbnail, what it shows and its project, and nothing past the edge.
    await run("document.getElementById('nav-more').click(); true");
    await until("Boolean(document.getElementById('more-list'))", "More's sheet again");
    await sleep(500);
    await run("document.getElementById('nav-files').click(); true");
    await until("state.view === 'files' && !document.querySelector('.scrim') && Boolean(document.querySelector('#files .file-row .image-thumb img'))", "Files from More");
    const fileRow = await run(`(() => { const row = document.querySelector('#files .file-row'); const shown = [...row.children].filter((cell) => cell.offsetParent !== null); return { cells: shown.map((cell) => cell.className), tall: Math.round(row.getBoundingClientRect().height) }; })()`);
    check("on a phone a Files row is its thumbnail, what it shows and its project", fileRow.cells.length === 3 && fileRow.cells[0].includes("image-thumb") && fileRow.tall >= 56, JSON.stringify(fileRow));
    check("and Files reaches no further than the screen", (await run(sideways)).length === 0, JSON.stringify(await run(sideways)));
    await shot("phone-files");
    // Conversation from an open image: the viewer's Back step and the conversation's screen happen together, and one Back
    // still lands on Files.
    await run("document.querySelector('#files .file-row').click(); true");
    await until(`${VIEWED} && Boolean(document.getElementById('image-conversation'))`, "the image open on a phone");
    await sleep(500);
    await run("document.getElementById('image-conversation').click(); true");
    await until("Boolean(state.openCard) && !document.querySelector('.scrim')", "its conversation on a phone");
    await sleep(700);
    const fromFiles = await run("({ card: state.openCard, scrim: Boolean(document.querySelector('.scrim')), entries: back.entries })");
    check("on a phone Conversation opens the conversation and stays open", Boolean(fromFiles.card) && !fromFiles.scrim && fromFiles.entries === 1, JSON.stringify(fromFiles));
    await run("pressBack(); true");
    await until("!state.openCard && state.view === 'files'", "Files again after Back");
    await sleep(400);
    check("and one Back lands on Files", (await run("!state.openCard && state.view === 'files' && back.entries === 0 && !document.querySelector('.scrim')")) === true);
    const counts = await run(`(() => {
      const counted = () => ['home', 'decisions', 'more'].map((view) => document.querySelector('#nav-' + view + ' .badge')?.textContent ?? null);
      const before = counted(), waits = waitingCount();
      const card = state.cards.find((candidate) => candidate.stage !== 'history' && !candidate.ask);
      card.ask = { id: 'check-secret', kind: 'permission', secret: 'STRIPE_KEY', action: 'Use STRIPE_KEY' };
      paintSidebar();
      return { before, after: counted(), waits };
    })()`);
    check("what waits is counted on Decisions, a secret too, and neither on Home nor on More",
      JSON.stringify(counts.before) === JSON.stringify([null, counts.waits ? String(counts.waits) : null, null]) && JSON.stringify(counts.after) === JSON.stringify([null, String(counts.waits + 1), null]), JSON.stringify(counts));
    await run("loadAll(); true");
    await sleep(400);

    // The Board keeps Next on screen even when empty, so it can be locked before any cards arrive.
    await run("chooseBoardProjectQuietly(state.projects.find((project) => project.name === 'Storefront').id); navigate('board'); true");
    await until("document.querySelectorAll('.task').length > 0", "the board's cards");
    await sleep(300);
    const board = await run(`(() => {
      const live = document.querySelector('.task[data-lane="in_progress"]:has(.dot.pulse)');
      return { lanes: [...document.querySelectorAll('#board .lane')].map((lane) => lane.dataset.lane), switch: Boolean(document.querySelector('.board-wrap .segmented')),
        marks: [...document.querySelectorAll('.task .harness-mark')].filter((mark) => mark.offsetParent !== null).length,
        live: live && { word: live.querySelector('.task-status').textContent,
          expected: (() => {
            const task = board.tasks.find(task => task.id === live.dataset.task);
            const item = state.activity.find(item => item.card_id === task.card_id);
            return stepOf(item) ? onceWords(currentAction(item)) : "Working";
          })(), sweep: getComputedStyle(live, '::after').animationName }, orb: Boolean(document.querySelector('#tabbar #dock-orb')) };
    })()`);
    check("the Board lists every lane with cards and an empty Next with Lock", board.lanes.join() === "ideas,todo,next,in_progress,done" && !board.switch && board.marks === 0
      && await run("document.getElementById('lock-next')?.textContent === 'Lock' && !document.querySelector('#start-next')"), JSON.stringify(board));
    check("its card at work has the live dot, its action on the right, and the light along its foot", board.live && board.live.word === board.live.expected && board.live.sweep === "card-work", JSON.stringify(board.live));
    check("the orb stays in its cradle on the Board", board.orb && Boolean(await run(orbPlace)));
    check("nothing on the Board reaches past the screen's edge", (await run(sideways)).length === 0, JSON.stringify(await run(sideways)));
    await shot("phone-board");

    await run("document.getElementById('lock-next').click(); true");
    await until("document.querySelector('#lock-next:enabled')?.textContent === 'Unlock' && !board.pending.size", "the demo taking Lock");
    check("Next says Locked and offers Unlock", await run("document.querySelector('.lane[data-lane=next][data-locked=true] .lane-locked')?.textContent === 'Locked'"));
    await run("document.querySelector('.task[data-title=\"Free shipping banner\"]').click(); true");
    await until("Boolean(document.querySelector('#task-to-next:enabled'))", "Add to Next on a briefed card");
    await run("document.getElementById('task-to-next').click(); true");
    await until("!board.pending.size && !board.asking && Boolean(document.getElementById('task-start'))", "the card in Next after the move");
    check("the card moved while locked and both Starts are disabled", await run("Boolean(document.querySelector('#start-next:disabled') && document.querySelector('#task-start:disabled'))"));
    await run("closeSheet(); true");
    await until("!document.querySelector('.scrim') && back.quiet === 0", "the Board after closing the card");
    await run("document.getElementById('lock-next').click(); true");
    await until("document.querySelector('#lock-next:enabled')?.textContent === 'Lock' && !board.pending.size", "the demo taking Unlock");
    check("Unlock enables Start again", await run("Boolean(document.querySelector('.lane[data-lane=next][data-locked=false] #start-next:enabled'))"));

    // Rooms, from More, has the orb in its cradle too, and an open room's box sits above it. Settings has neither bar nor orb.
    await run("document.getElementById('nav-more').click(); true");
    await until("Boolean(document.getElementById('nav-rooms'))", "Rooms under More");
    await sleep(500);
    await run("document.getElementById('nav-rooms').click(); true");
    await until("state.view === 'rooms' && !document.querySelector('.scrim') && Boolean(document.querySelector('.rooms-page'))", "Rooms");
    await sleep(300);
    check("Rooms opens from More, which is the current tab", (await run("document.getElementById('nav-more').getAttribute('aria-current')")) === "page");
    check("the orb stays in its cradle in Rooms", Boolean(await run(orbPlace)));
    await shot("phone-rooms");
    await run("openRoomPage(rooms.list[0].id); true");
    await until("Boolean(document.getElementById('room-message'))", "an open room's box");
    await sleep(500);
    const room = await run(`(() => {
      const box = document.getElementById('room-composer').getBoundingClientRect();
      const orb = document.getElementById('dock-orb').getBoundingClientRect();
      return { box: Math.round(box.bottom), disc: Math.round(orb.top + orb.height / 2 - 54) };
    })()`);
    check("an open room's box sits above the orb", room.box <= room.disc + 4, JSON.stringify(room));
    check("nothing in the room reaches past the screen's edge", (await run(sideways)).length === 0, JSON.stringify(await run(sideways)));
    await shot("phone-room");
    await run("showSettings('general'); true");
    await until("state.view === 'settings'", "Settings");
    check("Settings has no tab bar and no orb", (await run(orbPlace)) === null);

    // A narrow phone, 360 wide: Home doesn't scroll sideways.
    await cdp("Emulation.setDeviceMetricsOverride", { width: 360, height: 780, deviceScaleFactor: 3, mobile: true });
    await run("navigate('home'); true");
    await until("Boolean(document.querySelector('#projects .home-row'))", "Home at 360 wide");
    await sleep(600);
    check("at 360 wide nothing on Home reaches past the screen's edge", (await run(sideways)).length === 0, JSON.stringify(await run(sideways)));
    await shot("phone-home-360");
    // The two words right of the orb share their half of the bar as they need, on every width.
    for (const [width, height] of [[411, 923], [360, 780], [320, 640]]) {
      await cdp("Emulation.setDeviceMetricsOverride", { width, height, deviceScaleFactor: 2.625, mobile: true });
      await sleep(400);
      for (const scale of [1, 1.3]) {
        const found = await tabWords(scale);
        check(`at ${width} wide each word is inside its column and clear of the orb${scale > 1 ? ", also with text at 130 %" : ""}`, found.words.length === 4 && found.words.every((tab) => tab.inside && tab.clear), JSON.stringify(found.words));
        check(`and there a number of two digits on Decisions keeps to the screen, off the orb and off More${scale > 1 ? ", also with text at 130 %" : ""}`, found.badge.inside && found.badge.clear, JSON.stringify(found.badge));
      }
      await shot(`phone-tabs-${width}`);
    }
    await cdp("Emulation.setDeviceMetricsOverride", { width: 360, height: 780, deviceScaleFactor: 3, mobile: true });
    await sleep(400);
    // A project's sheet with a line to play again has four buttons, which take a second row where one has no room for them.
    await run("window.keptReplayable = replayable; replayable = (project) => Boolean(project); openCardFacts(state.projects.find((project) => project.name === 'Storefront')); true");
    await until("Boolean(document.getElementById('card-replay'))", "a project's sheet with Replay");
    await sleep(500);
    const replay = await misfits(".facts-sheet + .sheet-actions");
    check("at 360 wide New agent, Hide, Replay and Close fit the project's sheet", allFit(replay) && (await run("Boolean(document.querySelector('.facts-sheet + .sheet-actions #card-hide'))")), JSON.stringify(replay));
    await run("replayable = window.keptReplayable; closeSheet(); true");

    // An idle agent that waits for something other than the user says so on its row, also while it still has its board card.
    const waiting = await run(`(() => {
      const kept = state.cards, project = state.projects.find((one) => one.name === "Marketing Site");
      try {
        state.cards = kept.map((card) => (card.project_id === project.id && card.stage !== "history" ? { ...card, waits_for: "check", task: { id: "task-waits", title: "Faster home page", more: 0 } } : card));
        const tiles = phoneTiles(project), { group, node } = homeRow(tiles[0], tiles), line = node.querySelector(".row-line");
        return { group, word: node.querySelector(".row-state").textContent, line: line.textContent, task: line.dataset.task ?? null, tip: node.dataset.tip ?? null, state: node.dataset.state,
          orb: node.querySelector(".mini-orb")?.dataset.mood ?? null };
      } finally { state.cards = kept; }
    })()`);
    check("the row of an idle agent that waits for the check says Waiting, and Waits for the check under it", waiting.word === "Waiting" && waiting.line === "Waits for the check" && waiting.task === null, JSON.stringify(waiting));
    check("it stays under Ready with its rose orb, and has no tooltip for what is on screen", waiting.group === "ready" && waiting.state === "waiting-on" && waiting.orb === "waiting-on" && waiting.tip === null, JSON.stringify(waiting));

    // A long name over its conversation takes a second line in place of losing its end.
    const lead = await run("state.cards.find((card) => card.project_name === 'Admin Dashboard' && isDirector(card) && card.stage !== 'history').id");
    await run(`openCard(${JSON.stringify(lead)}); true`);
    await until(`state.openCard === ${JSON.stringify(lead)} && Boolean(document.querySelector('#card-place .truncate'))`, "the Director's conversation at 360 wide");
    await sleep(500);
    const heading = await run(`(() => {
      const name = document.querySelector('#card-place .truncate'), line = parseFloat(getComputedStyle(name).lineHeight);
      return { text: name.textContent, lines: Math.round(name.clientHeight / line), below: Math.round(name.scrollHeight - name.clientHeight), beside: name.scrollWidth - name.clientWidth, line: Math.round(line) };
    })()`);
    check("at 360 wide a Director's long name is whole over its conversation, on two lines", heading.text === "Admin Dashboard Director" && heading.lines === 2 && heading.below < heading.line / 2 && heading.beside <= 1, JSON.stringify(heading));
    check("and nothing there reaches past the screen's edge", (await run(sideways)).length === 0, JSON.stringify(await run(sideways)));
    await shot("phone-long-name-360");
    await run("closeCard(); true");
    await until("!state.openCard && Boolean(document.querySelector('#projects .home-row'))", "Home after the long name");

    // A project rarely used is hidden from its sheet, which its one agent shares with it: its row leaves Home for the one
    // at the end, whose sheet shows it again.
    const listed = () => run(`(() => {
      const rows = [...document.querySelectorAll("#projects .home-row")], row = document.getElementById("hidden-projects");
      return { site: rows.filter((one) => one.dataset.project === "Marketing Site").length, others: rows.filter((one) => one.dataset.project && one.dataset.project !== "Marketing Site").length,
        hidden: row && { name: row.querySelector(".agent-name").textContent, count: row.querySelector(".row-state").textContent, last: rows.at(-1) === row, wide: row.offsetWidth === row.parentNode.clientWidth } };
    })()`);
    const beforeHide = await listed();
    await run(`(() => { const project = state.projects.find((one) => one.name === "Marketing Site"); openCardFacts(project, agentsOf(project)[0]); return true; })()`);
    await until("Boolean(document.getElementById('card-hide'))", "Hide in the project's sheet on a phone");
    await sleep(400);
    await run("document.getElementById('card-hide').click(); true");
    await until("!document.querySelector('.scrim') && Boolean(document.getElementById('hidden-projects'))", "the Hidden row on a phone's Home");
    const hiddenNow = await listed();
    check("Hide in a project's sheet takes its row off a phone's Home and leaves Hidden with 1 at the end", beforeHide.site === 1 && beforeHide.hidden === null && hiddenNow.site === 0 && hiddenNow.others === beforeHide.others
      && hiddenNow.hidden.name === "Hidden" && hiddenNow.hidden.count === "1" && hiddenNow.hidden.last && hiddenNow.hidden.wide, JSON.stringify({ beforeHide, hiddenNow }));
    await run("document.getElementById('hidden-projects').scrollIntoView({ block: 'center' }); true");
    await sleep(400);
    await shot("phone-hidden-360");
    await run("document.getElementById('hidden-projects').click(); true");
    await until("Boolean(document.querySelector('#hidden-list [data-action=\"show\"]'))", "the hidden projects' sheet on a phone");
    await sleep(400);
    await shot("phone-hidden-sheet-360");
    await run("document.querySelector('#hidden-list [data-action=\"show\"]').click(); true");
    await until("!document.querySelector('.scrim')", "the sheet closed with the last");
    const shownAgain = await listed();
    check("Show brings it back, and the Hidden row goes", shownAgain.site === 1 && shownAgain.hidden === null, JSON.stringify(shownAgain));
  } finally {
    await cdp("Emulation.setTouchEmulationEnabled", { enabled: false });
    await cdp("Emulation.clearDeviceMetricsOverride", {});
  }
};

/**
 * A desktop window tiled at half a screen, or narrower: from 720 wide down it has the phone layout, with the
 * window's own controls still at its top; above that the desktop layout, with nothing spilling out sideways
 * or squeezed under its neighbour. Home, Board, Rooms and a conversation are rendered at each width.
 * A tablet's keyboard makes its window as low as a phone's: it keeps the desktop layout while a box is typed in.
 */
checks.narrow = async () => {
  // What spills out sideways: a box wider than its scroller, other than the rows meant to scroll sideways.
  // The light that sweeps a card at work runs past the card's edge on purpose, clipped by it, so it is held still meanwhile.
  const spills = `(() => {
    const sideways = '.board-lanes, .top-row, #projects, .room-members, .segmented, pre, .table-wrap, .md, .targets, .question-options, .plan-whole';
    const still = document.head.appendChild(Object.assign(document.createElement('style'), { textContent: '.project-card::after { animation: none !important; }' }));
    const main = document.querySelector('.main').getBoundingClientRect();
    const found = [];
    for (const node of document.querySelectorAll('.main *')) {
      if (node.offsetParent === null || node.closest(sideways)) continue;
      const style = getComputedStyle(node);
      // A box that clips what spills keeps a few pixels for its cards' focus rings, as Home's columns do.
      const room = style.overflowX === 'hidden' ? 12 : 2;
      if (/(auto|scroll|hidden)/.test(style.overflowX) && node.scrollWidth > node.clientWidth + room && !/ellipsis/.test(style.textOverflow)) found.push('scrolls ' + (node.id || node.className) + (node.dataset.name ? ' ' + node.dataset.name : ''));
      const box = node.getBoundingClientRect();
      if (box.width > 0 && box.right > main.right + 1) found.push('past the window ' + (node.id || node.className));
    }
    still.remove();
    return [...new Set(found)].slice(0, 6);
  })()`;
  try {
    // The last is the least a page is given beside a side menu made wider: 800 px, in a window with the wide one's columns.
    for (const [width, menu] of [[480], [749], [860], [1000], [1280], [1240, 440]]) {
      await cdp("Emulation.setDeviceMetricsOverride", { width, height: 760, deviceScaleFactor: 1, mobile: false });
      await openDemo();
      if (menu) {
        await run(`sizeSidebar(${menu}); true`);
        const left = await run("document.querySelector('.main').getBoundingClientRect().width");
        check(`at ${width} with the side menu ${menu} px wide, the page has ${width - menu} px`, left === width - menu, String(left));
      }
      const phone = width <= 720;
      await until(`state.phone === ${phone}`, `the ${phone ? "phone" : "desktop"} layout at ${width}`);
      await sleep(1600);
      const controls = await run("(() => { const close = document.querySelector('.titlestrip .win-controls button:last-child'); const box = close?.getBoundingClientRect(); return box ? { right: Math.round(box.right), top: Math.round(box.top) } : null; })()");
      check(`at ${width} the window's controls are at its top right`, controls && controls.right === width && controls.top === 0, JSON.stringify(controls));
      if (phone) {
        const bar = await run("(() => { const bar = document.querySelector('.phone-bar-side.end'); const box = bar.getBoundingClientRect(); const strip = document.querySelector('.titlestrip').getBoundingClientRect(); return { barTop: Math.round(box.top), stripBottom: Math.round(strip.bottom) }; })()");
        check(`at ${width} the bar's buttons sit under the window's controls`, bar.barTop >= bar.stripBottom, JSON.stringify(bar));
      }
      const views = [
        ["home", "navigate('home')", "document.querySelectorAll('.project-card').length > 2"],
        ["decisions", "navigate('decisions')", "document.querySelectorAll('.decision-entry').length > 1"],
        ["board", "navigate('board')", "document.querySelectorAll('.task').length > 0"],
        ["rooms", "navigate('rooms'); loadRooms(true).then(() => openRoomPage(rooms.list[0].id))", "Boolean(document.getElementById('room-posts'))"],
        ["conversation", "openCard(state.cards.find((card) => card.title === 'Clearer message when a coupon has expired').id)", "Boolean(document.getElementById('message'))"],
        ["history", "closeCard(); navigate('history')", "state.view === 'history' && document.querySelectorAll('.list-row').length > 0"],
        ["scheduled", "navigate('scheduled')", "document.querySelectorAll('.scheduled-row').length > 0"],
        ["settings", "showSettings('agents')", "Boolean(document.getElementById('model-settings'))"],
      ];
      for (const [name, go, ready] of views) {
        await run(`${go}; true`);
        await until(ready, `${name} at ${width}`);
        await sleep(name === "home" ? 1600 : 500);
        const found = await run(spills);
        check(`at ${width} ${name} fits the window`, found.length === 0, JSON.stringify(found));
        // Nothing to press lies under the window's controls.
        const under = await run("(() => { const strip = document.querySelector('.titlestrip .win-controls').getBoundingClientRect(); return [...document.querySelectorAll('.main button, .main .project-card, .main input, .main textarea')].filter((node) => { const box = node.getBoundingClientRect(); return box.width && node.offsetParent !== null && box.right > strip.left && box.top < strip.bottom && box.bottom > 0; }).map((node) => node.id || node.className).slice(0, 3); })()");
        check(`at ${width} nothing in ${name} lies under the window's controls`, under.length === 0, JSON.stringify(under));
        await shot(`narrow-${width}-${name}`);
      }
      await run("closeCard?.(); navigate('home'); true");
    }

    // A tablet, whose keyboard takes nearly half its window.
    const WORDS = "Half a thought, still being typed";
    await sizeWindow(1280, 800);
    await openDemo();
    await run("state.session.mobile = true; openCard(state.cards.find((card) => card.title === 'Faster home page').id); true");
    await until("state.phone === false && Boolean(state.openCard) && !state.detail.shown && Boolean(document.getElementById('message'))", "a conversation on a tablet");
    await typeInto("message", WORDS);
    await run("window.typedIn = document.getElementById('message'); true");
    const typing = () => run("({ phone: state.phone, layout: document.documentElement.classList.contains('phone'), same: document.getElementById('message') === window.typedIn, focused: document.activeElement === window.typedIn, text: document.getElementById('message')?.value ?? null })");
    await sizeWindow(1280, 420);
    await sleep(1000);
    const up = await typing();
    check("a tablet's keyboard leaves the layout, the box and what is typed in it as they are", !up.phone && !up.layout && up.same && up.focused && up.text === WORDS, JSON.stringify(up));
    await shot("tablet-keyboard");
    await run("window.typedIn.blur(); true");
    check("leaving the box doesn't turn the page at once, as the keyboard may be closing", (await run("state.phone")) === false);
    await until("state.phone === true && document.documentElement.classList.contains('phone')", "the phone layout in a window that stays low", 3000);
    check("a window still as low once the box is left takes the phone layout, with the words kept", (await typing()).text === WORDS, JSON.stringify(await typing()));
    await sizeWindow(1280, 800);
    await until("state.phone === false && !document.documentElement.classList.contains('phone') && Boolean(document.getElementById('message'))", "the desktop layout again", 3000);
    check("and the desktop's again in a tall one, with the words kept", (await typing()).text === WORDS, JSON.stringify(await typing()));
    // On a computer there is no such keyboard, so a window made as low turns at once, also while typing.
    await run("state.session.mobile = false; document.getElementById('message').focus(); true");
    await sizeWindow(1280, 420);
    await sleep(300);
    check("a computer's window made as low turns at once, also while typing", (await typing()).phone === true, JSON.stringify(await typing()));
  } finally {
    await cdp("Emulation.clearDeviceMetricsOverride", {});
  }
};

/**
 * Home with agents at work and a card picked draws little: the orb at its calm pace, the light along the
 * lines every other frame, and halos and bars that move rather than repaint, so an App left open on Home
 * leaves the GPU to the computer's other work.
 */
// Exercise real layout, route reconciliation and the dial with controlled work on the existing cards.
async function homeMotion() {
  const saved = await run("({ theme: appearance.current, stored: localStorage.getItem('unimatrix.appearance') })");
  const pointer = (x, y) => cdp("Input.dispatchMouseEvent", { type: "mouseMoved", x, y });
  // How far along the highlights are after `ms` of drawn frames, and the time of the frame that put them there. A busy
  // computer may hold every frame back for a while, and the light with them. A few more frames follow, as it moves on
  // every other one.
  const sample = (ms) => run(`new Promise(done => {
    let from, more = 4;
    requestAnimationFrame(function look(now) {
      from ??= now;
      if (now - from < ${ms} || more-- > 0) { requestAnimationFrame(look); return; }
      done({ at: lights.ticked, along: [...document.querySelectorAll('.lights .trail')].map(path =>
        -Number(path.getAttribute('stroke-dashoffset')) / path.getTotalLength()) });
    });
  })`);
  try {
    // The live measurement is over. Keep demo refreshes from replacing the controlled cards.
    // The interval captured loadActivity itself, so also close its watchLive gate.
    await run(`(() => {
      const saved = { loadAll, loadActivity, watchLive, showActivity, paintLive };
      window.restoreMotionPolling = () => {
        Object.assign(window, saved);
        delete window.restoreMotionPolling;
      };
      loadAll = loadActivity = async () => {};
      watchLive = () => false;
      showActivity = paintLive = () => {};
      return true;
    })()`);
    await until("!loading.now && !live.asking", "pending demo requests to finish");
    await sizeWindow(1440, 900);
    await sleep(900);
    await run(`window.setWork = (count, phase = "working") => {
      const cards = [...document.querySelectorAll('.hub .project-card[data-agent]:not(.offline)')];
      cards.forEach((card, i) => card.toggleAttribute("data-busy", i < count));
      const ui = orbs.dock;
      countWorkers(ui);
      ui.orb.set(phase);
      ui.button.dataset.state = phase;
      layoutLights();
    }; setWork(0); setWork(2); true`);
    const first = await sample(300);
    const next = await sample(350);
    const passed = next.at - first.at;
    check("two highlights move outward with a 600 ms stagger", first.along.length === 2 && next.along.length === 2 && passed > 250
      && Math.abs((first.along[0] - first.along[1] + 1) % 1 - .2) < .02
      && next.along.every((value, i) => Math.abs((value - first.along[i] - passed / 3000 % 1 + 2.5) % 1 - .5) < .02), JSON.stringify({ first, next }));
    await run("setWork(0); true");
    check("idle clears every trail and timer", await run("!lights.frame && !lights.pulseTimer && !document.querySelector('.trail')"));
    let previous;
    for (const theme of ["light", "dark"]) {
      await pointer(1, 1);
      await run(`appearanceGroup().querySelector('[data-value="${theme}"]').click(); setWork(2); true`);
      await sleep(900);
      const ink = await run(`(() => {
        const [solid, dots] = document.querySelectorAll('.orb-guides .guide');
        const line = document.querySelector('.lights .line.working');
        return { color: getComputedStyle(solid).stroke, opacity: [getComputedStyle(solid).opacity,
          getComputedStyle(dots).opacity, getComputedStyle(document.querySelector('.orb-guides stop')).stopOpacity,
          getComputedStyle(line).opacity].map(Number), geometry: orbs.dock.button.getBoundingClientRect().toJSON(),
          solid: getComputedStyle(line).strokeDasharray === 'none' && getComputedStyle(line).strokeWidth === '1.5px' };
      })()`);
      check(`${theme} live ink and guide strength preserve geometry`, ink.solid
        && ink.opacity.join() === (theme === "light" ? "0.13,0.18,0.09,0.32" : "0.18,0.23,0.14,0.42")
        && (!previous || (previous.color !== ink.color && JSON.stringify(previous.geometry) === JSON.stringify(ink.geometry))), JSON.stringify(ink));
      previous = ink;
      await shot("home-orb-" + theme);
      await pointer(...await middleOf("#dock-orb"));
      await sleep(260);
      check("hover scales only the canvas", await run(`getComputedStyle(orbs.dock.orb.canvas).transform.startsWith("matrix(1.02")
        && JSON.stringify(orbs.dock.button.getBoundingClientRect()) === '${JSON.stringify(ink.geometry)}'`));
      await shot("home-orb-hover-" + theme);
      await pointer(1, 1);
      await sleep(250);
      await until(`[...document.querySelectorAll('.trail')].some(path => {
        const t = -Number(path.getAttribute('stroke-dashoffset')) / path.getTotalLength();
        return t > .3 && t < .65;
      })`, "a highlight midway along a curve");
      await shot("home-orb-busy-" + theme);
      await run("flyLight(document.querySelector('.hub .project-card[data-busy]'), 'out'); true");
      await reduceHomeMotion(true);
      await pointer(...await middleOf("#dock-orb"));
      await sleep(250);
      // Capture the live preference change before resetting any cards replaced by the demo.
      const transition = await run("({ flights: lights.flights.length, trails: lights.trails.size, frame: lights.frame })");
      await run(`(async () => {
        setWork(2);
        await new Promise(done => requestAnimationFrame(() => requestAnimationFrame(done)));
        window.staticDial = orbs.dock.orb.canvas.toDataURL();
        window.staticDraws = drawn.orb;
      })()`);
      await sleep(300);
      const still = await run(`(() => {
        const { orb } = orbs.dock;
        return {
          reduced: lessMotion.matches, unchanged: staticDial === orb.canvas.toDataURL(), draws: drawn.orb - staticDraws,
          state: orb.state, workers: orb.workers, lit: orb.lit, transform: getComputedStyle(orb.canvas).transform,
          frame: lights.frame, timer: lights.pulseTimer, flights: lights.flights.length,
          trails: document.querySelectorAll('.trail').length, comets: document.querySelectorAll('.lights .comet').length,
          animations: [...lights.lines.values()].map(path => getComputedStyle(path).animationName)
        };
      })()`);
      check("reduction holds the dial and curves still", !transition.flights && !transition.trails && !transition.frame
        && still.reduced && still.unchanged && still.draws === 0 && still.state === "working" && still.workers === 2
        && still.lit === 2 && still.transform === "none" && !still.frame && !still.timer && !still.flights
        && !still.trails && !still.comets && still.animations.every(name => name === "none"), JSON.stringify({ theme, transition, still }));
      await shot("home-orb-reduced-" + theme);
      await run("setWork(0, 'speaking'); true");
      await sleep(120);
      check("the static dial updates for state and work", await run(`orbs.dock.orb.weights.speaking === 1 && orbs.dock.orb.lit === 0
        && staticDial !== orbs.dock.orb.canvas.toDataURL()`));
      await run("setWork(2); true");
      await reduceHomeMotion(false);
      await sleep(350);
      check("normal motion resumes", await run("lights.trails.size === 2 && lights.frame > 0 && drawn.orb > staticDraws + 2"));
      await pointer(1, 1);
      await run("openCard(document.querySelector('.side .project-card[data-card]').dataset.card); true");
      await sleep(1200);
      check("the dial follows Home beside a conversation", await run(`Boolean(document.querySelector('#panel')) && (${dialGeometry})()`));
      await shot("home-orb-panel-" + theme);
      await run("closeCard(); true");
      await sleep(1100);
    }
    await run("setWork(2); navigate('board'); true");
    await sleep(650);
    check("leaving Home clears highlights", await run("!lights.trails.size && !lights.frame && !document.querySelector('.trail')"));
  } finally {
    await reduceHomeMotion(false);
    await run(`window.restoreMotionPolling?.();
      appearance.set('${saved.theme}'); if (${saved.stored === null}) localStorage.removeItem('unimatrix.appearance');
      delete window.staticDial; delete window.staticDraws; delete window.setWork; true`);
  }
}

checks.motion = async () => {
  await cdp("Emulation.setDeviceMetricsOverride", { width: 1400, height: 820, deviceScaleFactor: 1, mobile: false });
  try {
    await openDemo();
    await run("navigate('home'); true");
    await until("document.querySelectorAll('.hub .project-card').length > 2 && Boolean(document.querySelector('.hub .project-card[data-busy]'))", "Home with an agent at work");
    await run(`(() => {
      window.drawn = { orb: 0, light: 0 };
      const draw = Orb.prototype.draw;
      Orb.prototype.draw = function () { if (this.canvas.clientWidth) drawn.orb++; return draw.call(this); };
      const move = window.movePulses;
      window.movePulses = (now) => { if (lights.pulses.length || lights.trails.size) drawn.light++; return move(now); };
      return true;
    })()`);
    // The cards and lines come out of the orb first.
    await sleep(3000);
    const traced = [];
    const collect = (event) => {
      const message = JSON.parse(event.data);
      if (message.method === "Tracing.dataCollected") traced.push(...message.params.value);
    };
    /** Paints, frames, orb draws and moves of the light, in a second, over `seconds`. */
    const measure = async (seconds = 3) => {
      traced.length = 0;
      const done = new Promise((resolve) => {
        const end = (event) => { if (JSON.parse(event.data).method === "Tracing.tracingComplete") { browser.removeEventListener("message", end); resolve(); } };
        browser.addEventListener("message", end);
      });
      browser.addEventListener("message", collect);
      await cdp("Tracing.start", { categories: "devtools.timeline,disabled-by-default-devtools.timeline.frame", transferMode: "ReportEvents" });
      const before = await run("({ ...drawn })");
      await sleep(seconds * 1000);
      const after = await run("({ ...drawn })");
      await cdp("Tracing.end");
      await done;
      browser.removeEventListener("message", collect);
      const count = (name) => traced.filter((event) => event.name === name).length;
      const second = (value) => Math.round(value / seconds);
      return { paints: second(count("Paint")), frames: second(count("DrawFrame")), orb: second(after.orb - before.orb), light: second(after.light - before.light) };
    };
    const scene = await run("({ orb: orbs.dock.orb.state, picked: Boolean(document.querySelector('.lights .line.picked')), working: document.querySelectorAll('.hub .project-card[data-busy]').length })");
    const busy = await measure(6);
    console.log(`     ${JSON.stringify(scene)}: ${JSON.stringify(busy)} a second`);
    // With UI_CHECK_MOTION_PARTS set, it also says what the CSS animations, the orbs and the light each cost.
    if (process.env.UI_CHECK_MOTION_PARTS) {
      await run("document.head.append(Object.assign(document.createElement('style'), { id: 'paused', textContent: '*, *::before, *::after { animation-play-state: paused !important; }' })); true");
      console.log(`     CSS animations paused: ${JSON.stringify(await measure())}`);
      await run("for (const ui of Object.values(orbs)) ui?.orb.stop(); true");
      console.log(`     orbs stopped as well: ${JSON.stringify(await measure())}`);
      await run("clearTrails(); clearInterval(lights.pulseTimer); true");
      await sleep(1600);
      console.log(`     and no light: ${JSON.stringify(await measure())}`);
      await run("document.getElementById('paused').remove(); lights.pulseTimer = 0; keepPulsing(); for (const ui of Object.values(orbs)) if (ui?.root.isConnected) ui.orb.start(); true");
    }
    check("the orb at work draws every other frame or less", scene.orb === "working" && busy.orb > 0 && busy.orb <= 32, JSON.stringify(busy));
    check("the light along the lines moves every other frame or less", busy.light > 0 && busy.light <= 32, JSON.stringify(busy));
    check("Home paints on fewer than two frames in three", busy.paints <= 80, JSON.stringify(busy));
    // The small orb of an agent at work, close up.
    if (process.env.UI_CHECK_SHOTS) {
      await run("for (const turn of document.getAnimations().filter((animation) => /mood/.test(animation.animationName))) { turn.pause(); turn.currentTime = 400; } true");
      await sleep(200);
      const box = await run("(() => { const box = document.querySelector('.hub .project-card[data-busy] .mini-orb').getBoundingClientRect(); return { x: box.left - 12, y: box.top - 12, width: box.width + 24, height: box.height + 24 }; })()");
      const { result } = await cdp("Page.captureScreenshot", { format: "png", clip: { ...box, scale: 10 } });
      mkdirSync(process.env.UI_CHECK_SHOTS, { recursive: true });
      writeFileSync(join(process.env.UI_CHECK_SHOTS, "motion-halo.png"), Buffer.from(result.data, "base64"));
    }
    await homeMotion();
  } finally {
    await cdp("Emulation.clearDeviceMetricsOverride", {});
  }
};

// The demo with twenty agents at work and 300 done conversations, held still: from here on the page reads only what
// `busyTest.held` says, so nothing changes but what the check changes. `mark()` marks every card on Home and every agent in
// the side menu, `fresh()` says which of those on screen were made since, and `change()` changes a conversation as its
// machine would, and reads it.
const BUSY = `(() => {
  const at = Math.floor(Date.now() / 1000);
  const run = state.activity.find((item) => item.source === "run" && item.working && state.cards.some((card) => card.id === item.card_id && card.stage === "running" && !card.room_id && !card.role));
  const like = state.cards.find((card) => card.id === run.card_id);
  const homes = state.projects.filter((project) => projectOnline(project));
  const idOf = (group, index) => "00000000-0000-4000-8000-" + group + String(index).padStart(9, "0");
  const plain = (index, project) => ({ ...like, project_id: project.id, project_name: project.name, machine_id: project.machine_id, machine_name: project.machine_name, harness: project.harness,
    number: 100 + index, name: null, outcome: null, terminal: false, ask: null, spawned_by: null, director_agent: false, task: null, task_end: null });
  // The first is the demo's own, which the demo can open.
  const working = Array.from({ length: 20 }, (_, index) => ({ ...plain(index, index ? homes[index % homes.length] : state.projects.find((project) => project.id === like.project_id)),
    ...(index ? { id: idOf("701", index), session_id: idOf("702", index) } : {}), title: "Part " + (100 + index), updated_at: at - index,
    last_agent_message: "Part " + (100 + index) + " is under way." }));
  const done = Array.from({ length: 300 }, (_, index) => ({ ...plain(100 + index, homes[index % homes.length]), id: idOf("703", index), session_id: idOf("704", index),
    title: "Earlier part " + index, stage: "history", outcome: "done", current_instruction: null, updated_at: at - 3600 - index * 600, last_agent_message: "Earlier part " + index + " is done." }));
  const held = {
    cards: [...working, ...state.cards.filter((card) => !["queued", "running"].includes(card.stage)), ...done],
    activity: working.map((card, index) => ({ source: "run", project_id: card.project_id, project_name: card.project_name, harness: card.harness, machine_id: card.machine_id, machine_name: card.machine_name,
      card_id: card.id, session_id: null, title: null, working: true, started_at: at - 600 - index, now: at, carrying: false,
      steps: [{ text: "Reading src/parcel.ts", at: at - 20, seq: 1, kind: "reading", count: 1 }] })),
    // The messages of a conversation, by its id. One with none here has its agent's last words.
    messages: {},
  };
  const first = new Map();
  const standIn = window.invokeStandIn;
  window.invokeStandIn = async (command, args) => {
    const path = command === "api" && args?.method === "GET" ? args.path : null;
    if (path === "/v1/cards") return structuredClone(held.cards);
    if (path === "/v1/activity") return structuredClone(held.activity);
    if (path === "/v1/rooms") return [];
    const card = path?.startsWith("/v1/cards/") ? held.cards.find((one) => path === "/v1/cards/" + one.id) : null;
    if (card) return structuredClone({ card, voice_messages: true, tasks: [],
      messages: held.messages[card.id] ?? [{ role: "project_agent", text: card.last_agent_message ?? "", queued: false, created_at: card.updated_at }] });
    // Of these the page gets the demo's first answer every time.
    if (["/v1/projects", "/v1/machines", "/v1/scheduled"].includes(path) || command === "files_list") {
      const key = path ?? command;
      if (!first.has(key)) first.set(key, standIn(command, args));
      return structuredClone(await first.get(key));
    }
    return standIn(command, args);
  };
  const nodes = () => [...document.querySelectorAll(".project-card, .menu-agent")];
  window.busyTest = {
    held, working: working.map((card) => card.id), done: done.map((card) => card.id),
    cardOf: (id) => document.querySelector('.project-card[data-card="' + id + '"]'),
    mark: () => { for (const node of nodes()) node.marked = true; return nodes().length; },
    fresh: () => nodes().filter((node) => !node.marked).map((node) => (node.matches(".menu-agent") ? "menu " : "card ") + node.dataset.card),
    change: (id, more) => {
      held.cards = held.cards.map((card) => (card.id === id ? { ...card, ...more, updated_at: card.updated_at + 1 } : card));
      return loadAll();
    },
  };
  return true;
})()`;

/**
 * With twenty agents at work the page does nothing twice: a step makes no card and no entry of the side menu again, a
 * message only its agent's card, and a done conversation and time that passes none. A card moved by hand stays where it is
 * put while its agent talks, the orb and Home's light sleep between the frames they draw, and an open conversation keeps
 * the messages it has.
 */
checks.busy = async () => {
  try {
    await sizeWindow(1400, 820);
    await openDemo();
    await until("live.seeded && state.activity.some((item) => item.source === 'run' && item.working && state.cards.some((card) => card.id === item.card_id && card.stage === 'running' && !card.room_id && !card.role))", "an agent at work");
    await run(BUSY);
    await run("(async () => { await loadAll(); await loadRooms(true); live.at = 0; await loadActivity(); return true; })()");
    // A read that set out before may still land, and the cards come out of the orb.
    await sleep(3500);
    const home = await run(`({ working: document.querySelectorAll(".hub .project-card[data-busy]").length, done: state.cards.filter((card) => card.stage === "history" && card.id.startsWith("00000000-0000-4000-8000-703")).length,
      listed: busyTest.working.filter((id) => document.querySelector('.menu-agent[data-card="' + id + '"]')).length, scene: state.view })`);
    check("Home has twenty agents at work, each in the side menu, and there are 300 done conversations", home.working === 20 && home.listed === 20 && home.done === 300 && home.scene === "home", JSON.stringify(home));

    // 1. A step of one agent.
    await run("busyTest.mark()");
    const step = await run(`(() => {
      const { held, working: [, id], cardOf, fresh } = busyTest;
      const item = held.activity.find((one) => one.card_id === id);
      const before = cardOf(id).querySelector(".status-text").textContent;
      held.activity = held.activity.map((one) => (one === item ? { ...one, steps: [...one.steps, { text: "Running npm test", at: one.now, seq: 2, kind: "testing", count: 1 }] } : one));
      takeActivity({ machine_id: item.machine_id, items: structuredClone(held.activity.filter((one) => one.machine_id === item.machine_id)) });
      return { before, after: cardOf(id).querySelector(".status-text").textContent, fresh: fresh() };
    })()`);
    check("a step of one agent shows on its card at once", step.before === "Reading a file…" && step.after === "Running tests…", JSON.stringify(step));
    // Past the next look at what the agents do.
    await sleep(2300);
    const stepped = await run("({ fresh: busyTest.fresh(), status: busyTest.cardOf(busyTest.working[1]).querySelector('.status-text').textContent })");
    check("and no card and no entry of the side menu is made again for it", !step.fresh.length && !stepped.fresh.length && stepped.status === "Running tests…", JSON.stringify([step.fresh, stepped]));

    // 2. A message of one agent.
    const WORDS = "The cart test is through.";
    const said = await run(`(async () => {
      const id = busyTest.working[2];
      busyTest.mark();
      await busyTest.change(id, { last_agent_message: ${JSON.stringify(WORDS)} });
      return { id, fresh: busyTest.fresh(), words: busyTest.cardOf(id).querySelector(".card-words").textContent };
    })()`);
    check("a message of one agent makes only that agent's card again, with the new words", said.fresh.join() === `card ${said.id}` && said.words === WORDS, JSON.stringify(said));

    // 3. A change in a done conversation.
    const closed = await run(`(async () => {
      busyTest.mark();
      await busyTest.change(busyTest.done[0], { title: "Earlier part, looked at again", last_agent_message: "It is done, and looked at again." });
      return { fresh: busyTest.fresh(), title: state.cards.find((card) => card.id === busyTest.done[0]).title };
    })()`);
    check("a change in a done conversation makes nothing on Home again", !closed.fresh.length && closed.title === "Earlier part, looked at again", JSON.stringify(closed));

    // 4. Two minutes with nothing new, second by second. The machines are heard from all the while.
    const passed = await run(`(() => {
      const now = Date.now;
      const start = now();
      let gone = 0;
      const later = (list, name) => list.map((one) => (one[name] ? { ...one, [name]: one[name] + 1 } : one));
      busyTest.mark();
      Date.now = () => start + gone * 1000;
      try {
        while (gone < 120) {
          gone++;
          state.machines = later(state.machines, "last_seen");
          state.projects = later(state.projects, "last_seen");
          state.cards = later(state.cards, "machine_last_seen");
          paint();
        }
      } finally { Date.now = now; }
      return { gone, fresh: busyTest.fresh().filter((one) => one.startsWith("card ")) };
    })()`);
    check("two minutes with nothing new make nothing on Home again", passed.gone === 120 && !passed.fresh.length, JSON.stringify(passed));

    // 5. A card moved by hand. With twenty agents at work only a larger window has room for one outside the columns.
    await sizeWindow(2560, 1440);
    await sleep(700);
    const moving = await run(`(() => {
      const card = [...document.querySelectorAll(".side.left .project-card[data-busy]")].find((one) => busyTest.working.includes(one.dataset.card));
      const [box, room] = [card.getBoundingClientRect(), document.getElementById("free-cards").getBoundingClientRect()];
      return { id: card.dataset.card, words: card.querySelector(".card-words").textContent, from: [box.left + 60, box.bottom - 5], to: [room.left + (room.width - box.width) / 2 + 60, room.top + 48 + box.height - 5] };
    })()`);
    await dragFrom(moving.from, moving.to);
    await sleep(700);
    const stands = () => run(`(() => {
      const card = busyTest.cardOf(${JSON.stringify(moving.id)}), { left, top, width, height } = card.getBoundingClientRect();
      return { box: [left, top, width, height], placed: card.parentNode.id === "free-cards", words: card.querySelector(".card-words").textContent, fresh: busyTest.fresh() };
    })()`);
    await run("busyTest.mark()");
    const put = await stands();
    // As long as the words before, so the card is as high.
    const next = moving.words.replace("under way", "half done");
    await run(`busyTest.change(${JSON.stringify(moving.id)}, { last_agent_message: ${JSON.stringify(next)} })`);
    const soon = await stands();
    await sleep(700);
    const kept = await stands();
    const near = (a, b) => a.box.every((value, index) => Math.abs(value - b.box[index]) <= 1);
    check("a card moved by hand stays where it was put as its agent says something, at once and after", put.placed && kept.placed && near(put, soon) && near(put, kept), JSON.stringify({ put, soon, kept }));
    check("only it is made again, with the new words", next !== moving.words && kept.words === next && kept.fresh.join() === `card ${moving.id}`, JSON.stringify({ next, kept }));

    // 6. Home settled, with the orb at work.
    await sizeWindow(1400, 820);
    await run("saveCardPlaces({}); paintMain(false); selectProject(busyTest.working[0]); true");
    await until("orbs.dock.orb.state === 'working'", "the orb at work");
    await run(`(() => {
      window.counted = { frame: 0, tick: 0, orb: 0, light: 0 };
      const { frame, draw } = Orb.prototype;
      Orb.prototype.frame = function (now) { if (this === orbs.dock.orb) counted.frame++; return frame.call(this, now); };
      Orb.prototype.draw = function () { if (this === orbs.dock.orb && this.canvas.clientWidth) counted.orb++; return draw.call(this); };
      const [tick, move] = [window.tickLights, window.movePulses];
      window.tickLights = (now) => { counted.tick++; return tick(now); };
      window.movePulses = (now) => { if (lights.pulses.length || lights.trails.size) counted.light++; return move(now); };
      return true;
    })()`);
    await sleep(3000);
    const before = await run("({ ...counted, at: performance.now() })");
    await sleep(3000);
    const after = await run("({ ...counted, at: performance.now() })");
    const rate = Object.fromEntries(["frame", "tick", "orb", "light"].map((name) => [name, Math.round(((after[name] - before[name]) * 1000) / (after.at - before.at))]));
    console.log(`     ${JSON.stringify(rate)} a second`);
    check("the orb at work and the light on the lines wake at most 45 times a second", rate.frame <= 45 && rate.tick <= 45, JSON.stringify(rate));
    check("and both still draw every other frame or less", rate.orb > 0 && rate.orb <= 32 && rate.light > 0 && rate.light <= 32, JSON.stringify(rate));

    // 7. One more message in an open conversation of 200.
    // The messages alone: the agent is at work, so the step it is on, with how long it takes, follows them in the list.
    const SHOWN = "[...document.querySelectorAll('#messages > .message[data-at]')]";
    await run(`(async () => {
      const id = busyTest.working[0], begun = Math.floor(Date.now() / 1000) - 300 * 60;
      window.messageAt = (index) => ({ role: index % 2 ? "reply" : "project_agent", text: "Message " + (index + 1) + " of a long conversation.", queued: false, created_at: begun + index * 60 });
      busyTest.held.messages[id] = Array.from({ length: 200 }, (_, index) => messageAt(index));
      await busyTest.change(id, {});
      await openCard(id);
      return true;
    })()`);
    await until(`state.detail?.messages.length === 200 && Boolean(${SHOWN}.at(-1)?.textContent.includes("Message 200 of a long conversation."))`, "the conversation's 200 messages");
    const talk = await run(`(async () => {
      const id = busyTest.working[0], earlier = ${SHOWN};
      busyTest.held.messages[id].push(messageAt(200));
      await busyTest.change(id, {});
      const shown = ${SHOWN};
      const before = shown.slice(0, -1).slice(-earlier.length);
      return { drawn: earlier.length, same: earlier.filter((node, index) => before[index] === node).length, last: shown.at(-1).textContent };
    })()`);
    check("a message more in an open conversation of 200 leaves those drawn before it as they are", talk.drawn > 0 && talk.same === talk.drawn && talk.last.includes("Message 201 of a long conversation."), JSON.stringify(talk));
  } finally {
    await run("saveCardPlaces({}); if (state.openCard) closeCard(); true").catch(() => {});
    await cdp("Emulation.clearDeviceMetricsOverride", {});
  }
};

// An answer as long as agents write them, with a list and code.
const LONG_ANSWER = ["The cart keeps its coupon now.", "", "## What changed", "", "- `applyCoupon()` in `checkout/coupons.ts` says why a code does not work", "- the cart shows **that reason** under the box",
  "- 4 new tests in `coupons.test.ts`", "", "```ts", "export function applyCoupon(cart: Cart, code: string) {", "  const coupon = coupons.get(code.trim().toUpperCase());", "  if (!coupon) return { cart, problem: \"unknown\" };",
  "  if (coupon.until < Date.now()) return { cart, problem: \"expired\" };", "  return { cart: { ...cart, coupon }, problem: null };", "}", "```", "", "A coupon that has expired is told from one that never was. ".repeat(6).trim()].join("\n");

// Two more conversations in the demo, whose agents rest: `longTest.long` of 3,000 messages and `longTest.short` of 150, a
// minute apart. Each read is answered with all of one, as by a machine from before parts, or with `longTest.parts` as one
// that knows them does, of `most` messages at most, and what it asked for is in `asked`. `look(id)` says which of one's
// messages are loaded and drawn, `place(nth)` where one of the long one's stands, or the first in view, `scroll(by)` scrolls
// and says how far a message in view moved, and `say(id)` has one more message come, which the page reads as it reads any.
const LONG = `(() => {
  const begun = Math.floor(Date.now() / 1000) - 4000 * 60;
  const like = state.cards.find((card) => card.stage === "your_turn" && !card.ask && !card.room_id && !card.role);
  const [long, short] = [1, 2].map((index) => "00000000-0000-4000-8000-70500000000" + index);
  const cards = [long, short].map((id, index) => ({ ...like, id, session_id: id.replace("-705", "-706"), title: index ? "A shorter one" : "A long one", number: 100 + index, name: null, outcome: null,
    terminal: false, spawned_by: null, director_agent: false, task: null, task_end: null }));
  const messageAt = (index) => {
    const [role, text] = index % 10 === 0 ? ["said", "Line " + index + ", said aloud."] : index % 2 ? ["reply", "Question " + index + ": and the coupon?"]
      : ["project_agent", index % 8 === 4 ? "Answer " + index + ". " + ${JSON.stringify(LONG_ANSWER)} : "Answer " + index + ": it is in the cart."];
    return { id: index + 1, role, text, queued: false, created_at: begun + index * 60 };
  };
  const held = { [long]: Array.from({ length: 3000 }, (_, index) => messageAt(index)), [short]: Array.from({ length: 150 }, (_, index) => messageAt(index)) };
  const asked = [];
  const answer = (card, body) => {
    const all = held[card.id], whole = { card, messages: all, voice_messages: true, tasks: [] };
    if (!longTest.parts || !body?.last) return whole;
    asked.push(body);
    const end = body.before === undefined ? all.length : all.findIndex((message) => message.id === body.before);
    const from = Math.max(0, end - Math.min(body.last, longTest.most));
    return { ...whole, messages: all.slice(from, end), earlier: from, count: all.length, pictures_before: 0 };
  };
  const standIn = window.invokeStandIn;
  window.invokeStandIn = async (command, args) => {
    const path = command === "api" && args?.method === "GET" ? args.path : null;
    if (path === "/v1/cards") return [...structuredClone(cards), ...await standIn(command, args)];
    const card = cards.find((one) => path === "/v1/cards/" + one.id);
    return card ? structuredClone(answer(card, args.body)) : standIn(command, args);
  };
  const list = () => document.getElementById("messages");
  const drawn = () => [...document.querySelectorAll("#messages > .message[data-at]")];
  // By the second, what a scroll sets off has been done.
  const frames = () => new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(() => done(true))));
  window.longTest = {
    long, short, held, asked, parts: false, most: 1000, list, drawn, frames,
    look: (id) => {
      const nodes = drawn(), last = held[id].slice(-nodes.length), { scrollHeight, clientHeight, scrollTop, dataset } = list();
      const loaded = state.detail.messages, ends = held[id].slice(-loaded.length);
      return { drawn: nodes.length, loaded: loaded.length, all: held[id].length, earlier: Number(dataset.earlier), left: Math.round(scrollHeight - clientHeight - scrollTop),
        ordered: nodes.length > 0 && nodes.every((node, index) => node.dataset.at === String(last[index]?.created_at)), unbroken: loaded.every((message, index) => message.id === ends[index]?.id) };
    },
    place: (nth) => {
      const { top } = list().getBoundingClientRect(), at = String(held[long][nth]?.created_at);
      const node = drawn().find((one) => (nth === undefined ? one.getBoundingClientRect().bottom > top : one.dataset.at === at));
      if (!node) return null;
      const box = node.getBoundingClientRect();
      return { nth: held[long].findIndex((message) => String(message.created_at) === node.dataset.at), top: box.top - top, height: box.height };
    },
    scroll: async (by) => {
      const box = list().getBoundingClientRect(), node = drawn().find((one) => one.getBoundingClientRect().bottom > box.top + box.height / 2);
      const from = node.getBoundingClientRect().top;
      list().scrollTop += by;
      await frames();
      return node.isConnected ? node.getBoundingClientRect().top - from : null;
    },
    say: async (id) => {
      held[id].push(messageAt(held[id].length));
      cards.find((card) => card.id === id).updated_at++;
      await loadAll();
      await frames();
    },
  };
  return true;
})()`;

/**
 * A long conversation opens with its newest messages, and earlier ones come as one scrolls up, to the very first, without
 * moving what is in view. Back at the end the early part goes again. A line from Spoken is found wherever it is. So it is
 * in the panel beside Home, on the full page and on a phone, and from the panel to the page the reader's place is kept.
 * From a machine that answers in parts only those needed are loaded, too, also where each holds few messages, and an answer
 * that arrives late takes none away. What is loaded and drawn is counted, never timed.
 */
checks.long = async () => {
  const start = async (parts = false) => {
    await openDemo();
    await run(LONG);
    await run(`longTest.parts = ${parts}; loadAll().then(() => true)`);
  };
  const opened = async (id, open = () => run(`openCard(${id})`), least = 100) => {
    await open();
    await until(`state.detail?.card.id === ${id} && !state.detail.shown && state.detail.messages.length >= ${least} && Boolean(document.querySelector("#messages > .message[data-at]"))`, "the long conversation");
    // It slides in.
    await sleep(500);
  };
  /** Opens the long one with a double click on its agent in the side menu, while the Board is on screen. */
  const fromTheBoard = async () => {
    const entry = `.sidebar .menu-agent[data-card="${await run("longTest.long")}"]`;
    await run("navigate('board'); true");
    await until(`state.view === "board" && Boolean(document.querySelector('${entry}'))`, "its agent in the side menu beside the Board");
    await run(`document.querySelector('${entry}').scrollIntoView({ block: "center" }); true`);
    await sleep(300);
    const [x, y] = await middleOf(entry);
    for (const clickCount of [1, 2]) for (const type of ["mousePressed", "mouseReleased"]) await cdp("Input.dispatchMouseEvent", { type, x, y, button: "left", clickCount });
  };
  /** Which of its screens the conversation is on. */
  const screen = () => run("[['panel', '#panel #messages'], ['page', '.card-view #messages']].filter(([, where]) => document.querySelector(where)).map(([name]) => name).join()");
  const rest = (seen) => seen.ordered && seen.unbroken && seen.earlier === seen.all - seen.drawn;

  /** Scrolls the long one up until more than so many are drawn, and says at which steps a message in view moved by more or less than that. */
  const climb = (drawn) => run(`(async () => {
    const { long, look, scroll } = longTest, off = [], wrong = [];
    let steps = 0;
    while (look(long).drawn <= ${drawn} && steps < 1500) {
      const moved = await scroll(-300), seen = look(long);
      steps++;
      if (moved === null || Math.abs(moved - 300) > 2) off.push([steps, moved]);
      if (!seen.ordered || !seen.unbroken || seen.earlier !== seen.all - seen.drawn) wrong.push([steps, seen]);
    }
    return { steps, off: off.slice(0, 4), wrong: wrong.slice(0, 4), ...look(long) };
  })()`);
  /** Has a message come while the reader is up there, and says how many of those in view moved. */
  const comes = () => run(`(async () => {
    const { long, look, list, drawn, say } = longTest, box = list().getBoundingClientRect(), above = list().scrollTop;
    const seen = drawn().map((node) => [node, node.getBoundingClientRect()]).filter(([, { top, bottom }]) => bottom > box.top && top < box.bottom);
    await say(long);
    return { seen: seen.length, moved: seen.filter(([node, { top }]) => !node.isConnected || Math.abs(node.getBoundingClientRect().top - top) > 1).length, by: list().scrollTop - above, ...look(long) };
  })()`);
  /** Goes back to the end, where one more message comes. */
  const down = () => run(`(async () => {
    const { long, look, list, frames, say } = longTest;
    list().scrollTop = list().scrollHeight;
    await frames();
    await say(long);
    return look(long);
  })()`);
  /** Opens a line near message 500 as from Spoken, and says whether it is in view. */
  const spokenLine = () => run(`(async () => {
    const { long, held, asked, look, list, drawn, frames } = longTest, { id, role, text, created_at } = held[long][500];
    const { project_id, machine_id } = state.cards.find((card) => card.id === long);
    asked.length = 0;
    await openLine({ id, card_id: long, project_id, machine_id, text, created_at });
    await frames();
    const node = drawn().find((one) => one.dataset.at === String(created_at)), [said, box] = [node, list()].map((one) => one?.getBoundingClientRect());
    return { role, words: node?.querySelector(".body").textContent === text, inView: Boolean(said) && said.top >= box.top && said.bottom <= box.bottom, back: asked.filter((body) => body.before).length, ...look(long) };
  })()`);

  const walk = async (where, on, open) => {
    // 1. Opened.
    await opened("longTest.long", open);
    const at = await screen();
    check(`${where}, that is the screen it opens on`, at === on, at);
    const first = await run("longTest.look(longTest.long)");
    check(`${where}, a conversation of 3,000 opens at its end with at most 100 messages drawn, the newest last`, rest(first) && first.all === 3000 && first.drawn <= 100 && first.left <= 2, JSON.stringify(first));

    // 2. Scrolled up.
    const up = await climb(200);
    check(`${where}, scrolling up draws earlier ones, and what is in view moves only by what was scrolled`, up.drawn > 200 && up.steps > 0 && !up.off.length, JSON.stringify(up));
    check(`${where}, at each step those drawn are the conversation's last ones, in order`, rest(up) && !up.wrong.length, JSON.stringify(up));

    // 3. New messages, up there and back at the end.
    const came = await comes();
    check(`${where}, a new message moves nothing for a reader who scrolled up`, came.seen > 0 && !came.moved && Math.abs(came.by) <= 1 && rest(came) && came.all === 3001 && came.drawn > 200, JSON.stringify(came));
    const back = await down();
    check(`${where}, back at the end one more message leaves at most 100 drawn, and the reader at the end`, rest(back) && back.all === 3002 && back.drawn <= 100 && back.left <= 2, JSON.stringify(back));

    // 4. A line from Spoken.
    const line = await spokenLine();
    check(`${where}, a line said 2,500 messages ago is in view once it is opened`, line.role === "said" && line.words && line.inView && rest(line), JSON.stringify(line));

    // 5. To the very first.
    await opened("longTest.short");
    const whole = await run(`(async () => {
      const { short, held, look, list, drawn, scroll } = longTest, before = look(short).drawn;
      let steps = 0;
      while (list().scrollTop > 0 && steps < 1500) { await scroll(-300); steps++; }
      const [node] = drawn(), [top, box] = [node.getBoundingClientRect().top, list().getBoundingClientRect()];
      return { before, steps, first: node.dataset.at === String(held[short][0].created_at), inView: top >= box.top && top < box.bottom, ...look(short) };
    })()`);
    check(`${where}, a conversation of 150 can be scrolled to its very first message`, whole.before < 150 && whole.drawn === 150 && whole.first && whole.inView && rest(whole), JSON.stringify(whole));
    await run("closeCard(); true");
  };

  /** Makes the window too narrow for the panel, with the reader 150 messages up and then at the end. */
  const tighten = async (where) => {
    for (const end of [false, true]) {
      await opened("longTest.long");
      if (!end) await run(`(async () => { const { long, held, place, scroll } = longTest; for (let steps = 0; place().nth > held[long].length - 150 && steps < 1500; steps++) await scroll(-300); return true; })()`);
      const before = { on: await screen(), ...await run("({ ...longTest.look(longTest.long), place: longTest.place() })") };
      await sizeWindow(1000, 820);
      await until("!state.panel && Boolean(document.querySelector('.card-view #messages'))", "the conversation on the page");
      await run("longTest.frames()");
      const after = { on: await screen(), ...await run(`({ ...longTest.look(longTest.long), place: longTest.place(${before.place.nth}) })`) };
      const moved = before.on === "panel" && after.on === "page" && rest(after);
      if (end) {
        check(`${where}, a window too narrow for the panel leaves a reader at the end at the end`, moved && before.left <= 2 && after.left <= 2, JSON.stringify({ before, after }));
      } else {
        // As much of it is above the view as before: the page is wider than the panel, so it takes fewer lines there.
        const { top, height } = before.place, should = top < 0 && after.place ? (top * after.place.height) / height : top;
        check(`${where}, a window too narrow for the panel keeps the message in view of a reader further up`, moved && before.place.nth <= before.all - 150 && after.place !== null && Math.abs(after.place.top - should) <= 2, JSON.stringify({ before, after, should }));
      }
      await run("closeCard(); true");
      await sizeWindow(1400, 820);
      await sleep(300);
    }
  };

  /** What only a machine that answers in parts shows. */
  const inParts = async () => {
    await opened("longTest.long");
    const first = await run("longTest.look(longTest.long)");
    check("from a machine that answers in parts, a conversation of 3,000 opens at its end with at most 100 loaded", rest(first) && first.all === 3000 && first.loaded <= 100 && first.left <= 2, JSON.stringify(first));

    const up = await climb(220);
    check("scrolling up across two parts moves a message in view only by what was scrolled", up.drawn > 220 && up.loaded >= 300 && !up.off.length, JSON.stringify(up));
    check("with nothing twice and nothing missing, of those loaded and of those drawn", rest(up) && !up.wrong.length, JSON.stringify(up));
    const asked = await run("longTest.asked.filter((body) => body.before)");
    check("each part was asked for once, and most are not loaded", new Set(asked.map((body) => body.before)).size === asked.length && asked.every((body) => body.last === 100) && up.loaded < 1000, JSON.stringify(asked));

    const came = await comes();
    check("a new message joins those loaded while the reader is up there, and moves nothing", came.seen > 0 && !came.moved && Math.abs(came.by) <= 1 && rest(came) && came.all === 3001 && came.loaded > 300, JSON.stringify(came));
    const back = await down();
    check("back at the end, at most 100 are loaded again", rest(back) && back.all === 3002 && back.loaded <= 100 && back.drawn <= 100 && back.left <= 2, JSON.stringify(back));

    const line = await spokenLine();
    check("a line near message 500 is in view once it is opened, after at most four larger parts", line.role === "said" && line.words && line.inView && line.back > 0 && line.back <= 4 && rest(line), JSON.stringify(line));
    await run("closeCard(); true");
  };

  /** What shows only where a part holds few messages, as with large ones. */
  const inSmallParts = async () => {
    await run("longTest.most = 20; true");
    await opened("longTest.long", undefined, 1);
    await run("(async () => { for (let steps = 0; steps < 3; steps++) await longTest.scroll(-300); return true; })()");
    // The reader stays there.
    await sleep(2000);
    const still = await run("({ ...longTest.look(longTest.long), asked: longTest.asked.filter((body) => body.before).length })");
    check("where a part holds 20 messages, a reader who scrolls up a little and stops has only a few parts loaded", rest(still) && still.asked > 0 && still.asked <= 6, JSON.stringify(still));
    const up = await climb(200);
    check("and scrolling on reaches further back, without a jump", up.drawn > 200 && up.earlier < still.earlier && !up.off.length && rest(up) && !up.wrong.length, JSON.stringify(up));

    const late = await run(`(async () => {
      const { long, look, say } = longTest, old = await readCard(long);
      await say(long);
      // Of the same second as the newer one.
      old.card.updated_at = state.detail.card.updated_at;
      takeDetail(old);
      paintDetail();
      return look(long);
    })()`);
    check("an answer from before a new message, arriving after it, takes no message away", rest(late) && late.all === 3001 && late.loaded > up.loaded, JSON.stringify(late));
    await run("closeCard(); true");
  };

  try {
    await sizeWindow(1400, 820);
    await start();
    await walk("in the panel beside Home", "panel");
    await tighten("from a machine that answers whole");
    await start();
    await walk("on the full page, opened from the side menu beside the Board", "page", fromTheBoard);
    await start(true);
    await inParts();
    await tighten("from a machine that answers in parts");
    await start(true);
    await inSmallParts();
    await cdp("Emulation.setDeviceMetricsOverride", { width: 411, height: 923, deviceScaleFactor: 2.625, mobile: true });
    await cdp("Emulation.setTouchEmulationEnabled", { enabled: true, maxTouchPoints: 5 });
    await start();
    await until("state.phone === true", "the App on a phone");
    await walk("on a phone", "page");
  } finally {
    await run("if (state.openCard) closeCard(); true").catch(() => {});
    await cdp("Emulation.setTouchEmulationEnabled", { enabled: false });
    await cdp("Emulation.clearDeviceMetricsOverride", {});
  }
};

// A slow connection: with `window.slow` set, every answer is made when it is asked for and arrives late, a read
// (`reads` ms) later than a press (`presses` ms), so a read that set out before a press lands after it. The
// demo stands in for the native side, so this is the page alone: Tauri's IPC and the relay are not in it.
const SLOW = `(() => {
  let real = null;
  const quick = new Set(["session_info", "notify", "keep_awake", "full_screen", "voice_moved", "push_opened", "code_state", "show_code", "allow_nearby", "push_register"]);
  window.sentActions = [];
  const wrapped = (command, args) => {
    if (command === "send_instruction") window.sentActions.push(args.action + ":" + args.cardId);
    const copied = (value) => (value == null ? value : structuredClone(value));
    const slow = window.slow;
    const read = command === "api" && args?.method === "GET";
    // With \`late\`, the machine takes a press only when it arrives, so a read set out meanwhile finds it not yet done.
    if (slow?.late && !read && !quick.has(command)) return new Promise((done) => setTimeout(done, slow.presses)).then(() => real(command, args)).then(copied);
    // Copied as it is now, so a later change on the machine does not reach an answer still on its way.
    const answer = real(command, args).then(copied);
    answer.catch(() => {});
    if (!slow || quick.has(command)) return answer;
    return new Promise((done) => setTimeout(done, read ? slow.reads : slow.presses)).then(() => answer);
  };
  Object.defineProperty(window, "invokeStandIn", { configurable: true, get: () => (real ? wrapped : undefined), set: (value) => { real = value; } });
  /** Presses, then the milliseconds until \`done\` holds, looked at on every frame; -1 when it never does. */
  window.timeTo = (press, done, most = 12000) => new Promise((resolve) => {
    const started = performance.now();
    press();
    const look = () => {
      const ms = Math.round(performance.now() - started);
      if (done()) resolve(ms); else if (ms > most) resolve(-1); else requestAnimationFrame(look);
    };
    look();
  });
  /** A control shows its press: grey and busy, or gone. One made again as it was is not a press shown. */
  window.looksPressed = (selector) => { const now = document.querySelector(selector); return !now || now.getAttribute("aria-busy") === "true" || now.disabled; };
  window.pressOf = (selector) => timeTo(() => document.querySelector(selector).click(), () => looksPressed(selector));
})();`;

/**
 * On a slow connection every press shows at once: Stop, Proceed, Allow, an answer and both Sends turn grey or
 * show the words, and closing a conversation does not wait. Stop goes through while another press is on its
 * way, and a read that set out before Proceed does not bring Proceed back. On Decisions a pick and Proceed show at
 * once too, and such a read does not bring what was picked back. The board's and a room's presses
 * show at once too, and a read whose flight crossed one, set out before it or during it, does not bring back
 * what it changed. A conversation opens at once from what the page knows, and its read fills it in without
 * undoing a press made on it meanwhile.
 */
checks.slow = async () => {
  const slow = await cdp("Page.addScriptToEvaluateOnNewDocument", { source: SLOW });
  const QUICK = 150;
  const timings = {};
  const slowly = () => run("window.slow = { reads: 3000, presses: 1500 }; true");
  const titled = (title) => run(`state.cards.find((card) => card.title === ${JSON.stringify(title)})?.id ?? null`);
  const open = async (id, ready) => {
    await run(`openCard(${JSON.stringify(id)}); true`);
    await until(`state.detail?.card.id === ${JSON.stringify(id)} && !state.detail.shown && Boolean(document.querySelector(${JSON.stringify(ready)}))`, `the conversation with ${ready}`);
    await sleep(200);
  };
  try {
    await cdp("Emulation.setDeviceMetricsOverride", { width: 1400, height: 820, deviceScaleFactor: 1, mobile: false });
    await openDemo();
    await run("navigate('home'); true");
    await slowly();

    // Closing the conversation beside Home.
    await open(await titled("Show delivery dates at checkout"), "#back");
    timings.close = await run("timeTo(() => document.getElementById('back').click(), () => !state.openCard && !document.querySelector('.detail'))");

    // Proceed, with a read of every conversation already on its way.
    const coupon = await titled("Clearer message when a coupon has expired");
    await open(coupon, "#proceed");
    await run("loadAll(); true");
    await sleep(100);
    timings.proceed = await run("pressOf('#proceed')");
    await sleep(3600);
    const after = await run(`({ ask: state.cards.find((card) => card.id === ${JSON.stringify(coupon)})?.ask?.kind ?? null, proceed: Boolean(document.querySelector('#proceed:not([aria-busy="true"])')), plan: document.getElementById('plan-state')?.textContent ?? null })`);
    check("a read that set out before Proceed does not bring it back", after.ask === null && !after.proceed, JSON.stringify(after));
    check("and the plan's line says it is being carried out", after.plan === "Carrying out", JSON.stringify(after));

    // An answer, and Stop pressed while the answer is on its way.
    const darkMode = await titled("Dark mode for the settings screen");
    await open(darkMode, "#question-option-1");
    await run("window.sentActions.length = 0; true");
    timings.answer = await run("pressOf('#question-option-1')");
    await sleep(50);
    timings.stopDuringAnswer = await run("document.getElementById('stop') ? pressOf('#stop') : -1");
    await sleep(2000);
    const sent = await run("window.sentActions.slice()");
    check("Stop goes through while the answer is on its way, to the same conversation", JSON.stringify(sent) === JSON.stringify([`answer:${darkMode}`, `cancel:${darkMode}`]), JSON.stringify(sent));
    check("the conversation on screen is still the one opened", (await run("state.detail?.card.id")) === darkMode && (await run("state.openCard")) === darkMode);

    // Stop on an agent at work.
    const running = await run("state.cards.find((card) => card.stage === 'running' && !card.room_id && !card.terminal)?.id ?? null");
    await open(running, "#stop");
    timings.stop = await run("pressOf('#stop')");
    await sleep(1800);

    // Send in a conversation: the words show in it at once.
    await open(await titled("Fix the flaky checkout test"), "#message");
    await typeInto("message", "Wait for the page instead");
    timings.send = await run("timeTo(() => document.getElementById('send').click(), () => [...document.querySelectorAll('.messages .message')].some((message) => message.textContent.includes('Wait for the page instead')))");
    await shot("slow-send");
    await sleep(1800);
    const sentOnce = await run("[...document.querySelectorAll('.messages .message')].filter((message) => message.textContent.includes('Wait for the page instead')).map((message) => message.classList.contains('sending'))");
    check("once its machine has it, the message shows once, no longer grey", JSON.stringify(sentOnce) === "[false]", JSON.stringify(sentOnce));

    // Send from Home's box: it empties at once.
    await run("closeCard(); true");
    await until("!state.openCard && Boolean(document.getElementById('message'))", "Home's box");
    await typeInto("message", "Check the coupons too");
    timings.homeSend = await run("timeTo(() => document.getElementById('send').click(), () => document.getElementById('message').value === '')");
    await sleep(1800);

    // Clear on a card whose agent is done: the card leaves Home at once.
    const clearable = await run("document.querySelector('.hub .project-card [data-action=\"clear\"]')?.closest('.project-card').dataset.agent ?? null");
    check("a card on Home offers Clear", Boolean(clearable));
    if (clearable) timings.homeClear = await run(`timeTo(() => document.querySelector('.hub .project-card[data-agent="${clearable}"] [data-action="clear"]').click(), () => !document.querySelector('.hub .project-card[data-agent="${clearable}"]'))`);
    await sleep(1800);

    // Allow, once the demo's agent asks for it.
    await run("window.slow = null; true");
    await until("loadAll(), state.cards.some((card) => card.ask?.kind === 'permission' && !card.ask.secret)", "an agent asking to run something", 40000);
    await slowly();
    await open(await run("state.cards.find((card) => card.ask?.kind === 'permission' && !card.ask.secret).id"), "#allow");
    timings.allow = await run("pressOf('#allow')");
    await shot("slow-allow");
    await sleep(1800);

    // Decisions: a pick, with a read of every conversation already on its way, and Proceed.
    await run("window.slow = null; true");
    await reloadDemo({ decisions: true });
    await run("navigate('decisions'); true");
    await until("Boolean(document.querySelector('.decision-entry[data-kind=\"decision\"]'))", "a decision on the page");
    const choice = await run("document.querySelector('.decision-entry[data-kind=\"decision\"]').dataset.ask");
    await slowly();
    await run("loadAll(); true");
    await sleep(100);
    timings.pagePick = await run(`pressOf('.decision-entry[data-ask="${choice}"] .question-option')`);
    timings.pageProceed = await run(`pressOf('.decision-entry[data-kind="plan"] [data-action="proceed"]')`);
    await until(`!document.querySelector('.decision-entry[data-ask="${choice}"]')`, "the pick taken");
    let returned = false;
    for (const end = Date.now() + 3600; Date.now() < end; await sleep(50)) returned ||= await run(`Boolean(document.querySelector('.decision-entry[data-ask="${choice}"]'))`);
    check("a read that set out before a pick does not bring the decision back", !returned && (await run("waitingAsks().some((one) => one.ask.kind === 'plan')")) === false);

    // The board, where the machine takes each press only when it arrives.
    await run("window.slow = null; true");
    await reloadDemo();
    await run("navigate('board'); true");
    const storefront = await run("state.projects.find((project) => project.name === 'Storefront').id");
    await run(`chooseBoardProject(${JSON.stringify(storefront)}); true`);
    await until("(board.tasks ?? []).some((task) => task.title === 'Free shipping banner')", "the board's cards");
    const taskId = (title) => run(`board.tasks.find((task) => task.title === ${JSON.stringify(title)})?.id ?? null`);
    const tile = (id) => `document.querySelector('.task[data-task="${id}"]')`;
    const taskSheetOf = async (id) => {
      await run(`openTask(board.tasks.find((task) => task.id === ${JSON.stringify(id)})); true`);
      await until(`document.getElementById('task-sheet')?.dataset.task === ${JSON.stringify(id)}`, "the card's sheet");
    };
    const lateSlowly = () => run("window.slow = { reads: 3000, presses: 1500, late: true }; true");
    await lateSlowly();

    // Add to Next, with a read of the board already on its way.
    const banner = await taskId("Free shipping banner");
    await taskSheetOf(banner);
    await run("loadBoard(true); true");
    await sleep(100);
    timings.boardMove = await run(`timeTo(() => document.getElementById('task-to-next').click(), () => ${tile(banner)}?.dataset.lane === 'next' && ${tile(banner)}.getAttribute('aria-busy') === 'true')`);
    await shot("slow-board-move");
    await sleep(4200);
    check("a board read that set out before Add to Next does not move the card back", (await run(`board.tasks.find((task) => task.id === ${JSON.stringify(banner)})?.lane`)) === "next");

    // A typed note shows in the card's sheet at once.
    await typeInto("task-note", "Show it in the mini cart too");
    timings.boardNote = await run("timeTo(() => document.getElementById('task-add-note').click(), () => [...document.querySelectorAll('#task-notes [data-unsent]')].some((note) => note.textContent.includes('mini cart')))");
    await sleep(2600);
    const noted = await run("[...document.querySelectorAll('#task-notes li')].filter((note) => note.textContent.includes('mini cart')).map((note) => note.hasAttribute('data-unsent'))");
    check("once its machine has the note, it shows once, no longer grey", JSON.stringify(noted) === "[false]", JSON.stringify(noted));
    await run("closeSheet(); true");

    // Delete, with a read of the board set out while the delete is on its way.
    const reviews = await taskId("Sort reviews by newest");
    await taskSheetOf(reviews);
    await run("document.getElementById('task-delete').click(); true");
    await until("Boolean(document.getElementById('confirm-delete-task'))", "Delete card");
    timings.boardDelete = await run(`timeTo(() => document.getElementById('confirm-delete-task').click(), () => !${tile(reviews)})`);
    await run("loadBoard(true); true");
    await sleep(4600);
    check("a board read set out during Delete does not bring the card back", (await run(`(board.tasks ?? []).some((task) => task.id === ${JSON.stringify(reviews)}) || Boolean(${tile(reviews)})`)) === false);

    // Brief it: the card says its brief is being written at once.
    const wishlist = await taskId("Share a wishlist");
    await taskSheetOf(wishlist);
    timings.boardBrief = await run(`timeTo(() => document.getElementById('task-brief-it').click(), () => Boolean(document.querySelector('#task-brief.writing')) && ${tile(wishlist)}?.textContent.includes('Writing the brief'))`);
    await run("closeSheet(); true");

    // Start, once the brief the note asked for is written.
    await until(`board.tasks.find((task) => task.id === ${JSON.stringify(banner)})?.briefing === false && Boolean(document.getElementById('start-next')) && !document.getElementById('start-next').disabled`, "Next ready to start", 20000);
    timings.boardStart = await run("pressOf('#start-next')");
    check("Start greys the cards it starts", (await run(`${tile(banner)}?.getAttribute('aria-busy')`)) === "true");
    await sleep(4000);

    // A new card's Add.
    await run("document.getElementById('new-task').click(); true");
    await until("Boolean(document.getElementById('new-task-title'))", "the new card's sheet");
    await typeInto("new-task-title", "Gift cards");
    timings.boardAdd = await run("pressOf('#new-task-add')");
    await until("!document.getElementById('new-task-add') && (board.tasks ?? []).some((task) => task.title === 'Gift cards')", "the new card", 8000);

    // A room: Send shows the post at once, grey until the room's machines have it.
    await run("window.slow = null; true");
    await run("navigate('rooms'); true");
    await until("(rooms.list ?? []).some((room) => room.name === 'Launch')", "the rooms");
    const launch = await run("rooms.list.find((room) => room.name === 'Launch').id");
    await run(`setRoomPicks(${JSON.stringify(launch)}, []); openRoomPage(${JSON.stringify(launch)}); true`);
    await until("Boolean(document.getElementById('room-message')) && Boolean(rooms.details[rooms.openId])", "the room's box");
    await lateSlowly();
    await typeInto("room-message", "Who has the release notes?");
    timings.roomSend = await run("timeTo(() => document.getElementById('room-send').click(), () => document.getElementById('room-message').value === '' && [...document.querySelectorAll('.room-post[data-sending]')].some((post) => post.textContent.includes('release notes')))");
    await shot("slow-room-send");
    await sleep(8000);
    const posted = await run("[...document.querySelectorAll('.room-post')].filter((post) => post.textContent.includes('release notes')).map((post) => post.hasAttribute('data-sending'))");
    check("once the room has the post, it shows once, no longer grey", JSON.stringify(posted) === "[false]", JSON.stringify(posted));

    // A read that holds the post before Send has its answer shows it once.
    await run("window.slow = { reads: 300, presses: 6000 }; true");
    await typeInto("room-message", "Who signs off the launch?");
    await run("document.getElementById('room-send').click(); loadRooms(true); true");
    await sleep(3000);
    const early = await run("[rooms.sending.size, [...document.querySelectorAll('.room-post')].filter((post) => post.textContent.includes('signs off the launch')).length]");
    check("a read holding the post before Send has its answer shows it once", JSON.stringify(early) === "[1,1]", JSON.stringify(early));
    await sleep(5000);
    const settled = await run("[...document.querySelectorAll('.room-post')].filter((post) => post.textContent.includes('signs off the launch')).map((post) => post.hasAttribute('data-sending'))");
    check("and once Send has its answer, once and no longer grey", JSON.stringify(settled) === "[false]", JSON.stringify(settled));

    // Stop in the room, while Storefront works there.
    await run("window.slow = null; true");
    const atWork = await run(`roomMembers(rooms.details[${JSON.stringify(launch)}]).find((member) => member.handle === 'Storefront').key`);
    await run(`setRoomPicks(${JSON.stringify(launch)}, [${JSON.stringify(atWork)}]); rooms.drafts[${JSON.stringify(launch)}] = 'Check the sale banner'; sendRoomPost(rooms.details[${JSON.stringify(launch)}]); true`);
    await until("Boolean(document.getElementById('room-stop'))", "Stop in the room", 8000);
    await lateSlowly();
    timings.roomStop = await run("pressOf('#room-stop')");
    await sleep(2000);
    check("the room's Stop stays grey until the room is read again", (await run("looksPressed('#room-stop')")) === true);
    await sleep(7000);

    // A new room opens from what its machines signed, before the rooms are read again.
    await run("document.getElementById('new-room').click(); true");
    await until("Boolean(document.getElementById('room-name'))", "the new room's sheet");
    await typeInto("room-name", "Slow room");
    await run(`document.getElementById('room-pick-${storefront}').click(); true`);
    timings.roomSave = await run("pressOf('#room-save')");
    const saving = Date.now();
    await until("document.querySelector('#room')?.dataset.room === 'Slow room'", "the new room", 8000);
    const opened = Date.now() - saving;
    check("a new room opens once its machines have it, before the rooms are read again", opened < 2800, `${opened} ms`);

    // Delete room, with a read of the rooms set out while it is on its way.
    const slowRoom = await run("rooms.openId");
    await run("document.getElementById('room-edit').click(); true");
    await until("Boolean(document.getElementById('room-delete'))", "Delete room");
    await run("document.getElementById('room-delete').click(); true");
    await until("Boolean(document.getElementById('room-delete-confirm'))", "the question");
    timings.roomDelete = await run(`timeTo(() => document.getElementById('room-delete-confirm').click(), () => !document.querySelector('[data-room-id="${slowRoom}"]'))`);
    await run("loadRooms(true); true");
    await sleep(8000);
    check("a rooms read set out during Delete room does not bring it back", (await run(`rooms.list.some((room) => room.id === ${JSON.stringify(slowRoom)}) || Boolean(document.querySelector('[data-room-id="${slowRoom}"]'))`)) === false);

    // A conversation opens at once from the list, before its machine answers.
    await run("window.slow = null; true");
    await run("navigate('home'); true");
    await slowly();
    const planned = await titled("Clearer message when a coupon has expired");
    check("the conversation is not remembered yet", (await run(`remembered.has(${JSON.stringify(planned)})`)) === false);
    timings.openListed = await run(`timeTo(() => openCard(${JSON.stringify(planned)}), () => state.openCard === ${JSON.stringify(planned)} && Boolean(document.querySelector('.detail #proceed')))`);
    check("it shows from the list before its machine answers", (await run("state.detail?.shown === true")) === true);
    // Proceed on it at once. Its read set out at the tap, and lands after Proceed's answer.
    timings.proceedOnShown = await run("pressOf('#proceed')");
    await sleep(3800);
    const filled = await run(`({ shown: Boolean(state.detail?.shown), proceed: Boolean(document.querySelector('#proceed:not([aria-busy="true"])')), plan: document.getElementById('plan-state')?.textContent ?? null, lines: state.detail?.messages.length ?? 0 })`);
    check("its read fills it in without undoing Proceed pressed on it", !filled.shown && !filled.proceed && filled.plan === "Carrying out" && filled.lines > 0, JSON.stringify(filled));

    // Opened again, it shows what it said at once, and leaves the machine's voice as it was.
    await run("closeCard(); true");
    await until("!state.openCard && !document.querySelector('.detail')", "the conversation closed");
    const machine = await run(`state.cards.find((card) => card.id === ${JSON.stringify(planned)}).machine_id`);
    await run(`speaksOn[${JSON.stringify(machine)}] = true; true`);
    timings.openRemembered = await run(`timeTo(() => openCard(${JSON.stringify(planned)}), () => state.openCard === ${JSON.stringify(planned)} && document.querySelectorAll('.detail .messages .message').length > 0)`);
    check("shown from memory, it leaves the machine's voice as it was", (await run(`state.detail?.shown === true && speaksOn[${JSON.stringify(machine)}] === true`)) === true);
    await sleep(3500);

    // A Stop remembered from when its agent worked does not show once the list says the agent stopped.
    const worker = await run("state.cards.find((card) => card.stage === 'running' && !card.room_id && !card.terminal)?.id ?? null");
    await open(worker, "#stop");
    await run("closeCard(); true");
    await until("!state.openCard && !document.querySelector('.detail')", "the conversation closed");
    const gone = await run(`(() => {
      state.cards = state.cards.map((card) => card.id === ${JSON.stringify(worker)} ? { ...card, stage: 'your_turn', ask: null, updated_at: card.updated_at + 60 } : card);
      openCard(${JSON.stringify(worker)});
      return { shown: state.detail?.shown === true, stop: Boolean(document.getElementById('stop')), lines: state.detail?.messages.length ?? 0 };
    })()`);
    check("a Stop remembered from before is not shown once the list says the agent stopped", gone.shown && !gone.stop && gone.lines > 0, JSON.stringify(gone));
    await sleep(3500);
    await run("window.slow = null; true");

    // On a phone, Back off a conversation.
    await cdp("Emulation.setDeviceMetricsOverride", { width: 411, height: 923, deviceScaleFactor: 2.625, mobile: true });
    await reloadDemo();
    await until("state.phone === true", "a phone");
    await slowly();
    await open(await titled("Faster home page"), "#back");
    timings.phoneBack = await run("timeTo(() => document.getElementById('back').click(), () => !state.openCard && !document.querySelector('.detail'))");

    console.log(`     milliseconds from press to screen: ${JSON.stringify(timings)}`);
    for (const [what, ms] of Object.entries(timings)) check(`${what} shows at once on a slow connection`, ms >= 0 && ms <= QUICK, `${ms} ms`);
  } finally {
    await run("window.slow = null; true").catch(() => {});
    await cdp("Page.removeScriptToEvaluateOnNewDocument", { identifier: slow.result.identifier });
    await cdp("Emulation.clearDeviceMetricsOverride", {});
  }
};

// What this device kept of its machines from a run before, as `kept` answers it outside the demo, while every read of
// the machines takes `window.keptWait` ms. With `kept-check` set to "none" in localStorage, nothing was kept.
const KEPT = `(() => {
  const at = Math.floor(Date.now() / 1000);
  const machine = { id: "machine-kept", name: "KEPT-DESK", online: true, last_seen: at, os: "windows", linked_apps: [], version: "kept" };
  const project = { id: "project-kept", name: "Storefront", machine_id: machine.id, machine_name: machine.name, harness: "claude", online: true, last_seen: at, busy: false, access: "edit_folder" };
  let real = null;
  const wrapped = async (command, args) => {
    if (command === "kept") return localStorage.getItem("kept-check") === "none" ? null : { machines: [machine], projects: [project], cards: [], scheduled: [] };
    if (command === "api" && args?.method === "GET") await new Promise((done) => setTimeout(done, window.keptWait ?? 3000));
    return real(command, args);
  };
  Object.defineProperty(window, "invokeStandIn", { configurable: true, get: () => (real ? wrapped : undefined), set: (value) => {
    real = value;
    window.__TAURI__.event = { listen(name, callback) {
      if (name === "activity") window.keptActivity = callback;
    } };
  } });
})();`;

/**
 * The App shows what this device kept of its machines the moment it opens, before any machine has answered, and
 * nothing it kept chimes, lights up or is put away. With nothing kept it waits for the machines, as before.
 */
checks.kept = async () => {
  const kept = await cdp("Page.addScriptToEvaluateOnNewDocument", { source: KEPT });
  try {
    await cdp("Page.navigate", { url: page });
    await until("document.readyState === 'complete'", "the page");
    await run("localStorage.clear(); true");
    await cdp("Page.reload", {});
    await until("typeof state !== 'undefined' && state.loaded", "the kept copy", 2000);
    const shown = await run(`({ row: Boolean(projectEntry('project-kept')), machines: state.machines.map((machine) => machine.name).join(),
      reading: Boolean(loading.now), seeded: arrivals.seeded, pairing: Boolean(document.getElementById('first-pairing')) })`);
    check("what was kept shows before any machine answers, and is only shown", shown.row && shown.machines === "KEPT-DESK" && shown.reading && !shown.seeded && !shown.pairing, JSON.stringify(shown));
    await shot("kept");
    check("native activity reaches the page outside the demo while commands are intercepted", await run(`(() => {
      window.keptActivity({ payload: { machine_id: "machine-kept", items: [] } });
      return live.pushing.has("machine-kept");
    })()`));
    // The machines' own answer replaces it: here, outside the demo, no machine is paired.
    await until("!loading.now && Boolean(document.getElementById('first-pairing'))", "the machines' answer", 6000);
    check("the machines' answer replaces what was kept", (await run("!projectEntry('project-kept') && arrivals.seeded")) === true);

    await run("localStorage.setItem('kept-check', 'none'); true");
    await cdp("Page.reload", {});
    await until("typeof state !== 'undefined' && Boolean(loading.now)", "the first read");
    check("with nothing kept, the App waits for the machines", (await run("!state.loaded && !document.getElementById('first-pairing')")) === true);
    await until("state.loaded && Boolean(document.getElementById('first-pairing'))", "the machines' answer", 6000);
  } finally {
    await cdp("Page.removeScriptToEvaluateOnNewDocument", { identifier: kept.result.identifier });
    await run("localStorage.removeItem('kept-check'); true").catch(() => {});
  }
};

// A project someone else's machine shared with this App, to plan on only, added to what the demo answers: its
// machine, a conversation whose plan waits, a card in Next and a scheduled card waiting for Schedule. The presses
// that reach the stand-in are kept in `window.sharedPresses`; the machine would refuse a Proceed, so it does too.
const SHARED = `(() => {
  const at = Math.floor(Date.now() / 1000);
  const machine = { id: "machine-julia", name: "JULIA-PC", online: true, last_seen: at, os: "windows", version: "demo" };
  const project = { id: "project-recipes", name: "Recipes", harness: "claude", machine_id: machine.id, machine_name: machine.name, online: true, last_seen: at,
    busy: false, access: "edit_folder", offered: ["claude", "agy"], role: "plan", owner_name: "Julia" };
  const plan = "Recipes can be found by what is in the fridge.\\n\\n## Change\\n- search/ingredients.ts matches recipes by ingredient.";
  const card = { id: "card-recipes", project_id: project.id, machine_id: machine.id, project_name: project.name, machine_name: machine.name, title: "Search by ingredient",
    stage: "your_turn", outcome: null, session_id: "session-recipes", harness: "claude", updated_at: at, kind: "task", current_instruction: null, terminal: false,
    ask: { id: "ask-recipes", kind: "plan", plan }, proceeded: false, machine_last_seen: at, last_agent_message: plan, task_end: null };
  const messages = [{ role: "reply", author: "Julia", text: "Let people search recipes by ingredient.", queued: false, created_at: at - 200 }, { role: "project_agent", text: plan, queued: false, created_at: at - 100 }];
  const task = (id, title, lane, extra = {}) => ({ id, project_id: project.id, title, lane, position: 1, notes: [], brief: "# " + title, briefing: false, card_id: null, origin_card_id: null,
    problem: null, created_at: at, updated_at: at, done_at: null, stage: null, schedule: null, approved: false, paused: false, next_at: null, last_at: null, schedule_of: null, ...extra });
  const next = task("task-recipes-next", "Print a shopping list", "next");
  const scheduled = task("task-recipes-weekly", "Weekly menu", "scheduled", { schedule: { repeat: "days", days: ["mon"], at: "08:00", zone: "UTC" } });
  window.sharedPresses = [];
  let real = null;
  let app = null;
  const wrapped = async (command, args) => {
    if (command === "send_instruction" && args?.cardId === card.id) {
      window.sharedPresses.push(args.action);
      if (args.action === "proceed") throw "Only Julia can approve work on this project.";
      return { card: { ...card, ask: null, stage: "queued" }, messages: [...messages, { role: "reply", text: args.text, queued: true, created_at: at }], voice_messages: true, tasks: [] };
    }
    if (command === "api" && args?.method === "GET" && args.path === "/v1/cards/" + card.id) return { card, messages, voice_messages: true, tasks: [] };
    if (command === "api" && args?.method === "GET" && args.path === "/v1/projects/" + project.id + "/tasks") return [next];
    const answer = await real(command, args);
    if (command === "session_info" && answer?.demo) { app = answer.app_id; return { ...answer, paired: [...answer.paired, machine.id] }; }
    if (command !== "api" || args?.method !== "GET") return answer;
    if (args.path === "/v1/machines") return [...answer, { ...machine, linked_apps: [app] }];
    if (args.path === "/v1/projects") return [...answer, project];
    if (args.path === "/v1/cards") return [...answer, card];
    if (args.path === "/v1/scheduled") return [...answer, scheduled];
    return answer;
  };
  Object.defineProperty(window, "invokeStandIn", { configurable: true, get: () => (real ? wrapped : undefined), set: (value) => { real = value; } });
})();`;

/**
 * People on one project. The owner lets someone in to a project from its sheet with their App's code and a role,
 * changes the role and removes them. On a project shared with this App to plan on, a decision it can't make says
 * whom it waits for, isn't counted as its own, and the owner's controls are left out.
 */
checks.people = async () => {
  await openDemo();
  const facts = (name) => run(`(() => { closeSheet(); openCardFacts(state.projects.find((project) => project.name === ${JSON.stringify(name)})); return true; })()`);
  const people = () => run("[...document.querySelectorAll('#card-people [data-person]')].map((button) => [button.closest('.setting-row').querySelector('.setting-label').textContent, button.dataset.role, button.textContent])");
  await facts("Storefront");
  await until("Boolean(document.getElementById('card-invite'))", "the people on Storefront");
  check("the owner appears first and has no per-project edit", await run("document.querySelector('#card-people .setting-row [data-role]')?.matches('span[data-role=owner]')"));
  check("a project's sheet lists who was let in, with their role", JSON.stringify(await people()) === JSON.stringify([["Sam", "proceed", "Proceed"]]), JSON.stringify(await people()));
  check("and Invite", (await run("document.getElementById('card-invite')?.textContent")) === "Invite");
  await shot("people-project-sheet");

  await run("document.getElementById('card-invite').click(); true");
  await until("Boolean(document.getElementById('invite-sheet'))", "the invite sheet");
  const roles = await run("[...document.querySelectorAll('#invite-sheet .segmented button')].map((button) => [button.dataset.value, button.textContent, button.classList.contains('active')])");
  check("the invite sheet offers the three roles, Plan first", JSON.stringify(roles) === JSON.stringify([["plan", "Plan", true], ["proceed", "Proceed", false], ["allow", "Proceed and Allow", false]]), JSON.stringify(roles));
  const cut = await run("[...document.querySelectorAll('#invite-sheet .segmented button')].filter((button) => button.scrollWidth > button.clientWidth + 1).map((button) => button.textContent)");
  check("and no role's words are cut", cut.length === 0, JSON.stringify(cut));
  await run("document.getElementById('invite-send').click(); true");
  await until("!document.getElementById('invite-error').hidden", "the missing code");
  check("Invite without a code says so", (await run("document.getElementById('invite-error').textContent")) === "Type the code their App shows.");
  // The sheet fades in over the one it came from.
  await sleep(400);
  await shot("people-invite-sheet");
  await typeInto("invite-code", "AB12-CD34");
  await typeInto("invite-name", "Jo");
  await run("document.getElementById('invite-send').click(); true");
  await until("Boolean(document.getElementById('card-facts')) && !document.getElementById('invite-sheet')", "the invite to go through", 10000);
  check("once their App answers, the sheet closes and says so", (await run("document.querySelector('.toast')?.textContent")) === "Jo can work on Storefront now.", await run("document.querySelector('.toast')?.textContent"));
  await facts("Storefront");
  await until("document.querySelectorAll('#card-people [data-person]').length === 2", "Jo on Storefront");
  check("and they are listed with their role", JSON.stringify(await people()) === JSON.stringify([["Sam", "proceed", "Proceed"], ["Jo", "plan", "Plan"]]), JSON.stringify(await people()));

  await run("[...document.querySelectorAll('#card-people [data-person]')].find((button) => button.dataset.role === 'proceed').click(); true");
  await until("Boolean(document.getElementById('person-sheet'))", "Sam's sheet");
  await run("document.querySelector('#person-sheet .segmented [data-value=\"allow\"]').click(); true");
  await run("document.getElementById('person-save').click(); true");
  await until("Boolean(document.getElementById('card-facts')) && document.querySelectorAll('#card-people [data-person]').length === 2", "the sheet back with the change", 6000);
  check("a role changed shows at once", JSON.stringify((await people())[0]) === JSON.stringify(["Sam", "allow", "Proceed and Allow"]), JSON.stringify(await people()));
  await run("[...document.querySelectorAll('#card-people [data-person]')].find((button) => button.dataset.role === 'plan').click(); true");
  await until("Boolean(document.getElementById('person-remove'))", "Jo's sheet");
  await run("document.getElementById('person-remove').click(); true");
  check("removing the last project warns before unpairing", await run("document.getElementById('sheet-title').textContent.includes('unpair')"));
  await run("document.getElementById('confirm-remove-person').click(); true");
  await until("Boolean(document.getElementById('card-facts')) && document.querySelectorAll('#card-people [data-person]').length === 1", "Jo removed", 6000);
  check("Remove takes them off the project", JSON.stringify(await people()) === JSON.stringify([["Sam", "allow", "Proceed and Allow"]]), JSON.stringify(await people()));
  await run("closeSheet(); true");

  await facts("Mobile App");
  await until("Boolean(document.getElementById('codex-owners'))", "Codex access");
  check("Codex shows owners without offering an invite", await run("!document.getElementById('card-invite') && Boolean(document.querySelector('#card-people [data-role=owner]'))"));
  await shot("people-codex");
  await facts("Admin Dashboard");
  await until("Boolean(document.getElementById('card-invite'))", "an unshared project");
  await run("document.getElementById('card-invite').click(); document.querySelector('.menu-item[data-app]').click(); true");
  check("an existing member can join a second project without a code", await run("!document.getElementById('invite-code') && document.getElementById('person-save').textContent === 'Invite'"));
  await run("document.getElementById('person-save').click(); true");
  await until("Boolean(document.querySelector('#card-people [data-role=plan]'))", "Sam on both projects");
  await run("document.querySelector('#card-people [data-role=plan]').click(); document.getElementById('person-remove').click(); document.getElementById('confirm-remove-person').click(); true");
  await until("Boolean(document.getElementById('card-invite')) && !document.querySelector('#card-people [data-person]')", "Sam removed from Admin Dashboard");
  await facts("Storefront");
  await until("Boolean(document.getElementById('card-invite'))", "Storefront after removing the other project");
  check("removing one project keeps the other role intact", JSON.stringify(await people()) === JSON.stringify([["Sam", "allow", "Proceed and Allow"]]));
  await run("closeSheet(); true");

  const shared = await cdp("Page.addScriptToEvaluateOnNewDocument", { source: SHARED });
  try {
    await openDemo();
    await until("Boolean(document.querySelector('.hub .project-card[data-project-id=\"project-recipes\"] .waits-for'))", "the shared project's card on Home");
    const home = await run(`(() => {
      const card = document.querySelector('.hub .project-card[data-project-id="project-recipes"]');
      return { waits: card.querySelector('.waits-for').textContent, later: Boolean(card.querySelector('[data-action="later"]')),
        decides: [...card.querySelectorAll('[data-action="proceed"], [data-action="schedule"], [data-action="allow"]')].length,
        counted: waitingAsks().some((one) => one.project_id === "project-recipes"),
        label: projectState(state.projects.find((one) => one.id === "project-recipes")).label,
        row: (({ group, word }) => [group, word])(rowFacts(...((tiles) => [tiles[0], tiles])(phoneTiles(state.projects.find((one) => one.id === "project-recipes"))))) };
    })()`);
    check("on a project shared to plan on, Home's card says whom the plan waits for, and keeps Later", home.waits === "Waits for Julia" && home.later && home.decides === 0, JSON.stringify(home));
    check("and that plan isn't counted as waiting for this App", home.counted === false, JSON.stringify(home));
    check("its card says it waits for the owner, and a phone doesn't list it as waiting for this App", home.label === "Waiting for Julia" && home.row[0] !== "waiting" && home.row[1] === "Brief", JSON.stringify(home));
    await sleep(1200);
    await shot("people-shared-home");
    await run("navigate('decisions'); true");
    await until("document.querySelectorAll('.decision-entry').length > 0", "Decisions beside a shared project");
    const decides = await run(`(() => {
      const kept = state.projects;
      const listed = [...document.querySelectorAll('.decision-entry')].map((one) => one.dataset.card);
      try { state.projects = kept.filter((project) => project.role); return { listed, tabs: decisionsTabs().map(([tab]) => tab) }; } finally { state.projects = kept; }
    })()`);
    check("Decisions leaves out what this App can't decide on a shared project", !decides.listed.includes("card-recipes") && decides.listed.length === (await run("waitingCount()")), JSON.stringify(decides));
    check("and an App that owns no project has no Secrets there", decides.tabs.join() === "waiting,decided", JSON.stringify(decides));
    await run("navigate('home'); true");

    await run("openCard('card-recipes'); true");
    await until("Boolean(document.querySelector('#plan-panel #waits-for'))", "the plan bar in the conversation");
    const bar = await run("({ proceed: Boolean(document.getElementById('proceed')), schedule: Boolean(document.getElementById('schedule-plan')), later: Boolean(document.getElementById('later-plan')) })");
    check("in the conversation the plan bar has Later and whom it waits for, without Proceed or Schedule", !bar.proceed && !bar.schedule && bar.later, JSON.stringify(bar));
    check("and never says it waits for this App", (await run("!document.getElementById('plan-state')")) === true);
    await sleep(600);
    await shot("people-shared-conversation");
    await run("act('proceed', state.detail.card.ask.plan, state.detail.card); true");
    await sleep(500);
    const refused = await run("({ presses: window.sharedPresses.slice(), notice: [document.getElementById('card-error'), document.querySelector('.toast')].filter((node) => node && !node.hidden).map((node) => node.textContent).join(' ') })");
    check("a Proceed is stopped before it leaves, and says whose it is", !refused.presses.includes("proceed") && refused.notice.includes("Only Julia can decide that"), JSON.stringify(refused));

    const owners = await run(`(() => {
      const project = state.projects.find((one) => one.id === "project-recipes");
      closeSheet();
      openCardFacts(project);
      const permission = { ...state.cards.find((one) => one.id === "card-recipes"), ask: { id: "ask-run", kind: "permission", action: "Run npm test" } };
      const planOnly = permissionPanel(permission, permission.ask);
      state.projects = state.projects.map((one) => one.id === project.id ? { ...one, role: "allow" } : one);
      const allowed = permissionPanel(permission, permission.ask);
      state.projects = state.projects.map((one) => one.id === project.id ? { ...one, role: "plan" } : one);
      const seen = { auto: Boolean(document.getElementById("card-auto")), director: Boolean(document.getElementById("card-director")), people: !document.getElementById("card-people").hidden, mark: agentMark(project).tagName,
        planOnly: [Boolean(planOnly.querySelector(".waits-for")), planOnly.querySelectorAll("button").length],
        allowed: [...allowed.querySelectorAll("button")].map((button) => button.dataset.action) };
      closeSheet();
      return seen;
    })()`);
    check("its sheet has no Auto-approve, no Director and no People, and its agent can't be switched", !owners.auto && !owners.director && !owners.people && owners.mark !== "BUTTON", JSON.stringify(owners));
    check("a request to run something waits for the owner, and with Allow it has Deny and Allow but never Always", owners.planOnly[0] && owners.planOnly[1] === 0 && owners.allowed.join() === "deny,allow", JSON.stringify(owners));

    await run("chooseBoardProjectQuietly('project-recipes'); navigate('board'); true");
    await until("Boolean(document.querySelector('.lane[data-lane=\"next\"] .task'))", "the shared project's board");
    const board = await run("({ waits: document.querySelector('.lane[data-lane=\"next\"] .lane-head .waits-for')?.textContent ?? null, start: Boolean(document.getElementById('start-next')) })");
    check("on its board Start waits for the owner", board.waits === "Waits for Julia" && !board.start, JSON.stringify(board));

    await run("navigate('scheduled'); true");
    await until("Boolean(document.querySelector('.scheduled-row[data-task=\"task-recipes-weekly\"]'))", "the shared scheduled card");
    const scheduled = await run("({ waits: Boolean(document.querySelector('.scheduled-row[data-task=\"task-recipes-weekly\"] .waits-for')), counted: scheduledWaiting() })");
    check("its scheduled card waits for the owner and isn't counted", scheduled.waits && scheduled.counted === 0, JSON.stringify(scheduled));

    const rooms = await run("(() => { openRoomSheet(); const picked = Boolean(document.getElementById('room-pick-project-recipes')); closeSheet(); return picked; })()");
    check("rooms leave it out", rooms === false);

    // On a phone: its row, the plan bar and the invite sheet fit, and no word is cut.
    await run("navigate('home'); true");
    await cdp("Emulation.setDeviceMetricsOverride", { width: 390, height: 844, deviceScaleFactor: 2, mobile: true });
    await cdp("Emulation.setTouchEmulationEnabled", { enabled: true, maxTouchPoints: 5 });
    try {
      const past = `(() => [...document.querySelectorAll('.main *, #tabbar *, .sheet *')].filter((node) => node.offsetParent !== null && node.getBoundingClientRect().right > innerWidth + 1 && !node.closest('.lights, .room-members')).map((node) => node.className || node.tagName).slice(0, 4))()`;
      const cut = `(() => [...document.querySelectorAll('.waits-for, .row-act, .btn, .segmented button')].filter((node) => node.offsetParent !== null && node.scrollWidth > node.clientWidth + 1).map((node) => node.textContent))()`;
      await until("state.phone === true && Boolean(document.querySelector('.home-row[data-project=\"Recipes\"] .waits-for'))", "the shared project's row on a phone");
      await sleep(600);
      const row = await run(`({ group: document.querySelector('.home-row[data-project="Recipes"]').closest('.home-group')?.dataset.group, past: ${past}, cut: ${cut} })`);
      check("on a phone its row isn't under what waits for this App, and fits", row.group !== "waiting" && row.past.length === 0 && row.cut.length === 0, JSON.stringify(row));
      await shot("people-phone-home");
      await run("openCard('card-recipes'); true");
      await until("Boolean(document.querySelector('#plan-panel #waits-for'))", "the plan bar on a phone");
      await sleep(600);
      const bar = await run(`({ past: ${past}, cut: ${cut} })`);
      check("on a phone the plan bar with Later and whom it waits for fits", bar.past.length === 0 && bar.cut.length === 0, JSON.stringify(bar));
      await shot("people-phone-conversation");
      const waits = { 390: await misfits("#plan-panel") };
      await sizePhone(360, 780);
      await sleep(300);
      waits[360] = await misfits("#plan-panel");
      const narrowest = await run(`({ past: ${past}, cut: ${cut} })`);
      check("with Later and whom it waits for whole, inside the bar and apart, at 390 and at 360", allFit(waits[390]) && allFit(waits[360]) && narrowest.past.length === 0 && narrowest.cut.length === 0, JSON.stringify({ waits, narrowest }));
      await sizePhone(390, 844);
      await sleep(300);
      await run("closeCard(); true");
      await facts("Storefront");
      await until("Boolean(document.getElementById('card-invite'))", "Invite on a phone");
      await run("document.getElementById('card-invite').click(); true");
      await until("Boolean(document.getElementById('invite-sheet'))", "the invite sheet on a phone");
      await sleep(600);
      const sheet = await run(`({ past: ${past}, cut: ${cut} })`);
      check("on a phone the invite sheet's three roles fit", sheet.past.length === 0 && sheet.cut.length === 0, JSON.stringify(sheet));
      await shot("people-phone-invite");
      await press("Escape");
      await until("!!document.getElementById('card-invite')", "the phone's project sheet after Cancel");
      await sleep(420);
      check("the phone returns to the same project and all its roles fit", await run(`document.getElementById('sheet-title').textContent === "Storefront" && ${past}.length === 0 && ${cut}.length === 0`));
      await shot("people-phone-project");
      await run("closeSheet(); true");
    } finally {
      await cdp("Emulation.setTouchEmulationEnabled", { enabled: false });
      await cdp("Emulation.clearDeviceMetricsOverride", {});
    }
  } finally {
    await cdp("Page.removeScriptToEvaluateOnNewDocument", { identifier: shared.result.identifier });
  }
};

const BRIDGE_DEMO = `(() => {
    const projects = ["Storefront", "Design Studio", "Billing"].map((name, i) => ({
      name, id: "p" + i, folder: "D:/Work/" + name, harness: ["claude", "agy", "codex"][i],
      access: i === 1 ? "full_access" : "edit_folder", busy: i === 0, harness_found: true, director: i === 0 ? "agy" : null,
      scheduled: i === 1 ? 2 : 0, rooms: i === 1 ? ["Checkout"] : [],
    }));
    const people = [
      { app_id: "desktop", name: "Robin", device: "Studio PC", owner: true, projects: {} },
      { app_id: "phone", name: "Robin", device: "iPhone", owner: true, projects: {} },
      { app_id: "sam", name: "Sam", device: "Pixel 9", owner: false, projects: { p0: "plan", p1: "allow" } },
    ].map(person => ({ ...person, version: "0.4.0 (123abcd)", added_at: Math.floor(Date.now()/1000) - 350 }));
    let pairing = {state: "idle"};
    const defaults = { model: {}, effort: {} };
    const usual = { cards_at_once: 4, lookups_at_once: 5, longest_brief: 100000 };
    const numbers = { ...usual };
    const voice = { on: true, downloading: null, voice_downloading: null, error: null, voice_error: null, model: "neutts", active_model: "neutts", fallback_reason: null, quality: "q4k" };
    window.demoVoice = voice;
    const customVoices = [];
    // Which agent programs are missing or not signed in, once a check says so in window.agentSetup. Until then nothing answers.
    const absent = (harness) => (window.agentSetup ?? []).some((one) => one.harness === harness && ["missing", "installing", "install_failed"].includes(one.state));
    window.installAsked = [];
    window.invokeStandIn = async (command, args) => {
      if (command === "agent_setup") return structuredClone(window.agentSetup ?? null);
      if (command === "install_agent") {
        window.installAsked.push(args.harness);
        window.agentSetup.find((one) => one.harness === args.harness).state = "installing";
        return;
      }
      if (command === "list_projects") return window.noProjects ? [] : projects;
      if (command === "people") return structuredClone(people);
      if (command === "trusted_apps") return people.map(person => ({ ...person, sealing_key: "paired" }));
      if (command === "status") return { ...numbers, usage_floor_percent: window.floor ?? 10, has_drives: true, worktrees_in: window.worktreesIn ?? null,
        worktrees_folder: window.worktreesIn && !window.worktreesGone ? window.worktreesIn + "/unimatrix-1a2b3c4d" : "C:/Data/worktrees", machine_name: "Studio PC", connected: true, hub_url: "https://hub.example", version: "0.4.0",
        voice_messages: { ...voice },
        agents: ["claude", "codex", "agy"].map(harness => ({ harness, found: !absent(harness), offered: !absent(harness) })) };
      if (command === "model_choices") return [
        { harness: "claude", id: "opus", name: "Opus 5.5", default: true, efforts: ["low", "medium", "high", "xhigh", "max"] },
        { harness: "claude", id: "sonnet", name: "Sonnet 5.5", default: false, efforts: ["low", "medium", "high"] },
        { harness: "codex", id: "gpt-6.1-sol", name: "GPT-6.1-Sol", default: true, efforts: ["low", "medium", "high", "xhigh"] },
        { harness: "agy", id: "gemini-4-neon-high", name: "Gemini 4 Neon (High)", default: true, efforts: [] },
      ].map(model => ({ ...model, bridge_default: defaults.model[model.harness] === model.id, ...(defaults.effort[model.harness] ? { bridge_effort: defaults.effort[model.harness] } : {}) }));
      if (command === "set_model_default") { defaults.model[args.harness] = args.model; return; }
      if (command === "set_effort_default") { window.effortSet = args; defaults.effort[args.harness] = args.effort; return; }
      if (command === "code_pairing") return pairing;
      if (command === "current_pairing") return null;
      // Nothing newer is looked for, as in a build without a release key. The updates check answers this itself.
      if (command === "update_state") return null;
      if (command === "pair_with_code") {
        window.lastPair = args;
        if (args.invite) people.push({ app_id: args.invite.name.toLowerCase(), device: "Laptop", version: "0.4.0", owner: false, ...args.invite });
        pairing = {state: "paired", app: args.invite?.name};
        return;
      }
      if (command === "set_person") {
        const person = people.find(p => p.app_id === args.appId);
        if (args.name !== null) person.name = args.name;
        person.projects = args.projects;
        return true;
      }
      if (command === "revoke_app") people.splice(people.findIndex(p => p.app_id === args.appId), 1);
      if (command === "set_usage_floor_percent") {
        if (args.percent === 42) throw "Save failed";
        window.floor = args.percent;
        return;
      }
      if (command.startsWith("set_") && command.slice(4) in numbers) {
        window.numberSet = args;
        numbers[command.slice(4)] = Object.values(args)[0] ?? usual[command.slice(4)];
        return;
      }
      if (command === "pick_folder") return window.folderPicked ?? null;
      if (command === "set_worktrees_in") {
        window.worktreesSet = args;
        if (args.place === "D:/Work/Storefront") throw "D:/Work/Storefront is in the project Storefront. Choose another folder";
        window.worktreesIn = args.place;
        return;
      }
      if (command === "set_agents_at_once") { window.atOnce = args.cap; return; }
      if (command === "set_director") { window.directorSet = args; projects.find(p => p.id === args.id).director = args.harness; return; }
      if (command === "remove_project") { projects.splice(projects.findIndex(p => p.id === args.id), 1); return; }
      if (command === "list_builtin_voices") return [
        ["default", "Default"], ["miles", "Miles"], ["hugh", "Hugh"], ["edwin", "Edwin"],
        ["maeve", "Maeve"], ["bryony", "Bryony"], ["delia", "Delia"], ["pippa", "Pippa"],
      ].map(([id, label]) => ({ id, label, custom: false, resting: false }));
      if (command === "list_custom_voices") return structuredClone(customVoices);
      if (command === "set_voice_model") {
        voice.model = args.model;
        if (window.phononDownloading && args.model === "phonon") {
          voice.active_model = "neutts";
          voice.voice_downloading = 42;
          voice.fallback_reason = "Speaking with NeuTTS Mini 1 while Phonon 40M downloads.";
        } else {
          voice.active_model = args.model;
          voice.voice_downloading = null;
          voice.fallback_reason = null;
        }
        window.voiceModelSet = args.model;
        return;
      }
      if (command === "set_voice_quality") { voice.quality = args.quality; return; }
      if (command === "pick_voice_file") return window.voiceFilePicked ?? null;
      if (command === "transcribe_voice_file") {
        if (String(args.path).includes("short")) throw "2.1 seconds is too short. Choose a WAV of 5 to 8 seconds.";
        return { transcript: "The morning train arrived right on time.", duration_ms: 6200, rate: 24000, pcm: "AAAAAA==" };
      }
      if (command === "add_custom_voice") {
        const created = { id: "custom-" + (customVoices.length + 1), name: args.name, transcript: args.transcript, lang: args.lang, wav_file: args.name + ".wav", duration_ms: 6200, created_at: Math.floor(Date.now() / 1000), warnings: [] };
        customVoices.push(created);
        return structuredClone(created);
      }
      if (command === "remove_custom_voice") {
        const at = customVoices.findIndex(v => v.id === args.id);
        if (at >= 0) customVoices.splice(at, 1);
        return;
      }
      return [];
    };
  })()`;

/** The Bridge window at its minimum width, with a second device and an invite spanning two projects. */
checks.bridge = async () => {
  const mock = await cdp("Page.addScriptToEvaluateOnNewDocument", { source: BRIDGE_DEMO });
  const click = (selector) => run(`document.querySelector(${JSON.stringify(selector)}).click(); true`);
  const headersFit = () => run(`(() => {
    const header = document.querySelector(".column-head");
    const cells = header.nextElementSibling.querySelector(".person-row")?.children ?? header.nextElementSibling.children;
    return header.children.length >= 5 && [0, 1, 2].every(i => Math.abs(header.children[i].getBoundingClientRect().left - cells[i].getBoundingClientRect().left) < 1);
  })()`);
  const fits = async () => run(`[...document.querySelectorAll('.top, .inner, .project, .person-row, .sheet, .segmented button')].every(e => e.scrollWidth <= e.clientWidth + 1)`);
  const screen = async (name) => { await sleep(420); await shot("bridge-" + name); };
  try {
    await cdp("Emulation.setDeviceMetricsOverride", { width: 900, height: 600, deviceScaleFactor: 1, mobile: false });
    await cdp("Page.navigate", { url: new URL("bridge/index.html", page).href });
    await until("Boolean(document.getElementById('project-list'))", "Bridge projects");
    await screen("projects");
    check("project headers line up with their columns", await headersFit());
    check("Projects counts owners and members with names on hover", await run("document.querySelector('.project-people').dataset.count === '3' && document.querySelector('.project-people').dataset.tip.includes('Sam')") && await fits());
    // A project's Director is switched here, on the agent program it runs on, and the list names that program.
    const directors = await run("[...document.querySelectorAll('.project:not(.column-head)')].map(row => [row.dataset.project, row.querySelector('.project-director').textContent, row.dataset.director ?? null])");
    check("the project list has a Director column naming the program a Director runs on", JSON.stringify(directors) === JSON.stringify([["Storefront", "Gemini", "agy"], ["Design Studio", "", null], ["Billing", "", null]]), JSON.stringify(directors));
    await click("[data-project=Billing] .open");
    const sheetDirector = await run("(() => { const row = document.getElementById('project-director'); return { label: row.closest('.form-row').querySelector('.form-label').textContent, choices: [...row.querySelectorAll('[data-value]')].map(b => b.dataset.value), on: row.querySelector('[aria-checked=true]')?.dataset.value }; })()");
    check("a project's sheet has a Director row: Off or the programs this machine offers, Off while it has none",
      sheetDirector.label === "Director" && sheetDirector.choices.join() === "off,claude,codex,agy" && sheetDirector.on === "off", JSON.stringify(sheetDirector));
    await click("#project-director [data-value=agy]");
    await screen("project-director");
    await click("#save-project");
    await until("Boolean(window.directorSet) && document.querySelector('[data-project=Billing] .project-director')?.textContent === 'Gemini'", "the Director switched on");
    const switchedOn = await run("JSON.stringify(window.directorSet)");
    check("saved, it switches the Director on with that program", switchedOn === JSON.stringify({ id: "p2", harness: "agy" }), switchedOn);
    await run("window.directorSet = null; true");
    await click("[data-project=Billing] .open");
    await click("#save-project");
    await sleep(200);
    check("saved unchanged, the Director is left as it is", (await run("window.directorSet")) === null);
    await click("[data-project=Billing] .open");
    await click("#project-director [data-value=off]");
    await click("#save-project");
    await until("window.directorSet && document.querySelector('[data-project=Billing] .project-director')?.textContent === ''", "the Director switched off");
    check("Off switches it off", JSON.stringify(await run("window.directorSet")) === JSON.stringify({ id: "p2", harness: null }));
    await click("[data-project=Billing] .project-people");
    check("Codex only lists owners", await run("!!document.getElementById('codex-owners') && !document.getElementById('card-invite')"));
    await click("#project-cancel");
    await click(".project-people");
    await screen("project");
    check("the footer leaves the last role visible", await run("document.querySelector('#card-people [data-person=sam]').getBoundingClientRect().bottom <= document.querySelector('.sheet-actions').getBoundingClientRect().top + 1"));
    check("the Bridge uses the same editable project roles", await run("document.querySelector('#card-people [data-person=sam]')?.textContent === 'Plan'") && await fits());
    await click(".sheet [data-value=codex]");
    check("selecting Codex for a shared project blocks a conflicting save and invitation", await run("document.getElementById('save-project').disabled && document.getElementById('card-invite').disabled && !document.getElementById('project-error').hidden"));
    await click(".sheet [data-value=claude]");
    await run("document.getElementById('project-name').value = 'Draft'; true");
    await click("#card-people [data-person=sam]");
    await click("#person-sheet [data-value=proceed]");
    await click("#person-save");
    await until("!!document.querySelector('#card-people [data-role=proceed]')", "the edited role");
    check("editing one grant preserves the project draft and other role", await run("document.getElementById('project-name').value === 'Draft' && state.people[2].projects.p1 === 'allow'"));
    await click("#card-invite");
    await typeInto("invite-code", "AB12-CD34");
    await typeInto("invite-name", "Jo");
    await click("#invite-send");
    await until("!!document.querySelector('#card-people [data-person=jo]')", "the project invitation");
    check("an invite from a project is limited to that project", await run("JSON.stringify(window.lastPair.invite.projects) === JSON.stringify({p0:'plan'})"));
    await click("#project-cancel");
    await click("[data-value=people]");
    if (process.env.UI_CHECK_SHOTS) await until("!document.querySelector('.toast')", "the pairing confirmation to fade");
    await screen("people");
    check("people headers line up with their columns", await headersFit());
    check("People lists owners first and shows every grant", await run("[...document.querySelectorAll('button.person-row')].map(e => e.dataset.person).join() === 'owner,owner,sam,jo' && document.querySelectorAll('[data-person=sam] [data-role]').length === 2") && await fits());
    await click("#invite-person");
    await screen("invite");
    check("Invite starts with no grants and Codex offers no role", await run("document.querySelector('[data-value=projects][aria-checked=true]') && !document.querySelector('#person-projects [data-project=Billing] button') && document.getElementById('save-person').disabled") && await fits());
    await typeInto("app-code", "AB12-CD34");
    await typeInto("person-name", "Kim");
    await click("#person-projects [data-project=Storefront] [data-value=plan]");
    await click("#person-projects [data-project='Design Studio'] [data-value=proceed]");
    await click("#save-person");
    check("the machine invitation sends the name and only the selected grants", await run("window.lastPair.invite.name === 'Kim' && JSON.stringify(window.lastPair.invite.projects) === JSON.stringify({p0:'plan',p1:'proceed'})"));
    await click("[data-person=sam]");
    await screen("member");
    await run("document.getElementById('person-name').value = 'Sam Lee'; true");
    await click("#person-projects [data-project=Storefront] [data-value=none]");
    await click("#save-person");
    await until("document.querySelector('[data-person=sam] .name')?.textContent === 'Sam Lee'", "member saved");
    check("a member's projects can be changed together", await run("document.querySelectorAll('[data-person=sam] .grant-name').length === 1"));
    await click("#pair-with-code");
    await screen("owner");
    await typeInto("app-code", "AB12-CD34");
    await click("#save-person");
    check("pairing my App explicitly grants owner access", await run("window.lastPair.invite === null"));
    await click("[data-person=jo]");
    await click("#person-remove");
    await click("#confirm-remove-app");
    await until("!document.querySelector('[data-person=jo]')", "unpaired member");
    await click("[data-value=settings]");
    check("pairing has moved out of Settings", await run("!document.getElementById('app-settings')"));
    // How many agents may work in one project at once: no limit unless a number is set.
    await until("Boolean(document.getElementById('agents-at-once'))", "Agents at once");
    const atOnce = await run("(() => { const field = document.getElementById('agents-at-once'); return { value: field.value, placeholder: field.placeholder, label: field.closest('.setting-row').textContent.trim(), group: field.closest('.group').id }; })()");
    check("Bridge Settings has Agents at once with its agents, empty for no limit", atOnce.value === "" && atOnce.placeholder === "No limit" && atOnce.label === "Agents at once" && atOnce.group === "agent-settings", JSON.stringify(atOnce));
    await run("document.getElementById('agents-at-once').scrollIntoView({ block: 'center' }); true");
    await screen("agents-at-once");
    await until("document.getElementById('usage-floor')?.getAttribute('aria-label') === 'Usage floor' && document.getElementById('usage-floor').value === '10'", "usage floor default");
    for (const value of ["101", "42", "0"]) {
      await run("window.floorField = document.getElementById('usage-floor'); window.floorField.value = ''; true");
      await typeInto("usage-floor", value);
      await run("window.floorField.blur(); true");
      if (value === "0") {
        await until("window.floor === 0 && !window.floorField.isConnected && document.getElementById('usage-floor')?.value === '0'", "zero after refresh");
      } else {
        const expected = value === "42" ? "Save failed." : "Enter a whole number from 0 to 100.";
        await until(`window.floor === undefined && !document.getElementById('usage-floor-error').hidden && document.getElementById('usage-floor-error').textContent === '${expected}'`, expected);
      }
    }
    // What a Director and a card's brief are held to: each saved as its field is left, refused out of its range, and the
    // usual number again once emptied.
    for (const { id, label, argument, usual, other, wrong, range } of [
      { id: "cards-at-once", label: "Cards at once", argument: "cards", usual: 4, other: 6, wrong: 21, range: "1 to 20" },
      { id: "lookups-at-once", label: "Look-ups at once", argument: "lookups", usual: 5, other: 8, wrong: 0, range: "1 to 20" },
      { id: "longest-brief", label: "Longest brief", argument: "characters", usual: 100000, other: 60000, wrong: 19999, range: "20000 to 200000" },
    ]) {
      const field = `document.getElementById("${id}")`, notice = `document.getElementById("${id}-error")`;
      const row = await run(`({ value: ${field}.value, name: ${field}.getAttribute("aria-label"), text: ${field}.closest(".setting-row").textContent.trim(), group: ${field}.closest(".group").id })`);
      check(`Bridge Settings has ${label} with its agents, at ${usual}`, row.value === String(usual) && row.name === label && row.text === label && row.group === "agent-settings", JSON.stringify(row));
      const types = async (value) => {
        await run(`window.numberSet = null; ${field}.value = ""; true`);
        await typeInto(id, String(value));
        await run(`${field}.blur(); true`);
      };
      await types(wrong);
      await until(`!${notice}.hidden && ${notice}.textContent === "Enter a whole number from ${range}." && window.numberSet === null`, `${label} refused at ${wrong}`);
      await types(other);
      await until(`window.numberSet?.${argument} === ${other} && ${field}.value === "${other}" && ${notice}.hidden`, `${label} saved at ${other}`);
      await run(`window.numberSet = null; ${field}.value = ""; ${field}.dispatchEvent(new Event("change")); true`);
      await until(`window.numberSet?.${argument} === null && ${field}.value === "${usual}"`, `${label} at its usual number once emptied`);
    }
    await run("document.getElementById('longest-brief').scrollIntoView({ block: 'center' }); true");
    await screen("limits");
    // Where a Director's agents work side by side: UniMatrix's own folder, until another place is chosen.
    const worktrees = () => run(`(() => {
      const button = document.getElementById("worktrees-in"), notice = document.getElementById("worktrees-error");
      return { place: button.dataset.place, shown: button.textContent.replace(/\\u200e/g, ""), label: button.getAttribute("aria-label"), group: button.closest(".group").id, notice: notice.hidden ? "" : notice.textContent };
    })()`);
    const chooses = async (folder) => {
      await run(`window.folderPicked = ${JSON.stringify(folder)}; window.worktreesSet = null; true`);
      await click("#worktrees-in");
      await click("#worktrees-choose");
    };
    const byDefault = await worktrees();
    check("Bridge Settings has Worktrees with its agents, in UniMatrix's folder until another is chosen",
      byDefault.place === "unimatrix" && byDefault.shown === "UniMatrix's folder" && byDefault.label === "Worktrees, UniMatrix's folder" && byDefault.group === "agent-settings" && !byDefault.notice, JSON.stringify(byDefault));
    await click("#worktrees-in");
    const places = await run("[...document.querySelectorAll('.menu .menu-item')].map((item) => [item.textContent, item.classList.contains('selected')])");
    check("it offers UniMatrix's folder, each project's drive and a folder to choose",
      JSON.stringify(places) === JSON.stringify([["UniMatrix's folder", true], ["Project's drive", false], ["Choose a folder…", false]]), JSON.stringify(places));
    await press("Escape");
    await chooses(null);
    await sleep(100);
    check("closing the picker changes nothing", (await run("window.worktreesSet")) === null && (await worktrees()).place === "unimatrix");
    await chooses("D:/Work/Storefront");
    await until("!document.getElementById('worktrees-error').hidden", "the refusal");
    const refusal = await worktrees();
    check("a folder that is refused says why under the row, and the choice stays",
      refusal.notice === "D:/Work/Storefront is in the project Storefront. Choose another folder." && refusal.place === "unimatrix", JSON.stringify(refusal));
    const FOLDER = "D:/Trees/" + "a folder with a long name/".repeat(5) + "agents";
    await chooses(FOLDER);
    await until(`document.getElementById("worktrees-in").dataset.place === ${JSON.stringify(FOLDER)}`, "the folder chosen");
    const chosen = await worktrees();
    check("a folder picked is sent, and the button shows its path, cut inside the row and whole in the tooltip",
      (await run("window.worktreesSet.place")) === FOLDER && chosen.shown === FOLDER && !chosen.notice
        && await run(`(() => { const button = document.getElementById("worktrees-in"), path = button.querySelector(".truncate"); return button.dataset.whole === ${JSON.stringify(FOLDER)} && path.scrollWidth > path.clientWidth && button.scrollWidth <= button.clientWidth + 1; })()`)
        && await fits(), JSON.stringify(chosen));
    await run("document.getElementById('worktrees-in').scrollIntoView({ block: 'center' }); true");
    await screen("worktrees");
    await run("window.worktreesGone = true; refresh().then(() => true)");
    const missing = await worktrees();
    check("while the folder is gone the row says that new work goes in UniMatrix's folder",
      missing.place === FOLDER && missing.notice === `${FOLDER} is not there. New work goes in UniMatrix's folder meanwhile.` && await fits(), JSON.stringify(missing));
    await typeInto("agents-at-once", "2");
    await run("document.getElementById('agents-at-once').dispatchEvent(new Event('change')); true");
    await until("window.atOnce === 2", "the limit saved");
    check("a number typed there is the machine's limit", true);
    // Each agent whose model has reasoning levels has a default reasoning beside its default model.
    await until("document.getElementById('default-model-claude')?.textContent === 'Default (Opus)'", "the agents' models");
    const reasoning = await run("({ claude: document.getElementById('default-effort-claude')?.textContent ?? null, codex: document.getElementById('default-effort-codex')?.textContent ?? null, agy: Boolean(document.getElementById('default-effort-agy')), after: document.getElementById('default-effort-claude')?.previousElementSibling?.id ?? null })");
    check("Claude Code and Codex have a default reasoning beside their default model, and Gemini has none",
      reasoning.claude === "Default reasoning" && reasoning.codex === "Default reasoning" && !reasoning.agy && reasoning.after === "default-model-claude", JSON.stringify(reasoning));
    await click("#default-effort-claude");
    await until("Boolean(document.querySelector('.menu [data-effort=xhigh]'))", "the default model's levels");
    const levels = await run("[...document.querySelectorAll('.menu .menu-item')].map((item) => item.textContent)");
    check("it offers the default model's levels, after Default reasoning", levels.join() === "Default reasoning,Low,Medium,High,Extra high,Max", JSON.stringify(levels));
    await click(".menu [data-effort=xhigh]");
    await until("document.getElementById('default-effort-claude')?.textContent === 'Extra high'", "the default reasoning kept");
    check("a level picked there is the machine's default for that agent", await run("window.effortSet.harness === 'claude' && window.effortSet.effort === 'xhigh'") && await fits());
    await run("document.getElementById('agent-settings').scrollIntoView({ block: 'center' }); true");
    await screen("agents-reasoning");
    // Another default model offers its own levels.
    await click("#default-model-claude");
    await until("Boolean(document.querySelector('.menu .menu-item'))", "the models");
    await run("[...document.querySelectorAll('.menu .menu-item')].find((item) => item.textContent === 'Sonnet 5.5').click(); true");
    await until("document.getElementById('default-model-claude')?.textContent === 'Sonnet 5.5'", "the default model changed");
    await click("#default-effort-claude");
    await until("Boolean(document.querySelector('.menu [data-effort=high]'))", "that model's levels");
    check("the levels follow the default model", (await run("[...document.querySelectorAll('.menu .menu-item')].map((item) => item.textContent).join()")) === "Default reasoning,Low,Medium,High");
    await press("Escape");
    // Remove says beforehand what goes with a project. Design Studio gets a Director here, and is all that Sam Lee still reaches.
    await run("document.activeElement?.blur(); invoke('set_director', { id: 'p1', harness: 'claude' }).then(refresh).then(() => { window.directorSet = null; return true; })");
    await click(".top [data-value=projects]");
    const row = (name) => `[data-project=${JSON.stringify(name)}]`;
    const asks = async (name) => {
      await until(`Boolean(document.querySelector(${JSON.stringify(`${row(name)} .remove`)}))`, `${name} in the list`);
      await click(`${row(name)} .remove`);
      return run(`(() => {
        const panel = document.querySelector(".sheet");
        return { title: document.getElementById("sheet-title").textContent, lines: Object.fromEntries([...document.querySelectorAll("#confirm-remove-loses li")].map((line) => [line.dataset.loses, line.textContent])),
          director: document.getElementById("confirm-remove-director-off")?.textContent ?? null, whole: panel.scrollHeight <= panel.clientHeight + 1 };
      })()`);
    };
    const kept = () => run("refresh().then(() => [...document.querySelectorAll('.project:not(.column-head)')].map((project) => project.dataset.project).join() === 'Storefront,Design Studio,Billing' && !document.querySelector('.scrim'))");
    const all = await asks("Design Studio");
    await screen("project-remove");
    const wide = await fits();
    await click("#confirm-remove-keep");
    check("removing a project says first what goes with it, all in view, and Keep removes nothing",
      all.title === "Remove Design Studio from UniMatrix?" && Object.keys(all.lines).join() === "folder,board,history,scheduled,rooms,people" && all.lines.board.includes("Director")
        && all.lines.scheduled.includes("2") && all.lines.rooms.includes("Checkout") && all.lines.people.includes("Sam Lee") && all.director === "Only switch off the Director" && all.whole && wide && await kept(), JSON.stringify({ ...all, wide }));
    const plain = await asks("Billing");
    await click("#confirm-remove-keep");
    check("a project with no Director, schedule, room or person of its own shows the three lines alone",
      Object.keys(plain.lines).join() === "folder,board,history" && !plain.lines.board.includes("Director") && plain.director === null, JSON.stringify(plain));
    await asks("Design Studio");
    await click("#confirm-remove-director-off");
    await until(`Boolean(window.directorSet) && document.querySelector(${JSON.stringify(`${row("Design Studio")} .project-director`)})?.textContent === ""`, "only the Director switched off");
    check("Only switch off the Director does that, and the project stays", JSON.stringify(await run("window.directorSet")) === JSON.stringify({ id: "p1", harness: null }) && await kept());
    // The agent programs: before the first project on Projects, and later in Settings, with what is still to be done for each.
    const setUp = (projects, claude = {}) => run(`window.noProjects = ${!projects}; window.agentSetup = ${JSON.stringify([
      { harness: "claude", state: "missing", reason: null, from: "claude.ai", ...claude },
      { harness: "codex", state: "signed_out", reason: null, from: "chatgpt.com" },
      { harness: "agy", state: "ready", reason: null, from: "antigravity.google" },
    ])}; refresh().then(() => true)`);
    const programs = () => run("[...document.querySelectorAll('#agent-setup [data-setup]')].map((line) => [line.dataset.harness, line.dataset.setup, line.querySelector('.setting-control').textContent])");
    await setUp(false);
    await screen("agent-setup");
    const first = await programs();
    check("with no projects the three agent programs are listed, each with Install, Sign in or Installed, and none of them blue",
      JSON.stringify(first) === JSON.stringify([["claude", "missing", "Install"], ["codex", "signed_out", "Sign in"], ["agy", "ready", "Installed"]])
        && await run("!document.getElementById('no-projects') && !document.querySelector('#agent-setup .primary') && document.getElementById('install-claude').dataset.tip.endsWith('from claude.ai')") && await fits(), JSON.stringify(first));
    const pressed = await run("(() => { document.getElementById('install-claude').click(); return document.querySelector('#agent-setup [data-setup]').dataset.setup; })()");
    await run("refresh().then(() => true)");
    const installing = (await programs())[0];
    const installAsked = await run("window.installAsked.join()");
    check("a press on Install says Installing at once, and asks for that program once",
      pressed === "installing" && installing.join() === "claude,installing,Installing" && installAsked === "claude", JSON.stringify({ pressed, installing, installAsked }));
    await setUp(false, { state: "install_failed", reason: "It took longer than 15 minutes" });
    await screen("agent-setup-failed");
    const failure = await run("['setup-error-claude', 'setup-again-claude', 'by-hand-claude'].map((id) => document.getElementById(id)?.textContent ?? null)");
    check("one that could not be installed says so in a row under it, with the reason in the tooltip, Try again and Install by hand",
      failure.join("|") === "Claude Code could not be installed.|Try again|Install by hand" && (await run("document.getElementById('setup-error-claude').dataset.tip")) === "It took longer than 15 minutes" && await fits(), JSON.stringify(failure));
    await setUp(true);
    check("with a project the agent programs are gone from Projects", await run("!document.getElementById('agent-setup') && document.querySelectorAll('.project:not(.column-head)').length === 3"));
    await click("[data-value=settings]");
    await until("Boolean(document.querySelector('#agent-settings [data-setup=missing] #install-claude'))", "Install in Settings");
    const inSettings = await run("['agent-claude', 'agent-claude-missing', 'sign-in-codex', 'agent-codex', 'sign-in-agy', 'agent-agy'].filter((id) => document.getElementById(id))");
    await run("document.getElementById('agent-settings').scrollIntoView({ block: 'center' }); true");
    await screen("agent-setup-settings");
    check("in Settings a missing program has Install and no switch, and one not signed in has Sign in beside its switch",
      inSettings.join() === "sign-in-codex,agent-codex,agent-agy" && await fits(), JSON.stringify(inSettings));

    // Voice model and custom voices list: importing a valid WAV under one's own name, rejecting a short one, and switching to Phonon.
    await run("document.getElementById('voice-settings').scrollIntoView({ block: 'center' }); true");
    await until("Boolean(document.getElementById('import-voice')) && document.querySelectorAll('#builtin-voices .voice-builtin').length === 8", "Bridge Settings voices");
    await click("#import-voice");
    await until("Boolean(document.getElementById('voice-import-form'))", "the import voice window");
    await run("window.voiceFilePicked = 'D:/Clips/short_clip.wav'; true");
    await click("#choose-voice-file");
    await until("!document.getElementById('voice-file-error').hidden", "the short recording refusal");
    await click("#voice-consent");
    await run("const t = document.getElementById('voice-transcript'); t.value = 'Too short.'; t.dispatchEvent(new Event('input')); true");
    const shortCheck = await run("({ err: document.getElementById('voice-file-error').textContent, invalid: document.getElementById('voice-file').classList.contains('invalid'), off: document.getElementById('save-voice').disabled })");
    await screen("voice-import-problem");
    await run("window.voiceFilePicked = 'D:/Clips/robin_sample.wav'; true");
    await click("#choose-voice-file");
    await until("document.getElementById('voice-file-error').hidden && document.getElementById('voice-transcript').value.includes('morning train')", "valid WAV transcribed");
    await run("const n = document.getElementById('voice-name'); n.value = ''; n.dispatchEvent(new Event('input')); true");
    await typeInto("voice-name", "Studio Narrator");
    const readyImport = await run("!document.getElementById('save-voice').disabled");
    await screen("voice-import");
    await click("#save-voice");
    await until("!document.querySelector('.scrim') && Boolean(document.querySelector('.voice-row[data-voice-name=\"Studio Narrator\"][data-voice-state=\"ready\"]'))", "the imported voice in the list");
    const importedRow = await run("(() => { const row = document.querySelector('.voice-row[data-voice-name=\"Studio Narrator\"]'); return { name: row?.querySelector('.name')?.textContent, play: Boolean(row?.querySelector('[data-action=play]:not(:disabled)')), remove: Boolean(row?.querySelector('[data-action=remove]')) }; })()");
    await screen("voices-list");
    check("a WAV imported under a name of one's own stands in the list under that name, and one that is too short can't be imported",
      shortCheck.invalid && shortCheck.err.includes("too short") && shortCheck.off && readyImport && importedRow.name === "Studio Narrator" && importedRow.play && importedRow.remove && await fits(),
      JSON.stringify({ shortCheck, readyImport, importedRow }));

    const beforePhonon = await run("({ quality: Boolean(document.getElementById('voice-quality')), importOff: document.getElementById('import-voice').disabled })");
    await run("window.phononDownloading = true; true");
    await click("#voice-model [data-value=phonon]");
    await until("document.getElementById('voice-model')?.dataset.model === 'phonon' && Boolean(document.getElementById('voice-quality')) && Boolean(document.getElementById('voice-model-status'))", "switched to Phonon while downloading");
    const whileDownloading = await run("({ active: document.getElementById('voice-model')?.dataset.activeModel, status: document.getElementById('voice-model-status')?.textContent ?? '' })");
    await run("window.phononDownloading = false; Object.assign(window.demoVoice, { active_model: 'phonon', voice_downloading: null, fallback_reason: null }); refresh().then(() => true)");
    await until("!document.getElementById('voice-model-status') && document.getElementById('voice-model')?.dataset.activeModel === 'phonon'", "Phonon ready");
    const onPhonon = await run("(() => { const quality = [...document.querySelectorAll('#voice-quality [data-value]')].map((b) => b.dataset.value); const imp = document.getElementById('import-voice'); const ownPlay = document.querySelector('.voice-row[data-voice-name=\"Studio Narrator\"] [data-action=play]'); return { quality: quality.join(), importOff: imp.disabled, importTip: imp.dataset.tip, ownPlayOff: ownPlay?.disabled ?? false, ownTip: ownPlay?.dataset.tip ?? '' }; })()");
    await screen("voice-phonon");
    check("switching to Phonon turns Import off, shows the 4-bit and 8-bit row, and names NeuTTS Mini 1 while Phonon downloads",
      !beforePhonon.quality && !beforePhonon.importOff && whileDownloading.active === "neutts" && whileDownloading.status.includes("NeuTTS Mini 1") && whileDownloading.status.includes("42%") && !whileDownloading.status.includes("Phonon")
        && onPhonon.quality === "q4k,q8" && onPhonon.importOff && onPhonon.importTip.includes("NeuTTS") && onPhonon.ownPlayOff && onPhonon.ownTip.includes("NeuTTS") && await fits(),
      JSON.stringify({ beforePhonon, whileDownloading, onPhonon }));
  } finally {
    await cdp("Page.removeScriptToEvaluateOnNewDocument", { identifier: mock.result.identifier });
    await cdp("Emulation.clearDeviceMetricsOverride");
  }
};

/**
 * A newer version, in both windows: an icon beside Minimize while one is out, and none otherwise. A real press on it opens
 * what is new, whose one button downloads the installer and then opens it. The switch in Settings is both programs'. The
 * App has a version notified once, and not while notices are off, and nothing of it shows on the lock screen.
 */
checks.updates = async () => {
  const OFFER = { version: "9.9.9", date: "2026-12-21", note: "Rooms open faster, and a long plan keeps its place.", phase: "offered", percent: 0, error: null };
  // Answers for either program's native side. `window.update` is what it says of updates, `window.updateAsked` what the page
  // asked it to do, and `window.hubOff` switches the Bridge Service's Task Hub off.
  const STAND_IN = `(() => {
    const standIn = window.invokeStandIn;
    Object.assign(window, { update: null, updateAsked: [], hubOff: false });
    window.invokeStandIn = async (command, args) => {
      if (command === "update_state") return structuredClone(window.update);
      if (command === "status" && window.hubOff) return { ...(await standIn(command, args)), task_hub: false };
      if (!["set_update_check", "download_update", "install_update", "notify_update"].includes(command)) return standIn(command, args);
      window.updateAsked.push(command);
      if (command === "set_update_check") window.update = { on: args.on, offer: null };
      if (command === "download_update") Object.assign(window.update.offer, { phase: "downloading", percent: 0, error: null });
      return null;
    };
    return true;
  })()`;
  const say = (update) => run(`window.update = ${JSON.stringify(update)}; readUpdate().then(() => true)`);
  const offer = (more = {}) => say({ on: true, offer: { ...OFFER, ...more } });
  /** What the page asked for since this was last read. */
  const asked = async () => (await run("window.updateAsked.splice(0)")).join();
  const hover = async (selector) => {
    await run(`document.querySelector(${JSON.stringify(selector)}).scrollIntoView({ block: "nearest" }); true`);
    const [x, y] = await middleOf(selector);
    await cdp("Input.dispatchMouseEvent", { type: "mouseMoved", x, y });
    return [x, y];
  };
  // A press of the mouse, not the node's own click(), so what lies over a button would take it.
  const click = async (selector) => {
    const [x, y] = await hover(selector);
    await cdp("Input.dispatchMouseEvent", { type: "mousePressed", x, y, button: "left", buttons: 1, clickCount: 1 });
    await cdp("Input.dispatchMouseEvent", { type: "mouseReleased", x, y, button: "left", buttons: 0, clickCount: 1 });
  };
  const shown = () => run("Boolean(document.getElementById('open-update'))");
  const icon = () => run(`(() => {
    const button = document.getElementById('open-update');
    if (!button) return null;
    const box = button.getBoundingClientRect(), minimize = document.getElementById('win-minimize').getBoundingClientRect();
    return { label: button.getAttribute('aria-label'), tip: button.dataset.tip, words: button.textContent, contrast: (${appearanceSample})('#open-update', 'color').contrast,
      beside: Math.abs(box.right - minimize.left) < 1 && Math.abs(box.top - minimize.top) < 1 && Math.abs(box.width - minimize.width) < 1 && Math.abs(box.height - minimize.height) < 1,
      reached: button.contains(document.elementFromPoint(box.left + box.width / 2, box.top + box.height / 2)) };
  })()`);
  const right = (found) => found?.label === "Update to 9.9.9" && found.tip === "UniMatrix 9.9.9 is available" && found.words === "" && found.beside && found.reached && found.contrast >= 3;
  const sheet = () => run(`(() => {
    const go = document.getElementById('update-go');
    if (!go) return null;
    const panel = go.closest('.sheet'), box = panel.getBoundingClientRect(), error = document.getElementById('update-error');
    return { title: document.getElementById('sheet-title').textContent, note: document.getElementById('update-note').textContent, go: go.textContent, off: go.disabled,
      error: error.hidden ? null : error.textContent, same: go === window.updateGo, buttons: panel.querySelectorAll('.sheet-actions button').length,
      fits: panel.scrollWidth <= panel.clientWidth + 1 && box.left >= 0 && box.right <= innerWidth + 1 && box.bottom <= innerHeight + 1 };
  })()`);
  const openIt = async () => {
    await click("#open-update");
    await until("Boolean(document.getElementById('update-go'))", "what is new");
    // It comes in with a short motion, and its button is pressed where it rests.
    await sleep(450);
  };

  /** What is the same in both windows, each open with STAND_IN on its page. */
  const inWindow = async (name, { version, settings, hub }) => {
    const shots = `updates-${name.toLowerCase()}`;
    await say(null);
    check(`${name}: no icon where nothing newer is looked for`, !(await shown()));
    await say({ on: true, offer: null });
    check(`${name}: and none while nothing newer is out`, !(await shown()));
    await offer();
    const found = await icon();
    check(`${name}: a newer version shows an icon as large as Minimize and right beside it, named for the version`, right(found), JSON.stringify(found));
    await hover("#open-update");
    await until("document.querySelector('.tip:not([hidden])')?.textContent === 'UniMatrix 9.9.9 is available'", "the icon's tip");
    await shot(`${shots}-icon`);

    await openIt();
    const first = await sheet();
    check(`${name}: a press of the mouse on it opens what is new, with Download`,
      first.title === "UniMatrix 9.9.9" && first.note === OFFER.note && first.go === "Download" && !first.off && first.error === null && first.buttons === 1 && first.fits, JSON.stringify(first));
    await shot(`${shots}-offered`);
    await run("window.updateGo = document.getElementById('update-go'); true");
    await asked();
    await click("#update-go");
    await until("document.getElementById('update-go')?.dataset.phase === 'downloading' && document.getElementById('update-go').textContent === 'Downloading 0%'", "the download begun");
    check(`${name}: Download asks for the download, once`, (await asked()) === "download_update");
    await offer({ phase: "downloading", percent: 42 });
    const half = await sheet();
    check(`${name}: the same button shows how far it is, and takes no press`, half.go === "Downloading 42%" && half.off && half.same && half.error === null, JSON.stringify(half));
    await click("#update-go");
    check(`${name}: a press meanwhile asks for nothing`, (await asked()) === "" && (await sheet())?.go === "Downloading 42%");
    await shot(`${shots}-downloading`);
    await offer({ phase: "failed", percent: 0, error: "The download stopped. Try again." });
    const failed = await sheet();
    check(`${name}: a download that failed says why, and offers Download again`, failed.go === "Download" && !failed.off && failed.same && failed.error === "The download stopped. Try again." && failed.fits, JSON.stringify(failed));
    await shot(`${shots}-failed`);
    await click("#update-go");
    await until("document.getElementById('update-go')?.textContent === 'Downloading 0%'", "the second download");
    check(`${name}: pressed again, it downloads again and the error goes`, (await asked()) === "download_update" && (await sheet()).error === null, JSON.stringify(await sheet()));
    await offer({ phase: "ready", percent: 100 });
    const ready = await sheet();
    check(`${name}: once it is downloaded and checked the button is Install`, ready.go === "Install" && !ready.off && ready.same && ready.error === null, JSON.stringify(ready));
    await shot(`${shots}-ready`);
    await click("#update-go");
    await until("window.updateAsked.length > 0 && !document.getElementById('update-go').disabled", "Install");
    check(`${name}: and only a press on it opens the installer`, (await asked()) === "install_update");
    await say({ on: true, offer: null });
    check(`${name}: with nothing newer any more the sheet closes and the icon goes`, (await sheet()) === null && !(await run("Boolean(document.querySelector('.scrim'))")) && !(await shown()));

    await settings();
    await say(null);
    check(`${name}: Settings has no switch where nothing newer is looked for`, !(await run("Boolean(document.getElementById('update-check'))")));
    await offer();
    await until("Boolean(document.getElementById('update-check'))", "the switch");
    const row = await run(`(() => {
      const box = document.getElementById('update-check'), row = box.closest('.setting-row');
      row.scrollIntoView({ block: 'center' });
      return { after: row.previousElementSibling.id, words: row.textContent, label: box.getAttribute('aria-label'), on: box.getAttribute('aria-checked') };
    })()`);
    check(`${name}: Check for updates is a switch under this program's version, on`, row.after === version && row.words === "Check for updates" && row.label === "Check for updates" && row.on === "true", JSON.stringify(row));
    await shot(`${shots}-switch`);
    await asked();
    await click("#update-check");
    await until("document.getElementById('update-check')?.getAttribute('aria-checked') === 'false'", "the switch off");
    check(`${name}: switched off, the icon goes with it`, (await asked()) === "set_update_check" && !(await shown()));
    await click("#update-check");
    await until("document.getElementById('update-check')?.getAttribute('aria-checked') === 'true'", "the switch on again");
    check(`${name}: and it switches on again`, (await asked()) === "set_update_check");
    await hub(false);
    check(`${name}: with the Task Hub off there is no switch`, !(await run("Boolean(document.getElementById('update-check'))")));
    await hub(true);
    check(`${name}: and it is back with the Task Hub`, await run("Boolean(document.getElementById('update-check'))"));
  };

  let mock = null;
  try {
    await sizeWindow(1400, 820);
    await openDemo();
    await run(STAND_IN);

    // Notices off hold the notification back. On again, the page asks for it once for a version.
    await run("localStorage.setItem('unimatrix.notice', 'off'); true");
    await offer();
    check("App: with notices off the icon shows and no notification is asked for", (await shown()) && (await asked()) === "");
    await run("localStorage.setItem('unimatrix.notice', 'on'); true");
    await offer();
    await offer();
    check("App: with notices on it is asked for, once", (await asked()) === "notify_update");

    await inWindow("App", {
      version: "version-app",
      settings: async () => {
        await run("showSettings('machines'); true");
        await until("Boolean(document.getElementById('version-app'))", "the App's version in Settings");
      },
      hub: (on) => run(`state.session.task_hub = ${on}; render(); true`),
    });

    // The icon in the strip outlasts the page being made again, as when the window turns to the phone's layout.
    await run("navigate('home'); true");
    await offer();
    await sizeWindow(480, 760);
    await until("state.phone === true", "the App at its least width");
    await sleep(500);
    const narrow = await icon();
    check("App: at 480 px the icon stays beside Minimize", right(narrow), JSON.stringify(narrow));
    const edge = await run("({ left: document.getElementById('open-update').getBoundingClientRect().left, bar: document.querySelector('.phone-bar-side.end').getBoundingClientRect().top, bottom: document.querySelector('.titlestrip').getBoundingClientRect().bottom, wide: document.documentElement.scrollWidth <= innerWidth })");
    check("App: inside the window, above the page's own buttons", edge.left >= 0 && edge.bar >= edge.bottom && edge.wide, JSON.stringify(edge));
    await shot("updates-app-480");
    await openIt();
    const low = await sheet();
    check("App: at 480 px what is new fits the window", low.fits && low.go === "Download", JSON.stringify(low));
    await shot("updates-app-480-offered");
    await run("closeSheet(); true");

    await sizeWindow(1400, 820);
    await until("state.phone === false", "the desktop layout again");
    const covered = await run(`savePin('2580').then(() => {
      const box = document.getElementById('open-update').getBoundingClientRect();
      lockNow();
      const lock = document.getElementById('lock-screen');
      return { inside: Boolean(lock.querySelector('.update-button')), over: lock.contains(document.elementFromPoint(box.left + box.width / 2, box.top + box.height / 2)) };
    })`);
    check("App: the lock screen covers the icon and has none of its own", covered.over && !covered.inside, JSON.stringify(covered));
    await shot("updates-app-locked");
    await run("unlock(); forgetPin(); true");

    await run("localStorage.setItem('unimatrix.appearance', 'dark'); true");
    await reloadDemo();
    await run(STAND_IN);
    await offer();
    const dark = await icon();
    check("App: in Dark the icon stands out too", right(dark) && (await run("document.documentElement.dataset.theme")) === "dark", JSON.stringify(dark));
    await sleep(500);
    await shot("updates-app-dark-icon");
    await openIt();
    await offer({ phase: "failed", error: "The download did not match the release, so it was deleted." });
    await shot("updates-app-dark-failed");
    await offer({ phase: "ready", percent: 100 });
    await shot("updates-app-dark-ready");
    await run("closeSheet(); localStorage.removeItem('unimatrix.appearance'); true");

    // The Bridge window at its least size, where the icon has the least room beside the tabs.
    await sizeWindow(900, 600);
    mock = await cdp("Page.addScriptToEvaluateOnNewDocument", { source: BRIDGE_DEMO });
    await cdp("Page.navigate", { url: new URL("bridge/index.html", page).href });
    await until("document.readyState === 'complete' && Boolean(document.getElementById('project-list'))", "Bridge projects");
    await run(STAND_IN);
    await inWindow("Bridge", {
      version: "version-bridge",
      settings: async () => {
        await run("document.querySelector('[data-value=settings]').click(); true");
        await until("Boolean(document.getElementById('version-bridge'))", "the Bridge Service's version in Settings");
      },
      hub: (on) => run(`window.hubOff = ${!on}; refresh().then(() => true)`),
    });
    await offer();
    const top = await run(`(() => {
      const tabs = document.querySelector('.top .segmented').getBoundingClientRect(), icon = document.getElementById('open-update').getBoundingClientRect(), close = document.getElementById('win-close').getBoundingClientRect();
      return { fits: [...document.querySelectorAll('.top, .top .segmented button')].every((node) => node.scrollWidth <= node.clientWidth + 1), tabs: tabs.right, icon: icon.left, close: close.right, width: innerWidth };
    })()`);
    check("Bridge: at its least width the icon leaves the tabs their room and Close its corner", top.fits && top.tabs <= top.icon && Math.abs(top.close - top.width) < 1, JSON.stringify(top));
    await run("window.updateIcon = document.getElementById('open-update'); refresh().then(() => true)");
    check("Bridge: reading the machine again leaves the icon as it is", await run("window.updateIcon.isConnected"));
    check("Bridge: the window asks for no notification, which its native side shows by itself", (await asked()) === "");
  } finally {
    if (mock) await cdp("Page.removeScriptToEvaluateOnNewDocument", { identifier: mock.result.identifier });
    await cdp("Emulation.clearDeviceMetricsOverride", {});
  }
};

/**
 * Settings is four tabs, each short enough to see whole: General, Agents, Voice and Machines. It opens on
 * General, a tab shows its own groups and no other's, and what belongs to one project is on that project's
 * sheet: its voice beside the Voice switch, while answers are heard, and the reasoning its agent runs with.
 */
checks.settings = async () => {
  await cdp("Emulation.setDeviceMetricsOverride", { width: 1400, height: 820, deviceScaleFactor: 1, mobile: false });
  await openDemo();
  await run("state.settingsTab = null; showSettings(); true");
  await until("Boolean(document.getElementById('settings-tabs'))", "the tabs");
  const tabs = await run("[...document.querySelectorAll('#settings-tabs [role=tab]')].map((tab) => [tab.dataset.value, tab.textContent, tab.getAttribute('aria-selected')])");
  check("Settings has four tabs and opens on General",
    JSON.stringify(tabs) === JSON.stringify([["general", "General", "true"], ["agents", "Agents", "false"], ["voice", "Voice", "false"], ["machines", "Machines", "false"]]), JSON.stringify(tabs));
  const expected = {
    general: ["name-settings", "appearance-settings", "reply-settings", "home-settings", "lock-settings", "demo-settings"],
    agents: ["model-settings"],
    voice: ["voice-settings"],
    machines: ["machine-settings", "hub-settings", "version-settings"],
  };
  for (const [tab, groups] of Object.entries(expected)) {
    await run(`document.querySelector('#settings-tabs [data-value=${tab}]').click(); true`);
    await until(`document.getElementById('settings')?.dataset.tab === '${tab}' && document.querySelector('#settings-tabs [aria-selected=true]')?.dataset.value === '${tab}'`, `the ${tab} tab`);
    if (tab === "agents") await until("Boolean(document.getElementById('effort-claude'))", "the models and their reasoning");
    await sleep(120);
    const seen = await run(`(() => {
      const page = document.querySelector('.main .page');
      return { groups: [...document.querySelectorAll('#settings > .group')].map((group) => group.id), page: page.clientHeight, needs: page.scrollHeight };
    })()`);
    check(`${tab} shows its own groups and no other's, and fits without scrolling`, JSON.stringify(seen.groups) === JSON.stringify(groups) && seen.needs <= seen.page + 1, JSON.stringify(seen));
    await shot(`settings-${tab}`);
  }
  // The tab stays where it was left, for the next time Settings is opened.
  await run("navigate('home'); true");
  await run("document.getElementById('open-settings').click(); true");
  await until("Boolean(document.getElementById('settings-tabs'))", "Settings again");
  check("Settings opens on the tab shown last", (await run("document.getElementById('settings').dataset.tab")) === "machines");

  // A project's voice is on its sheet while answers are heard, and nowhere in Settings.
  await run(`(() => {
    localStorage.setItem("unimatrix.answers-aloud", "on");
    state.voice = { ...(state.voice ?? {}), ready: true };
    window.sampled = [];
    sampleVoice = (project) => { sampled.push(project?.name ?? null); };
    return true;
  })()`);
  await run("showSettings('voice'); true");
  await until("Boolean(document.getElementById('answers-aloud'))", "the Voice tab with answers heard");
  check("Settings lists no project's voice", (await run("!document.getElementById('voices-settings') && !document.querySelector('#settings [data-action=sample-voice], #settings [id^=voice-]:not(#voice-settings)')")) === true);
  const aloudTip = await run("document.getElementById('answers-aloud')?.dataset.tip ?? ''");
  check("Answers aloud tooltip names no voice model", Boolean(aloudTip) && !/phonon|gradium|neutts|neuphonic/i.test(aloudTip), JSON.stringify(aloudTip));
  const project = await run("(({ id, name, machine_id }) => ({ id, name, machine_id }))(state.projects.find((one) => one.harness === 'claude'))");
  await run(`openCardFacts(state.projects.find((one) => one.id === ${JSON.stringify(project.id)})); true`);
  await until("Boolean(document.getElementById('card-voice-play'))", "the voice on the project's sheet");
  const voiceRow = await run(`(() => {
    const picker = document.getElementById(${JSON.stringify(`voice-${project.id}`)});
    const row = picker.closest('.setting-row');
    const name = picker.querySelector('.truncate');
    return { label: row.querySelector('.setting-label').textContent, voice: picker.textContent.trim(), whole: name.scrollWidth <= name.clientWidth, known: VOICES.some(([, label]) => label === picker.textContent.trim()),
      order: [...row.querySelector('.setting-control').children].map((node) => node.id), play: document.getElementById('card-voice-play').textContent };
  })()`);
  check("a project's sheet has its voice, named whole, and Play before the Voice switch",
    voiceRow.label === "Voice" && voiceRow.order.join() === `voice-${project.id},card-voice-play,card-voice` && voiceRow.known && voiceRow.whole && voiceRow.play === "Play", JSON.stringify(voiceRow));
  const facts = () => run("Object.fromEntries([...document.querySelectorAll('#card-facts .fact')].map((fact) => [fact.querySelector('.fact-label').textContent, fact.querySelector('.fact-value').textContent]))");
  const before = await facts();
  check("the sheet shows the reasoning its agent runs with, here its machine's default", before.Reasoning === "High" && Object.keys(before).indexOf("Reasoning") === Object.keys(before).indexOf("Model") + 1, JSON.stringify(before));
  await shot("settings-project-sheet");
  await run(`document.getElementById(${JSON.stringify(`voice-${project.id}`)}).click(); true`);
  await until("Boolean(document.querySelector('.menu .menu-item:not(.selected)'))", "the voices");
  const picked = await run("(() => { const item = document.querySelector('.menu .menu-item:not(.selected)'); const label = item.textContent; item.click(); return label; })()");
  await until(`document.getElementById(${JSON.stringify(`voice-${project.id}`)})?.textContent.trim() === ${JSON.stringify(picked)}`, "the picked voice named on the sheet");
  const after = await run(`({ voice: voiceOf(${JSON.stringify(project.id)}), sampled, sheet: Boolean(document.getElementById('card-facts')) })`);
  check("a voice picked there is named at once, kept and played, with the sheet still open",
    after.voice === picked.toLowerCase() && JSON.stringify(after.sampled) === JSON.stringify([project.name]) && after.sheet, JSON.stringify({ picked, after }));
  await run("document.getElementById('card-voice-play').click(); true");
  check("Play says a line in it", (await run("sampled.length")) === 2);
  await run("closeSheet(); true");
  // Custom voices from GET /v1/voices come first (scoped to the project's machine), survive selection,
  // rest when the machine speaks with Phonon (without losing the saved choice), and return with NeuTTS.
  await run(`(() => {
    window._voiceStandIn = window.invokeStandIn;
    window.invokeStandIn = (command, args) => {
      if (command === "api" && args?.method === "GET" && args.path === "/v1/voices" && window._mockVoices !== undefined) {
        return Promise.resolve(JSON.parse(JSON.stringify(window._mockVoices)));
      }
      return window._voiceStandIn(command, args);
    };
    return true;
  })()`);
  try {
    const otherMachine = await run(`state.machines.find((machine) => machine.id !== ${JSON.stringify(project.machine_id)}).id`);
    const builtinLabels = ["Default", "Miles", "Hugh", "Edwin", "Maeve", "Bryony", "Delia", "Pippa"];
    const builtinIds = builtinLabels.map((label) => label.toLowerCase());
    const voiceRows = (resting) => [
      ...builtinLabels.map((label, index) => ({ id: builtinIds[index], label, custom: false, resting: false, machine_id: project.machine_id })),
      { id: "custom-robin", label: "Robin", custom: true, resting, lang: "en", machine_id: project.machine_id },
      { id: "custom-other", label: "OtherPC", custom: true, resting: false, lang: "en", machine_id: otherMachine },
    ];
    await run(`window._mockVoices = ${JSON.stringify(voiceRows(false))}; openCardFacts(state.projects.find((one) => one.id === ${JSON.stringify(project.id)})); true`);
    await until(`!state.loadingVoices && Boolean(document.getElementById(${JSON.stringify(`voice-${project.id}`)})) && (state.voices ?? []).some((voice) => voice.id === 'custom-robin')`, "the custom voices on the sheet");
    await run(`document.getElementById(${JSON.stringify(`voice-${project.id}`)}).click(); true`);
    await until("Boolean(document.querySelector('.menu .menu-item'))", "the voice menu with custom voices");
    const ownOrder = await run("[...document.querySelectorAll('.menu .menu-item')].map((item) => item.textContent)");
    check("own voices appear first in the picker, scoped to the project's machine, before the built-in ones",
      JSON.stringify(ownOrder) === JSON.stringify(["Robin", ...builtinLabels]), JSON.stringify(ownOrder));
    await run("document.querySelector('.menu .menu-item').click(); true");
    await until(`document.getElementById(${JSON.stringify(`voice-${project.id}`)})?.textContent.trim() === 'Robin'`, "the picked custom voice named on the sheet");
    await run("closeSheet(); true");
    await run(`openCardFacts(state.projects.find((one) => one.id === ${JSON.stringify(project.id)})); true`);
    await until(`!state.loadingVoices && Boolean(document.getElementById(${JSON.stringify(`voice-${project.id}`)}))`, "the sheet reopened with the custom voice");
    const keptCustom = await run(`({ label: document.getElementById(${JSON.stringify(`voice-${project.id}`)}).textContent.trim(), voice: voiceOf(${JSON.stringify(project.id)}) })`);
    check("a picked custom voice survives closing and reopening the sheet",
      keptCustom.label === "Robin" && keptCustom.voice === "custom-robin", JSON.stringify(keptCustom));
    await run("closeSheet(); true");

    // While the machine speaks with Phonon, its own voices rest: not offered, saved choice kept for when NeuTTS is back.
    await run(`window._mockVoices = ${JSON.stringify(voiceRows(true))}; openCardFacts(state.projects.find((one) => one.id === ${JSON.stringify(project.id)})); true`);
    await until(`!state.loadingVoices && document.getElementById(${JSON.stringify(`voice-${project.id}`)})?.textContent.trim() !== 'Robin'`, "the resting custom voice hidden on Phonon");
    await run(`document.getElementById(${JSON.stringify(`voice-${project.id}`)}).click(); true`);
    await until("Boolean(document.querySelector('.menu .menu-item'))", "the voice menu on Phonon");
    const restingState = await run(`(() => {
      const items = [...document.querySelectorAll('.menu .menu-item')].map((item) => item.textContent);
      closeOpenMenu?.();
      const label = document.getElementById(${JSON.stringify(`voice-${project.id}`)}).textContent.trim();
      return { items, label, saved: chosenVoices()[${JSON.stringify(project.id)}], active: voiceOf(${JSON.stringify(project.id)}) };
    })()`);
    check("on Phonon, own voices aren't offered and the saved choice is kept while a built-in voice speaks",
      JSON.stringify(restingState.items) === JSON.stringify(builtinLabels) && builtinLabels.includes(restingState.label)
      && restingState.saved === "custom-robin" && builtinIds.includes(restingState.active), JSON.stringify(restingState));
    await run("closeSheet(); true");

    // Once NeuTTS is back, the kept custom voice returns automatically.
    await run(`window._mockVoices = ${JSON.stringify(voiceRows(false))}; openCardFacts(state.projects.find((one) => one.id === ${JSON.stringify(project.id)})); true`);
    await until(`!state.loadingVoices && document.getElementById(${JSON.stringify(`voice-${project.id}`)})?.textContent.trim() === 'Robin'`, "the kept custom voice back on NeuTTS");
    check("when NeuTTS is back, the kept custom voice returns", (await run(`voiceOf(${JSON.stringify(project.id)})`)) === "custom-robin");
    await run("closeSheet(); true");

    // An older Bridge without /v1/voices returns no rows and goes on with the built-in voices.
    await run("window._mockVoices = []; loadVoices(true)");
    await until("!state.loadingVoices && Array.isArray(state.voices) && state.voices.length === 0", "empty voices from an older Bridge");
    const fallback = await run(`({ list: voicesFor(${JSON.stringify(project.machine_id)}).map((voice) => voice.label), active: voiceOf(${JSON.stringify(project.id)}) })`);
    check("a Bridge without /v1/voices goes on with the built-in names",
      JSON.stringify(fallback.list) === JSON.stringify(builtinLabels) && builtinIds.includes(fallback.active), JSON.stringify(fallback));
  } finally {
    await run(`(() => {
      closeOpenMenu?.();
      closeSheet();
      window.invokeStandIn = window._voiceStandIn;
      delete window._voiceStandIn;
      delete window._mockVoices;
      localStorage.removeItem("unimatrix.voices");
      return loadVoices(true);
    })()`);
  }
  // A reasoning picked in this App goes before the machine's default, and Gemini, which has none, shows none.
  await run("chooseEffort('claude', 'xhigh').then(() => true)");
  await run(`openCardFacts(state.projects.find((one) => one.id === ${JSON.stringify(project.id)})); true`);
  await until("Boolean(document.getElementById('card-facts'))", "the sheet again");
  check("a reasoning picked in this App is the one shown", (await facts()).Reasoning === "Extra high", JSON.stringify(await facts()));
  await run("closeSheet(); true");
  // Before the first turn an agent's own pick goes before the App's.
  await run(`(() => {
    const project = state.projects.find((one) => one.id === ${JSON.stringify(project.id)});
    openCardFacts(project, { ...state.cards.find((one) => one.project_id === project.id), id: "draft-level", session_id: null, last_effort: null, agent_effort: "low" });
    return true;
  })()`);
  await until("Boolean(document.getElementById('card-facts'))", "an agent's sheet");
  check("an agent's own reasoning goes before the one picked here", (await facts()).Reasoning === "Low", JSON.stringify(await facts()));
  await run("closeSheet(); true");
  await run(`(() => {
    const project = state.projects.find((one) => one.id === ${JSON.stringify(project.id)});
    openCardFacts(project, state.cards.find((one) => one.project_id === project.id && one.last_effort === "high" && one.session_id));
    return true;
  })()`);
  await until("Boolean(document.getElementById('card-facts')) && !state.loadingModels", "the agent's reported reasoning");
  const next = await run(`[...document.querySelectorAll('#card-facts .fact')].find((row) => row.querySelector('.fact-label').textContent === 'Reasoning')?.dataset.tip`);
  check("the agent shows the level it ran on and the tooltip names the different pick for next time",
    (await facts()).Reasoning === "High" && next?.includes("Extra high"), JSON.stringify({ facts: await facts(), next }));
  await run("closeSheet(); true");
  await run(`(() => {
    const project = state.projects.find((one) => one.id === ${JSON.stringify(project.id)});
    openCardFacts(project, { ...state.cards.find((one) => one.project_id === project.id), id: "older-agent", stage: "your_turn", session_id: "older-session", last_effort: null });
    return true;
  })()`);
  await until("Boolean(document.getElementById('card-facts')) && !state.loadingModels", "a session without a reported level");
  check("an agent that ran without reporting a level shows Default", (await facts()).Reasoning === "Default", JSON.stringify(await facts()));
  await run("closeSheet(); true");
  // What its machine says later, such as a new default set there, shows in the open sheet without opening it again.
  await run("chooseEffort('claude', '').then(() => true)");
  await run(`openCardFacts(state.projects.find((one) => one.id === ${JSON.stringify(project.id)})); true`);
  await until("Boolean(document.getElementById('card-facts')) && !state.loadingModels", "the sheet with its machine's answer");
  check("with nothing picked here the machine's default shows again", (await facts()).Reasoning === "High", JSON.stringify(await facts()));
  await run("state.models = state.models.map((model) => model.harness === 'claude' ? { ...model, bridge_effort: 'max' } : model); refreshCardFacts(); true");
  check("a default changed on its machine shows in the open sheet", (await facts()).Reasoning === "Max" && (await run("Boolean(document.getElementById('card-voice-play'))")), JSON.stringify(await facts()));
  await run("closeSheet(); true");
  await run("loadModels(true).then(() => true)");
  await run("chooseEffort('claude', '').then(() => true)");
  await run("openCardFacts(state.projects.find((one) => one.harness === 'agy')); true");
  await until("Boolean(document.getElementById('card-facts'))", "the Gemini project's sheet");
  check("an agent with no reasoning set shows none", !("Reasoning" in (await facts())), JSON.stringify(await facts()));
  await run("closeSheet(); true");

  // On a phone the tabs take the width under the title, and nothing reaches past the screen's edge.
  await cdp("Emulation.setDeviceMetricsOverride", { width: 411, height: 923, deviceScaleFactor: 2.625, mobile: true });
  await cdp("Emulation.setTouchEmulationEnabled", { enabled: true, maxTouchPoints: 5 });
  try {
    await openDemo();
    await until("state.phone === true", "the App on a phone");
    for (const tab of Object.keys(expected)) {
      await run(`showSettings('${tab}'); true`);
      await until(`document.getElementById('settings')?.dataset.tab === '${tab}'`, `the phone's ${tab} tab`);
      await sleep(450);
      const wide = await run("[...document.querySelectorAll('.main *')].filter((node) => node.offsetParent !== null && node.getBoundingClientRect().right > innerWidth + 1).map((node) => node.id || node.className || node.tagName).slice(0, 4)");
      const bar = await run("(() => { const tabs = document.getElementById('settings-tabs').getBoundingClientRect(); return { left: Math.round(tabs.left), right: Math.round(innerWidth - tabs.right), fits: [...document.querySelectorAll('#settings-tabs button')].every((button) => button.scrollWidth <= button.clientWidth + 1) }; })()");
      check(`on a phone ${tab} fits the screen, under tabs as wide as the page`, wide.length === 0 && bar.fits && Math.abs(bar.left - bar.right) <= 1, JSON.stringify({ wide, bar }));
      await shot(`settings-phone-${tab}`);
    }
    // A project's sheet has room for its voice there too.
    await run("localStorage.setItem('unimatrix.answers-aloud', 'on'); state.voice = { ready: true }; openCardFacts(state.projects.find((one) => one.harness === 'claude')); true");
    await until("Boolean(document.getElementById('card-voice-play'))", "the voice on the phone's sheet");
    await sleep(450);
    const sheet = await run(`(() => {
      const name = document.querySelector('#card-controls .picker-button .truncate');
      const past = [...document.querySelectorAll('.sheet *')].filter((node) => node.offsetParent !== null && node.getBoundingClientRect().right > innerWidth + 1).map((node) => node.id || node.className || node.tagName).slice(0, 4);
      return { whole: name.scrollWidth <= name.clientWidth, past };
    })()`);
    check("on a phone the sheet names the voice whole, inside the screen", sheet.whole && sheet.past.length === 0, JSON.stringify(sheet));
    await shot("settings-phone-project-sheet");
    await run("closeSheet(); true");
  } finally {
    await cdp("Emulation.setTouchEmulationEnabled", { enabled: false });
    await cdp("Emulation.clearDeviceMetricsOverride");
  }
};

checks.models = async () => {
  await openDemo();
  await run("openCard(state.cards.find(c => c.project_name === 'Marketing Site').id)");
  await until("!!document.querySelector('#message')", "an idle conversation");
  await run(`(() => {
    state.detail.messages = [
      { role: "reply", text: "Check the board.\\n\\n" + TRANSCRIBED_NOTE, author: state.session.name },
      { role: "system", text: "The 'example' model is not supported when using Codex with a ChatGPT account." },
    ];
    paintDetail();
    return true;
  })()`);
  await run("document.getElementById('recover-message').click(); true");
  check("a rejected recording returns as editable text without sending or switching models", await run("document.getElementById('message').value === 'Check the board.' && draftOf(state.openCard) === 'Check the board.' && !state.session.models.codex && !outbox.size"));
  await typeInto("message", " Please.");
  await run("document.getElementById('recover-message').click(); true");
  check("recovery keeps newer draft edits", await run("document.getElementById('message').value.includes('Please.')"));
  await run("document.getElementById('recover-model').click(); true");
  await until("!!document.querySelector('.menu-item')", "Codex models");
  await run("document.querySelector('.menu-item:not(.selected)').click(); true");
  await until("!!state.session.models.codex", "an explicit model change");
  check("changing model keeps the draft and the same conversation", await run("document.getElementById('message').value.includes('Please.') && !!document.getElementById('recover-model')"));
};

/**
 * The whiteboard: drawn on with the mouse and with text and paste, a stroke shown before its machine answers,
 * sent with a message as a picture the conversation tags, the demo's agent drawing back live, three numbered
 * concepts with Pick, a number in the conversation opening the board on that picture, an older machine
 * keeping its pictures in the strip, and on a phone: More, a finger, and the bar.
 */
checks.whiteboard = async () => {
  await openDemo();
  const card = await run("state.cards.find((c) => c.title === 'Show delivery dates at checkout').id");
  await run(`selectProject(${JSON.stringify(card)}); navigate('whiteboard'); true`);
  await until(`state.view === 'whiteboard' && wb.loaded === ${JSON.stringify(card)} && Boolean(document.getElementById('wb-canvas'))`, "the whiteboard");
  await sleep(300);
  const backfilled = await run("wb.pieces.filter((piece) => piece.kind === 'picture').map((piece) => [piece.number, piece.by].join()).join(';')");
  check("the board holds the picture its agent showed before, as number 1", backfilled === "1,agent", backfilled);
  const at = await run("(() => { const box = document.getElementById('wb-canvas').getBoundingClientRect(); return [box.left, box.top, box.width, box.height]; })()");
  const [left, top, width, height] = at;
  const point = (fx, fy) => [Math.round(left + width * fx), Math.round(top + height * fy)];

  // A stroke is on the board before its machine has answered: the machine is held back while it is drawn.
  await run(`(() => { const standIn = window.invokeStandIn; window.heldWb = []; window.invokeStandIn = (command, args) => {
    if (command === 'api' && args?.method === 'POST' && /\\/whiteboard$/.test(args.path)) return new Promise((done) => window.heldWb.push(() => done(standIn(command, args))));
    return standIn(command, args); }; window.realStandIn = standIn; return true; })()`);
  await run("document.getElementById('wb-pen').click(); true");
  await dragFrom(point(0.15, 0.7), point(0.35, 0.65));
  const early = await run("({ ink: wb.pieces.filter((piece) => piece.kind === 'ink').length, held: window.heldWb.length, queue: wb.queue.length })");
  check("a stroke shows at once, before its machine answers", early.ink === 1 && early.held === 1 && early.queue === 1, JSON.stringify(early));
  await run("window.invokeStandIn = window.realStandIn; window.heldWb.forEach((go) => go()); true");
  await until("!wb.queue.length && !wb.flushing", "the stroke taken");

  await run("document.getElementById('wb-box').click(); true");
  await dragFrom(point(0.55, 0.2), point(0.75, 0.4));
  await run("document.getElementById('wb-text').click(); true");
  const [tx, ty] = point(0.56, 0.48);
  await cdp("Input.dispatchMouseEvent", { type: "mousePressed", x: tx, y: ty, button: "left", buttons: 1, clickCount: 1 });
  await cdp("Input.dispatchMouseEvent", { type: "mouseReleased", x: tx, y: ty, button: "left", buttons: 0, clickCount: 1 });
  await until("Boolean(wb.editor)", "the text box");
  await cdp("Input.insertText", { text: "Delivery date here" });
  await press("Enter");
  await run("document.getElementById('wb-ink-1').click(); document.getElementById('wb-arrow').click(); true");
  await dragFrom(point(0.5, 0.6), point(0.56, 0.42));
  // Pasted words become words on the board.
  await run("document.getElementById('wb-select').click(); document.activeElement?.blur(); const data = new DataTransfer(); data.setData('text/plain', 'Pasted from my notes'); document.dispatchEvent(new ClipboardEvent('paste', { clipboardData: data, bubbles: true })); true");
  await until("!wb.queue.length && !wb.flushing", "the drawing taken");
  const drawn = await run("wb.pieces.filter((piece) => piece.by === 'you').map((piece) => piece.kind + (piece.text ? ':' + piece.text : '')).sort().join(';')");
  check("pen, box, text, arrow and pasted words are on the board", drawn === "arrow;box;ink;text:Delivery date here;text:Pasted from my notes", drawn);
  check("and the bar shows the board will go with the next message", (await run("talk.bar.classList.contains('ready')")) === true);
  await shot("whiteboard-drawn");

  // Sent with an empty box: the board goes, the conversation tags it on the user's side, and the agent draws back.
  const before = await run("wb.pieces.filter((piece) => piece.by === 'agent').length");
  await run(`(() => { const standIn = window.invokeStandIn; window.sentWith = null; window.invokeStandIn = (command, args) => { if (command === 'send_instruction') window.sentWith = args; return standIn(command, args); }; window.realStandIn = standIn; return true; })()`);
  await run("talk.box.value = ''; sendPresence(); true");
  await until("window.sentWith !== null", "the message sent");
  const sent = await run("window.sentWith");
  check("Send with an empty box sends the board, signed by its hash", sent.text === "Look at the whiteboard." && sent.attachments?.length === 1 && /^[0-9a-f]{64}$/.test(sent.attachments[0]), JSON.stringify(sent));
  await until(`wb.pieces.filter((piece) => piece.by === 'agent').length > ${before}`, "the agent drawing back", 15000);
  const back = await run("wb.pieces.filter((piece) => piece.by === 'agent' && piece.kind !== 'picture').map((piece) => piece.kind).sort().join()");
  check("the demo's agent draws back on the board, live", back === "arrow,text", back);
  check("and the board goes again only once it changed", (await run("talk.bar.classList.contains('ready')")) === false);

  // Three concepts, numbered after the first picture, chosen with Pick.
  await run("window.sentWith = null; talk.box.value = 'Give me three concepts for the product card'; true");
  await run("document.getElementById('wb-pen').click(); true");
  await dragFrom(point(0.2, 0.85), point(0.3, 0.88));
  await until("!wb.queue.length && !wb.flushing", "the new stroke taken");
  await run("sendPresence(); true");
  await until("window.sentWith !== null", "the second message");
  await until("wb.pieces.filter((piece) => piece.choice).length === 3", "three concepts", 15000);
  const concepts = await run("wb.pieces.filter((piece) => piece.choice).map((piece) => piece.number + ':' + piece.caption).join(';')");
  check("three concepts arrive numbered 2 to 4, with their captions", concepts === "2:Photo on top;3:Photo beside the words;4:Price on the photo", concepts);
  await run("window.invokeStandIn = window.realStandIn; document.getElementById('wb-fit').click(); true");
  await sleep(600);
  await shot("whiteboard-concepts");
  // A tap on a concept with the select tool opens it large, with Pick.
  const third = await run(`(() => { const piece = wb.pieces.find((one) => one.choice && one.number === 3); const box = document.getElementById('wb-canvas').getBoundingClientRect();
    return [box.left + (piece.x + piece.w / 2 - wb.view.x) * wb.view.scale, box.top + (piece.y + piece.h / 2 - wb.view.y) * wb.view.scale]; })()`);
  await run("document.getElementById('wb-select').click(); true");
  await cdp("Input.dispatchMouseEvent", { type: "mousePressed", x: third[0], y: third[1], button: "left", buttons: 1, clickCount: 1 });
  await cdp("Input.dispatchMouseEvent", { type: "mouseReleased", x: third[0], y: third[1], button: "left", buttons: 0, clickCount: 1 });
  await until("Boolean(document.getElementById('wb-pick'))", "the concept opened with Pick");
  await shot("whiteboard-pick");
  await run("document.getElementById('wb-pick').click(); true");
  await until("state.cards.find((c) => c.id === wb.cardId)?.last_agent_message?.startsWith('Going with 3')", "the agent's answer to Pick", 15000);
  check("Pick sends which one, and the agent answers it", true);

  // The conversation names its pictures by number; a number opens the board on that picture.
  await run(`openCard(${JSON.stringify(card)}); true`);
  await until(`state.detail?.card.id === ${JSON.stringify(card)} && Boolean(document.querySelector('.pill.number'))`, "the conversation's numbers");
  const tags = await run("({ numbers: [...document.querySelectorAll('[data-action=\"open-whiteboard\"]')].map((tag) => tag.dataset.number).join(), boards: document.querySelectorAll('[data-action=\"open-snapshot\"]').length, strip: !document.querySelector('.image-strip') || document.querySelector('.image-strip').hidden, link: Boolean(document.getElementById('whiteboard-link')) })");
  check("the conversation shows its pictures as numbers, the boards sent as tags, and no strip", tags.numbers === "1,2,3,4" && tags.boards === 2 && tags.strip && tags.link, JSON.stringify(tags));
  await shot("whiteboard-conversation");
  await run("document.querySelector('[data-action=\"open-whiteboard\"][data-number=\"4\"]').click(); true");
  await until("state.view === 'whiteboard' && !state.openCard && wb.loaded === wb.cardId", "the board from a number");
  await sleep(500);
  check("a number opens the board with that picture in view", (await run("inView(wb.pieces.find((piece) => piece.number === 4))")) === true);

  // Pieces as the Bridge Service writes them, with no size or colour, and SVG drawings, one with HTML in it, draw; the
  // board still goes as a picture.
  await run(`(() => { const standIn = window.invokeStandIn; window.invokeStandIn = async (command, args) => {
    const answer = await standIn(command, args);
    if (command === 'api' && args?.method === 'GET' && /\\/whiteboard$/.test(args.path) && Array.isArray(answer?.pieces)) {
      const svg = (inside) => '<svg xmlns="http://www.w3.org/2000/svg" width="120" height="80">' + inside + '</svg>';
      answer.pieces = [...answer.pieces,
        { id: 'a1', kind: 'text', by: 'agent', text: 'From the Bridge', x: 0, y: -200, w: 180, h: 29 },
        { id: 'a2', kind: 'arrow', by: 'agent', points: [[200, -190], [260, -120]] },
        { id: 'a3', kind: 'svg', by: 'agent', svg: svg('<rect width="120" height="80" rx="12" fill="#7b5cff"/>'), x: 300, y: -220, w: 120, h: 80 },
        { id: 'a4', kind: 'svg', by: 'agent', svg: svg('<foreignObject width="120" height="80"><div xmlns="http://www.w3.org/1999/xhtml">Hi</div></foreignObject>'), x: 450, y: -220, w: 120, h: 80 }];
      answer.rev = (answer.rev ?? 0) + 1000;
    }
    return answer; }; window.realStandIn = standIn; return true; })()`);
  // Read whole again, once no other read is on its way.
  await until("(readWhiteboard(true), wb.pieces.some((piece) => piece.id === 'a4'))", "the Bridge's pieces");
  await sleep(800);
  const snapped = await run("whiteboardSnapshot().then((board) => board.sha256, (error) => 'failed: ' + error)");
  check("pieces as the Bridge writes them draw, SVG too, and the board still goes as a picture", /^[0-9a-f]{64}$/.test(snapped), snapped);
  await run("document.getElementById('wb-fit').click(); true");
  await sleep(300);
  await shot("whiteboard-bridge-pieces");
  await run("window.invokeStandIn = window.realStandIn; true");

  // A pasted picture shows at once, is kept on its machine, and stays on the board by the id the machine gave it.
  await run(`(async () => { const canvas = document.createElement('canvas'); canvas.width = 80; canvas.height = 60;
    const paint = canvas.getContext('2d'); paint.fillStyle = '#e33'; paint.fillRect(0, 0, 80, 60);
    const blob = await new Promise((done) => canvas.toBlob(done, 'image/png'));
    const data = new DataTransfer(); data.items.add(new File([blob], 'sketch.png', { type: 'image/png' }));
    document.getElementById('wb-select').click(); document.activeElement?.blur();
    document.dispatchEvent(new ClipboardEvent('paste', { clipboardData: data, bubbles: true })); return true; })()`);
  await until("wb.pieces.some((piece) => piece.kind === 'picture' && piece.by === 'you' && piece.image && !piece.local) && !wb.queue.length && !wb.flushing", "the pasted picture kept");
  check("a pasted picture is kept on its machine and put on the board", true);

  // Several agents picked: the board stays the first's, and the bar talks to it alone.
  const other = await run(`state.cards.find((one) => one.id !== ${JSON.stringify(card)} && whiteboardable(one)).id`);
  await run(`selectProject(${JSON.stringify(other)}, true); paint(); true`);
  await until(`selectedIds().length === 1 && selectedIds()[0] === ${JSON.stringify(card)} && wb.cardId === ${JSON.stringify(card)}`, "the first agent alone");
  check("with several agents picked, the board is the first's and only it stays picked", true);

  // Its machine offline: the last board read stays, with the offline dot, and nothing can be drawn or typed.
  const offline = await run(`(() => { const machine = state.machines.find((one) => one.id === state.cards.find((c) => c.id === wb.cardId).machine_id);
    machine.online = false; paintWhiteboardHead(whiteboardTarget());
    const seen = { dot: Boolean(wb.head.querySelector('.dot.offline')), off: wb.stage.classList.contains('off'), typing: wb.message.readOnly, pieces: wb.pieces.length };
    machine.online = true; paintWhiteboardHead(whiteboardTarget()); return seen; })()`);
  check("with its machine offline the board stays, read only, with the offline dot", offline.dot && offline.off && offline.typing && offline.pieces > 0, JSON.stringify(offline));

  // A project with no conversation picked: a new agent starts at once, and the board is its own.
  const project = await run(`state.cards.find((one) => one.id === ${JSON.stringify(card)}).project_id`);
  const agents = await run(`state.cards.filter((one) => one.project_id === ${JSON.stringify(project)}).length`);
  await run(`selectProject(FRESH + ${JSON.stringify(project)}); paint(); true`);
  await until(`wb.cardId && wb.cardId !== ${JSON.stringify(card)} && !isFresh(wb.cardId) && state.cards.find((one) => one.id === wb.cardId)?.project_id === ${JSON.stringify(project)}`, "a new agent's board", 15000);
  const now = await run(`state.cards.filter((one) => one.project_id === ${JSON.stringify(project)}).length`);
  check("a project with no conversation picked starts a new agent, whose board shows", now === agents + 1, `${agents} → ${now}`);
  await run(`selectProject(${JSON.stringify(card)}); paint(); true`);
  await until(`wb.cardId === ${JSON.stringify(card)}`, "the first board again");

  // A machine from before whiteboards keeps its pictures in the strip, and offers no board.
  await run(`(() => { const standIn = window.invokeStandIn; window.invokeStandIn = async (command, args) => {
    const answer = await standIn(command, args);
    if (command === 'api' && args?.method === 'GET' && args.path.startsWith('/v1/cards')) {
      const strip = (one) => { if (one && typeof one === 'object') delete one.whiteboard; };
      if (Array.isArray(answer)) answer.forEach(strip); else strip(answer?.card);
    }
    return answer; }; return true; })()`);
  await run("loadAll(); true");
  await until("state.cards.every((one) => !one.whiteboard)", "cards from an older machine");
  await run(`openCard(${JSON.stringify(card)}); true`);
  await until(`state.detail?.card.id === ${JSON.stringify(card)} && !state.detail.card.whiteboard`, "the conversation from an older machine");
  await sleep(400);
  const old = await run("({ strip: Boolean(document.querySelector('.image-strip:not([hidden])')), numbers: document.querySelectorAll('.pill.number').length, link: Boolean(document.getElementById('whiteboard-link')) })");
  check("an older machine keeps the strip, with no numbers and no Whiteboard", old.strip && old.numbers === 0 && !old.link, JSON.stringify(old));
  await run("closeCard(); navigate('whiteboard'); true");
  await until("Boolean(document.getElementById('wb-notice')) && !document.getElementById('wb-notice').hidden", "why there is no board");
  check("and its page says what it needs", (await run("document.getElementById('wb-notice').textContent")).includes("needs Bridge Service 0.7.0"));

  // A phone: Whiteboard under More, a finger draws, and the bar stays at the foot.
  await cdp("Emulation.setDeviceMetricsOverride", { width: 390, height: 844, deviceScaleFactor: 2, mobile: true });
  await cdp("Emulation.setTouchEmulationEnabled", { enabled: true, maxTouchPoints: 5 });
  try {
    await openDemo();
    await until("state.phone === true", "the phone layout");
    // The demo starts afresh, with new ids.
    const card = await run("state.cards.find((c) => c.title === 'Show delivery dates at checkout').id");
    await run(`selectProject(${JSON.stringify(card)}); true`);
    await run("document.getElementById('nav-more').click(); true");
    await until("Boolean(document.getElementById('nav-whiteboard'))", "More's sheet");
    await sleep(500);
    await run("document.getElementById('nav-whiteboard').click(); true");
    await until(`state.view === 'whiteboard' && wb.loaded === ${JSON.stringify(card)} && !document.querySelector('.scrim')`, "the whiteboard from More");
    await sleep(500);
    await run("document.getElementById('wb-pen').click(); true");
    const box = await run("(() => { const box = document.getElementById('wb-canvas').getBoundingClientRect(); return [box.left, box.top, box.width, box.height]; })()");
    const finger = (fx, fy) => ({ x: Math.round(box[0] + box[2] * fx), y: Math.round(box[1] + box[3] * fy), id: 1 });
    await cdp("Input.dispatchTouchEvent", { type: "touchStart", touchPoints: [finger(0.3, 0.5)] });
    for (let step = 1; step <= 10; step++) {
      await cdp("Input.dispatchTouchEvent", { type: "touchMove", touchPoints: [finger(0.3 + step * 0.04, 0.5 + step * 0.02)] });
      await sleep(16);
    }
    await cdp("Input.dispatchTouchEvent", { type: "touchEnd", touchPoints: [] });
    await until("wb.pieces.some((piece) => piece.kind === 'ink' && piece.by === 'you')", "a finger's stroke");
    const phone = await run(`(() => {
      const tools = document.getElementById('wb-tools').getBoundingClientRect(), stage = document.getElementById('wb-stage').getBoundingClientRect();
      const bar = document.getElementById('tabbar'), barTop = bar && !bar.hidden ? bar.getBoundingClientRect().top : innerHeight;
      return { tools: tools.right <= innerWidth + 1 && tools.left >= -1, stage: stage.bottom <= barTop + 1, more: document.getElementById('nav-more').getAttribute('aria-current') === 'page', cradle: Boolean(document.querySelector('#tabbar #cradle')) };
    })()`);
    check("on a phone, Whiteboard is under More, a finger draws, and the tools and board fit above the bar", phone.tools && phone.stage && phone.more && phone.cradle, JSON.stringify(phone));
    await shot("whiteboard-phone");

    // With the keyboard up, the board has the tab bar's room.
    await run("document.getElementById('wb-message').focus(); true");
    await sizePhone(390, 844 - 340);
    await until("document.documentElement.classList.contains('keyboard')", "the keyboard over the whiteboard");
    await sleep(300);
    const under = await run("({ foot: getComputedStyle(document.getElementById('whiteboard')).paddingBottom, row: Math.round(innerHeight - document.getElementById('wb-send-row').getBoundingClientRect().bottom) })");
    check("with the keyboard up, the whiteboard's box is right above it", under.foot === "8px" && under.row >= 0 && under.row <= 12, JSON.stringify(under));
    await shot("whiteboard-keyboard");
    await sizePhone(390, 844);
    await until("!document.documentElement.classList.contains('keyboard')", "the keyboard away again");
    await sleep(300);

    // Words written near the board's foot stay in sight over the keyboard, and where they are on the board.
    const begun = await run(`(() => {
      const stage = document.getElementById('wb-stage').getBoundingClientRect();
      const at = toBoard({ clientX: stage.left + 60, clientY: stage.bottom - 50 });
      openWbEditor(null, at);
      return at;
    })()`);
    await cdp("Input.insertText", { text: "Deliver by Friday" });
    await sizePhone(390, 844 - 340);
    await until("document.documentElement.classList.contains('keyboard')", "the keyboard over the words");
    await sleep(400);
    const placed = () => run(`(() => {
      const edges = (node) => { const box = node.getBoundingClientRect(); return { left: Math.round(box.left), right: Math.round(box.right), top: Math.round(box.top), bottom: Math.round(box.bottom) }; };
      return { box: edges(wb.editor.node), stage: edges(wb.stage), tools: edges(wb.toolbar), row: edges(wb.sendRow), at: wb.editor.at, scroll: [wb.stage.scrollTop, wb.stage.scrollLeft], focused: document.activeElement === wb.editor.node };
    })()`);
    const same = (seen) => JSON.stringify(seen.at) === JSON.stringify(begun);
    const words = await placed();
    check("words written near its foot are whole between the tools and the box, with the keyboard up",
      words.focused && words.box.top >= words.tools.bottom && words.box.bottom <= words.row.top && words.box.bottom <= words.stage.bottom && words.box.left >= words.stage.left && words.box.right <= words.stage.right, JSON.stringify(words));
    check("the board isn't scrolled under its tools, and the words are where they were on it", words.scroll.join() === "0,0" && same(words), JSON.stringify({ begun, words }));
    await shot("whiteboard-editor-keyboard");
    // Taller or wider than the room, the end they are written at stays in sight.
    const longer = async (more) => {
      await run(`(() => { const { node } = wb.editor; node.value = ${JSON.stringify(more)}; node.setSelectionRange(node.value.length, node.value.length); node.dispatchEvent(new Event('input')); return true; })()`);
      await sleep(100);
      return placed();
    };
    const tall = await longer(Array.from({ length: 60 }, (_, line) => `Line ${line + 1}`).join("\n"));
    check("words taller than the room keep their foot in sight", tall.box.top < tall.tools.bottom && tall.box.bottom <= tall.stage.bottom && tall.box.bottom > tall.tools.bottom && same(tall) && tall.scroll.join() === "0,0", JSON.stringify(tall));
    const wide = await longer("Deliver by Friday ".repeat(12).trim());
    check("and words wider than it the end of their line", wide.box.left < wide.stage.left && wide.box.right <= wide.stage.right && wide.box.right > wide.stage.right - 60 && same(wide) && wide.scroll.join() === "0,0", JSON.stringify(wide));
    const own = (await longer("Deliver by Friday")).box;
    const told = await run(`(() => {
      const { node } = wb.editor, { supports } = CSS;
      CSS.supports = () => false;
      node.style.fieldSizing = 'fixed';
      node.dispatchEvent(new Event('input'));
      const seen = { width: node.offsetWidth, whole: node.scrollWidth <= node.clientWidth };
      CSS.supports = supports;
      node.style.fieldSizing = node.style.width = '';
      return seen;
    })()`);
    check("in a browser that can't size a box to its words, it is as wide as they are too", told.whole && Math.abs(told.width - (own.right - own.left)) <= 8, JSON.stringify({ own, told }));
    await press("Enter");
    await until("!wb.editor && wb.pieces.some((piece) => piece.kind === 'text' && piece.text === 'Deliver by Friday')", "the words on the board");
    const written = await run("(({ x, y }) => [x, y])(wb.pieces.find((piece) => piece.kind === 'text' && piece.text === 'Deliver by Friday'))");
    check("and they are kept where they were begun", Math.abs(written[0] - begun[0]) <= 0.1 && Math.abs(written[1] - begun[1]) <= 0.1, JSON.stringify({ begun, written }));
  } finally {
    await cdp("Emulation.setTouchEmulationEnabled", { enabled: false });
    await cdp("Emulation.clearDeviceMetricsOverride", {});
  }
};

/**
 * A whiteboard's pages: New and DELETE, the count and the arrows, a drawing and an Undo for each page, a turn while a read
 * or a stroke is on its way, which page a message takes along, a picture's number, the page in front followed, a machine
 * from before pages, and the heading, clear of the window's own buttons and one line on the narrowest phone.
 */
checks.whiteboard_pages = async () => {
  // Lets the check see and hold back what the App asks about the board, and act on it as another App would.
  const watch = `(() => {
    const standIn = window.invokeStandIn;
    Object.assign(window, { wbAsked: [], wbHeld: [], wbHold: null, sentWith: null });
    window.elsewhere = (method, body) => standIn('api', { method, path: '/v1/cards/' + wb.cardId + '/whiteboard', body });
    window.letGo = () => { window.wbHold = null; window.wbHeld.splice(0).forEach((go) => go()); };
    window.invokeStandIn = (command, args) => {
      if (command === 'send_instruction') window.sentWith = args;
      if (command !== 'api' || !/\\/whiteboard$/.test(args?.path ?? '')) return standIn(command, args);
      window.wbAsked.push({ method: args.method, body: args.body });
      if (window.wbHold !== args.method) return standIn(command, args);
      return new Promise((done) => window.wbHeld.push(() => done(standIn(command, args))));
    };
    return true;
  })()`;
  /** Opens the board of one of the demo's conversations, with the demo at its start, and answers its id. */
  const openBoard = async (before = null) => {
    await openDemo();
    await run(watch);
    if (before) await run(before);
    const card = await run("state.cards.find((c) => c.title === 'Show delivery dates at checkout').id");
    await run(`selectProject(${JSON.stringify(card)}); navigate('whiteboard'); true`);
    await until(`state.view === 'whiteboard' && wb.loaded === ${JSON.stringify(card)} && Boolean(document.getElementById('wb-canvas'))`, "the whiteboard");
    await sleep(300);
    return card;
  };
  /** What the heading's controls show, and which of them are grey. */
  const controls = () => run(`(() => {
    const shown = [...wb.turns.children].filter((node) => !node.hidden);
    return { ...wb.turns.dataset, place: wb.place.textContent, label: wb.place.getAttribute('aria-label'),
      shown: shown.map((node) => node.id).join(), grey: shown.filter((node) => node.disabled).map((node) => node.id).join() };
  })()`);
  const ids = () => run("wb.pieces.map((piece) => piece.id).join()");
  /** The pieces on a page as its machine keeps them. */
  const kept = (number) => run(`elsewhere('GET', { page: ${number} }).then((answer) => answer.pieces.map((piece) => piece.id).join())`);
  const settled = () => until("!wb.queue.length && !wb.flushing && !wb.starting", "what was drawn taken");
  const turned = (number) => until(`wb.turns.dataset.page === '${number}' && wb.loaded === wb.cardId && !wb.reading && !wb.starting`, `page ${number}`);
  const click = (id) => run(`document.getElementById(${JSON.stringify(id)}).click(); true`);
  const turn = async (id, number) => { await click(id); await turned(number); };
  const point = (fx, fy) => run(`(() => { const box = wb.canvas.getBoundingClientRect(); return [Math.round(box.left + box.width * ${fx}), Math.round(box.top + box.height * ${fy})]; })()`);
  const draw = async (tool, from, to) => {
    await click(`wb-${tool}`);
    await dragFrom(await point(...from), await point(...to));
  };
  /** A box another App puts on a page, which brings that page to the front. */
  const theirs = (id, number) => run(`elsewhere('POST', { page: ${number}, ops: [{ op: 'put', piece: { id: '${id}', kind: 'box', by: 'you', color: '#e0352b', size: 3, x: 20, y: 260, w: 120, h: 60 } }] }).then(() => true)`);

  // One page: New and DELETE alone. DELETE is one change, so one Undo lays every piece down again in its place.
  await openBoard();
  const one = await controls();
  check("a board of one page shows New and DELETE, and no arrows", (await run("wb.clear.textContent")) === "DELETE" && one.shown === "wb-new,wb-clear" && one.grey === "" && `${one.page},${one.pages},${one.front}` === "1,1,1", JSON.stringify(one));
  const names = await run("[...wb.turns.children].map((node) => node.getAttribute('aria-label') + (node === wb.place ? '' : '/' + node.dataset.tip)).join(';') + ';' + wb.turns.getAttribute('role') + '/' + wb.turns.getAttribute('aria-label')");
  check("each control is named, with its tooltip", names === "Previous page/Previous page;Page 1 of 1;Next page/Next page;New page/New page;Delete everything on this page/Delete everything on this page;group/Pages", names);
  await draw("pen", [0.15, 0.7], [0.35, 0.65]);
  await draw("box", [0.55, 0.2], [0.75, 0.4]);
  await settled();
  const drawn = await ids();
  const cleared = await run("(document.getElementById('wb-clear').click(), { pieces: wb.pieces.length, steps: wb.undo.length })");
  await settled();
  const blank = await controls();
  check("DELETE empties the page at once, as one change", drawn.split(",").length === 3 && cleared.pieces === 0 && cleared.steps === 3 && (await kept(1)) === "", JSON.stringify({ drawn, ...cleared }));
  check("a blank page is there still, with New and DELETE grey", blank.pages === "1" && blank.grey === "wb-new,wb-clear", JSON.stringify(blank));
  await click("wb-undo");
  const restored = await ids();
  await settled();
  const whose = await run("elsewhere('GET', { page: 1 }).then(({ pieces: [first] }) => [first.kind, first.by, first.number].join())");
  check("one Undo brings every piece back, in the order it was in", restored === drawn && (await kept(1)) === drawn && whose === "picture,agent,1", JSON.stringify({ drawn, restored, whose }));

  // More pieces than a machine takes at once, cleared and brought back.
  await run("changeWb(Array.from({ length: 600 }, (_, index) => ({ op: 'put', piece: { id: 'many-' + index, kind: 'box', by: 'you', color: '#1d1d1f', size: 3, x: (index % 30) * 20, y: Math.floor(index / 30) * 20, w: 12, h: 12 } }))); true");
  await settled();
  const many = await ids();
  await run("window.wbAsked.length = 0; document.getElementById('wb-clear').click(); true");
  await settled();
  const runs = await run("window.wbAsked.filter(({ method }) => method === 'POST').map(({ body }) => body.ops.length).join()");
  const none = await kept(1);
  await click("wb-undo");
  await settled();
  check("603 pieces go in runs of at most 500, and one Undo brings them back in order", runs === "500,103" && none === "" && (await ids()) === many && (await kept(1)) === many, runs);
  await click("wb-undo");
  await settled();

  // Two pages: the count and the arrows, and a drawing, a view and an Undo for each.
  const starting = await run("(document.getElementById('wb-new').click(), document.getElementById('wb-new').disabled)");
  await turned(2);
  const two = await controls();
  check("New turns to a blank page in front, with the count and the arrows", starting && two.place === "2 / 2" && two.label === "Page 2 of 2" && `${two.page},${two.pages},${two.front}` === "2,2,2"
    && two.shown === "wb-previous,wb-page,wb-next,wb-new,wb-clear" && two.grey === "wb-next,wb-new,wb-clear" && (await ids()) === "", JSON.stringify(two));
  await draw("ellipse", [0.4, 0.4], [0.6, 0.6]);
  await settled();
  const second = await ids();
  const [x, y] = await point(0.5, 0.5);
  await cdp("Input.dispatchMouseEvent", { type: "mouseWheel", x, y, deltaX: 0, deltaY: 120 });
  await sleep(200);
  const view = await run("JSON.stringify(wb.view)");
  const back = await run("(document.getElementById('wb-previous').click(), { page: wb.turns.dataset.page, ids: wb.pieces.map((piece) => piece.id).join() })");
  check("turning back shows page 1 at once, as it was last seen", back.page === "1" && back.ids === drawn && second.split(",").length === 1, JSON.stringify({ ...back, drawn }));
  await turned(1);
  const looking = await controls();
  check("and only reads it: page 2 stays in front", looking.place === "1 / 2" && looking.front === "2" && looking.grey === "wb-previous", JSON.stringify(looking));
  // The strip along the window's top, with Minimize, Maximize and Close, takes every press that lands on it.
  const strip = await run(`(() => {
    const bottom = document.querySelector('.titlestrip').getBoundingClientRect().bottom;
    return { bottom, covered: ['wb-picker', 'wb-previous', 'wb-next', 'wb-new', 'wb-clear'].flatMap((id) => {
      const node = document.getElementById(id), box = node.getBoundingClientRect();
      const hit = document.elementFromPoint(box.left + box.width / 2, box.top + 2);
      return box.width && box.top >= bottom && node.contains(hit) ? [] : [{ id, top: box.top, hit: hit?.closest('[id]')?.id || hit?.className || null }];
    }) };
  })()`);
  check("every control in the heading is clear of the window's own buttons, to its top edge", strip.bottom > 0 && strip.covered.length === 0, JSON.stringify(strip));
  await shot("whiteboard-pages");
  await turn("wb-next", 2);
  check("page 2 is where it was left, with its own drawing", (await ids()) === second && (await run("JSON.stringify(wb.view)")) === view, view);
  await click("wb-undo");
  await settled();
  check("Undo on page 2 takes back what was drawn there, and nothing on page 1", (await ids()) === "" && (await run("document.getElementById('wb-undo').disabled")) === true && (await kept(1)) === drawn);
  await click("wb-redo");
  await settled();
  await turn("wb-previous", 1);
  await click("wb-clear");
  await settled();
  await turn("wb-next", 2);
  await turn("wb-previous", 1);
  const turnedAway = await ids();
  await click("wb-undo");
  await settled();
  check("DELETE can be undone after turning away and back", turnedAway === "" && (await ids()) === drawn && (await kept(1)) === drawn && (await kept(2)) === second);
  check("and what a person draws on comes to the front", (await controls()).front === "1");

  // Turned while a read of the page before is held back, which then answers with something new on it.
  await run("window.wbHold = 'GET'; true");
  await until("window.wbHeld.length > 0", "a read held back");
  await theirs("theirs-1", 1);
  await run("window.wbHold = null; document.getElementById('wb-next').click(); true");
  await turned(2);
  await run("window.letGo(); true");
  await sleep(300);
  check("a read the turn overtook is dropped", (await controls()).page === "2" && (await ids()) === second, await ids());
  await turn("wb-previous", 1);
  check("and what it had is there on its own page", (await ids()) === `${drawn},theirs-1`, await ids());

  // Turned while a stroke is still being saved: it reaches the page it was drawn on, which the App does not turn back to.
  const onOne = await ids();
  await turn("wb-next", 2);
  await run("window.wbHold = 'POST'; true");
  await draw("pen", [0.2, 0.75], [0.4, 0.7]);
  await until("window.wbHeld.length === 1", "the stroke on its way");
  const withStroke = await ids();
  await turn("wb-previous", 1);
  await run("window.letGo(); true");
  await settled();
  await run("readWhiteboard(false).then(() => true)");
  await sleep(300);
  const saved = await controls();
  check("a stroke still being saved ends on its own page, and the turn stands", saved.page === "1" && saved.front === "2" && (await ids()) === onOne && withStroke.split(",").length === 2 && (await kept(2)) === withStroke, JSON.stringify(saved));
  await turn("wb-next", 2);
  check("where it is when turned back to", (await ids()) === withStroke, await ids());
  // Words being written when the page is turned stay on the page they were written on.
  await run("openWbEditor(null, [40, 40]); true");
  await cdp("Input.insertText", { text: "Kept on page 2" });
  await turn("wb-previous", 1);
  await settled();
  const words = await run("elsewhere('GET', { page: 2 }).then(({ pieces }) => pieces.some((piece) => piece.text === 'Kept on page 2'))");
  check("words being written stay on the page they were written on", words === true && (await ids()) === onOne);

  // What goes with a message: an earlier page with nothing drawn on it, which comes to the front, and never a blank one.
  await openBoard();
  await turn("wb-new", 2);
  await turn("wb-previous", 1);
  const earlier = await run("({ ready: talk.bar.classList.contains('ready'), steps: wb.undo.length })");
  await run("talk.box.value = 'Is this still right?'; sendPresence(); true");
  await until("window.sentWith !== null && !presenceSending", "the message sent");
  const along = await run("window.sentWith.attachments?.length ?? 0");
  const fronted = await controls();
  check("Send from an earlier page takes it along, though nothing was drawn, and brings it to the front", earlier.ready && earlier.steps === 0 && along === 1 && fronted.page === "1" && fronted.front === "1", JSON.stringify({ ...earlier, along, ...fronted }));
  check("and it goes once", (await run("talk.bar.classList.contains('ready')")) === false);
  await until("wb.pieces.some((piece) => piece.by === 'agent' && piece.kind === 'text')", "the agent drawing back", 15000);
  check("the agent draws back on the page it was sent", (await controls()).page === "1");
  await turn("wb-new", 2);
  const ready = await run("talk.bar.classList.contains('ready')");
  await run("window.sentWith = null; talk.box.value = 'What comes next?'; sendPresence(); true");
  await until("window.sentWith !== null && !presenceSending", "the second message sent");
  check("New goes to the last page while that is blank, and a blank page is never sent", (await controls()).pages === "2" && !ready && (await run("window.sentWith.attachments ?? null")) === null);

  // A picture's number in the conversation, with the board open on another page and the picture out of view on its own.
  const card = await openBoard();
  await turn("wb-new", 2);
  await draw("pen", [0.2, 0.5], [0.5, 0.6]);
  await settled();
  await turn("wb-previous", 1);
  const outOfView = await run("(wb.view = { ...wb.view, x: wb.view.x + 5000 }, drawWhiteboard(), !inView(wb.pieces.find((piece) => piece.number === 1)))");
  await turn("wb-next", 2);
  const pressNumber = async () => {
    const tag = "[data-action=\"open-whiteboard\"][data-number=\"1\"]";
    await run(`openCard(${JSON.stringify(card)}); true`);
    await until(`state.detail?.card.id === ${JSON.stringify(card)} && Boolean(document.querySelector(${JSON.stringify(tag)}))`, "the picture's number in the conversation");
    await run(`document.querySelector(${JSON.stringify(tag)}).click(); true`);
  };
  await pressNumber();
  await until("state.view === 'whiteboard' && !state.openCard && wb.turns.dataset.page === '1' && Boolean(wb.selected)", "the page the picture is on");
  await sleep(300);
  const found = await run("(() => { const piece = wb.pieces.find((one) => one.number === 1); return { inView: inView(piece), selected: wb.selected === piece.id, front: wb.turns.dataset.front }; })()");
  check("a picture's number opens the page it is on, with the picture in view and selected", outOfView && found.inView && found.selected && found.front === "2", JSON.stringify({ outOfView, ...found }));
  await click("wb-clear");
  await settled();
  await pressNumber();
  await until("Boolean(document.getElementById('image-view'))", "the picture by itself");
  check("a picture that was cleared opens by itself", (await run("wb.pieces.length")) === 0);
  await run("closeSheet(); true");
  await until("!document.querySelector('.scrim')", "the picture closed");
  await click("wb-undo");
  await settled();

  // The front moved by another App: followed from the page that was in front, and from no other.
  await theirs("theirs-2", 2);
  await until("wb.turns.dataset.page === '2'", "the page in front followed");
  check("a page brought to the front elsewhere is followed", (await controls()).front === "2");
  await turned(2);
  await turn("wb-previous", 1);
  await run("elsewhere('POST', { new: true }).then(() => true)");
  await until("wb.turns.dataset.pages === '3'", "the page started elsewhere");
  await sleep(400);
  const stayed = await controls();
  check("but not by an App turned to another page", stayed.place === "1 / 3" && stayed.front === "3", JSON.stringify(stayed));
  await run("wb.next.focus(); true");
  await turn("wb-next", 2);
  check("an arrow keeps its focus as it turns", (await run("document.activeElement?.id ?? ''")) === "wb-next");
  await turn("wb-next", 3);
  await run("openWbEditor(null, [40, 40]); true");
  await theirs("theirs-3", 2);
  await until("wb.turns.dataset.front === '2'", "the front moved while writing");
  const writing = await run("({ page: wb.turns.dataset.page, writing: Boolean(wb.editor) })");
  await run("closeWbEditor(false); true");
  await until("wb.turns.dataset.page === '2'", "the page in front followed after writing");
  check("nor while words are being written, only after", writing.page === "3" && writing.writing, JSON.stringify(writing));
  const offline = await run(`(() => { const machine = state.machines.find((one) => one.id === state.cards.find((c) => c.id === wb.cardId).machine_id);
    const grey = () => [...wb.turns.querySelectorAll('button')].every((node) => node.disabled);
    machine.online = false; paintWhiteboardHead(whiteboardTarget()); const off = grey();
    machine.online = true; paintWhiteboardHead(whiteboardTarget()); return { off, on: grey() }; })()`);
  check("with its machine offline every control is grey", offline.off && !offline.on, JSON.stringify(offline));

  // A machine from before pages says nothing of them: DELETE alone, and nothing it is asked names a page.
  await openBoard(`(() => { const standIn = window.invokeStandIn; window.invokeStandIn = async (command, args) => {
    const answer = await standIn(command, args);
    if (command !== 'api' || !/\\/whiteboard(\\/snapshot)?$/.test(args?.path ?? '') || !answer) return answer;
    const { page, pages, front, ...before } = answer;
    return before; }; return true; })()`);
  const before = await controls();
  const whole = await ids();
  await click("wb-clear");
  await settled();
  const emptied = await ids();
  await click("wb-undo");
  await settled();
  const unnamed = await run("window.wbAsked.length > 0 && window.wbAsked.every(({ body }) => !body?.page && !body?.new)");
  check("a machine from before pages shows DELETE alone, which works, and is asked about none", before.shown === "wb-clear" && whole !== "" && emptied === "" && (await ids()) === whole && unnamed, JSON.stringify(before));

  // The narrowest phone: the heading is one line within the screen, and a long name gives way.
  await cdp("Emulation.setDeviceMetricsOverride", { width: 360, height: 740, deviceScaleFactor: 2, mobile: true });
  await cdp("Emulation.setTouchEmulationEnabled", { enabled: true, maxTouchPoints: 5 });
  try {
    await openBoard();
    await until("state.phone === true", "the phone layout");
    await turn("wb-new", 2);
    await run("changeWb([{ op: 'put', piece: { id: 'phone', kind: 'ellipse', by: 'you', color: '#0a6de6', size: 3, x: 200, y: 120, w: 240, h: 140 } }]); true");
    await settled();
    await turn("wb-previous", 1);
    const line = (name) => run(`(() => {
      const label = document.getElementById('wb-agent');
      if (${JSON.stringify(name)}) label.textContent = ${JSON.stringify(name)};
      const boxes = [document.getElementById('wb-picker'), ...[...wb.turns.children].filter((node) => !node.hidden)].map((node) => node.getBoundingClientRect());
      const middle = (box) => (box.top + box.bottom) / 2;
      const seen = {
        count: boxes.length,
        level: boxes.every((box) => Math.abs(middle(box) - middle(boxes[0])) <= 2),
        apart: boxes.every((box, index) => !index || box.left >= boxes[index - 1].right - 1),
        inside: boxes[0].left >= 0 && boxes.at(-1).right <= innerWidth && document.documentElement.scrollWidth <= innerWidth,
        height: Math.round(wb.head.getBoundingClientRect().height), name: label.clientWidth, cut: label.scrollWidth > label.clientWidth && getComputedStyle(label).textOverflow === 'ellipsis',
      };
      paintWhiteboardHead(whiteboardTarget());
      return seen;
    })()`);
    const own = await line(null), long = await line("Storefront checkout and delivery");
    const fits = (seen) => seen.count === 6 && seen.level && seen.apart && seen.inside && seen.height <= 48 && seen.name >= 24;
    check("at 360 px the heading is one line within the screen", fits(own), JSON.stringify(own));
    check("and a long name gives way with an ellipsis", fits(long) && long.cut, JSON.stringify(long));
    await sleep(300);
    await shot("whiteboard-pages-phone");
    const tools = { found: await misfits("#wb-tools"), tops: await run("[...new Set([...document.querySelectorAll('#wb-tools button')].map((button) => Math.round(button.getBoundingClientRect().top)))]") };
    check("at 360 px the tools take two rows, with Fit inside them", allFit(tools.found) && tools.tops.length === 2, JSON.stringify(tools));
    await shot("whiteboard-tools-360");
  } finally {
    await cdp("Emulation.setTouchEmulationEnabled", { enabled: false });
    await cdp("Emulation.clearDeviceMetricsOverride", {});
  }
};

/**
 * With the select tool a drag moves the board, also one that begins on a picture, by mouse and by finger, and a tap opens the
 * picture. Held, the picture is picked up: it moves with the circle drawn on it, and a corner resizes both. A rub with the
 * eraser takes the mark and leaves the picture.
 */
checks.whiteboard_moving = async () => {
  /** Opens the board of one of the demo's conversations, which has one picture on it, and answers its id. */
  const openBoard = async () => {
    await openDemo();
    const card = await run("state.cards.find((c) => c.title === 'Show delivery dates at checkout').id");
    await run(`selectProject(${JSON.stringify(card)}); navigate('whiteboard'); true`);
    await until(`state.view === 'whiteboard' && wb.loaded === ${JSON.stringify(card)} && Boolean(document.getElementById('wb-canvas'))`, "the whiteboard");
    await sleep(300);
    return card;
  };
  const settled = () => until("!wb.queue.length && !wb.flushing", "the change taken");
  /** The picture and the circle on it as they are, the view, and what is picked up. */
  const look = () => run(`(() => {
    const place = (piece) => piece && [piece.x, piece.y, piece.w, piece.h];
    const picture = wb.pieces.find((one) => one.number === 1);
    return { picture: place(picture), circle: place(wb.pieces.find((one) => one.kind === 'ellipse')), view: [wb.view.x, wb.view.y], scale: wb.view.scale,
      picked: Boolean(picture) && wb.canvas.dataset.picked === picture.id, steps: wb.undo.length };
  })()`);
  /** Where on screen a part of the picture is: from 0, its left or top, to 1. */
  const onPicture = (fx, fy) => run(`(() => {
    const { x, y, w, h: height } = wb.pieces.find((one) => one.number === 1), box = wb.canvas.getBoundingClientRect();
    return [box.left + (x + w * ${fx} - wb.view.x) * wb.view.scale, box.top + (y + height * ${fy} - wb.view.y) * wb.view.scale];
  })()`);
  const mouse = {
    down: ([x, y]) => cdp("Input.dispatchMouseEvent", { type: "mousePressed", x, y, button: "left", buttons: 1, clickCount: 1 }),
    move: ([x, y]) => cdp("Input.dispatchMouseEvent", { type: "mouseMoved", x, y, button: "left", buttons: 1 }),
    up: ([x, y]) => cdp("Input.dispatchMouseEvent", { type: "mouseReleased", x, y, button: "left", buttons: 0, clickCount: 1 }),
  };
  const finger = {
    down: ([x, y]) => cdp("Input.dispatchTouchEvent", { type: "touchStart", touchPoints: [{ x, y, id: 1 }] }),
    move: ([x, y]) => cdp("Input.dispatchTouchEvent", { type: "touchMove", touchPoints: [{ x, y, id: 1 }] }),
    up: () => cdp("Input.dispatchTouchEvent", { type: "touchEnd", touchPoints: [] }),
  };
  /** A press by the mouse or a finger that goes so many pixels and is let go there. With `hold` it is held still first. */
  const drag = async (hand, [x, y], [dx, dy], { hold = false } = {}) => {
    if (hand === mouse) await cdp("Input.dispatchMouseEvent", { type: "mouseMoved", x, y });
    await hand.down([x, y]);
    if (hold) await until("wb.active?.held", "the press held");
    for (let step = 1; step <= 12; step++) {
      await hand.move([x + (dx * step) / 12, y + (dy * step) / 12]);
      await sleep(16);
    }
    await hand.up([x + dx, y + dy]);
    await sleep(100);
  };
  const same = (one, other, room = 0.11) => one.length === other.length && one.every((value, index) => Math.abs(value - other[index]) <= room);
  /** Whether the board went as far as a press did, but for the pixels it takes to be a drag, and the picture stayed on it. */
  const boardWent = (before, after, [dx, dy]) => {
    const went = [(before.view[0] - after.view[0]) * before.scale, (before.view[1] - after.view[1]) * before.scale];
    return same(went, [dx, dy], 30) && same(before.picture, after.picture, 0) && !after.picked && after.steps === before.steps;
  };
  const opens = async (hand) => {
    const at = await onPicture(0.5, 0.5);
    await hand.down(at);
    await hand.up(at);
    await until("Boolean(document.getElementById('image-view'))", "the picture opened by a tap");
    await run("closeSheet(); true");
    await until("!document.querySelector('.scrim')", "the picture closed");
    await sleep(300);
  };
  const DRAG = [-120, 80];

  // The mouse: a drag that begins on the picture, a tap, and a drag right after its number opened the board.
  const card = await openBoard();
  let before = await look();
  await drag(mouse, await onPicture(0.5, 0.5), DRAG);
  let after = await look();
  check("a drag with the mouse that begins on a picture moves the board, and the picture stays on it", boardWent(before, after, DRAG), JSON.stringify({ before, after }));
  await opens(mouse);
  check("a tap on the picture still opens it", same((await look()).picture, before.picture, 0));
  const tag = "[data-action=\"open-whiteboard\"][data-number=\"1\"]";
  await run(`openCard(${JSON.stringify(card)}); true`);
  await until(`state.detail?.card.id === ${JSON.stringify(card)} && Boolean(document.querySelector(${JSON.stringify(tag)}))`, "the picture's number in the conversation");
  await run(`document.querySelector(${JSON.stringify(tag)}).click(); true`);
  await until("state.view === 'whiteboard' && !state.openCard && Boolean(wb.selected)", "the board from the picture's number");
  await sleep(400);
  before = await look();
  await drag(mouse, await onPicture(0.5, 0.5), DRAG);
  after = await look();
  check("so does a drag right after its number opened the board on it", boardWent(before, after, DRAG), JSON.stringify({ before, after }));

  // A circle on the picture. Held and dragged, both move, and a corner resizes both. One Undo each puts both back.
  await run("document.getElementById('wb-fit').click(); document.getElementById('wb-ellipse').click(); true");
  await dragFrom(await onPicture(0.55, 0.3), await onPicture(0.8, 0.7));
  await settled();
  await run("document.getElementById('wb-select').click(); true");
  const drawn = await look();
  await drag(mouse, await onPicture(0.2, 0.5), [80, 50], { hold: true });
  await settled();
  const moved = await look();
  const by = [moved.picture[0] - drawn.picture[0], moved.picture[1] - drawn.picture[1]];
  const along = [moved.circle[0] - drawn.circle[0], moved.circle[1] - drawn.circle[1]];
  check("held, then dragged, a picture moves with the circle drawn on it, as one change", moved.picked && moved.steps === drawn.steps + 1 && by[0] > 40 && by[1] > 20 && same(by, along)
    && same(moved.picture.slice(2), drawn.picture.slice(2), 0) && same(moved.circle.slice(2), drawn.circle.slice(2), 0) && same(moved.view, drawn.view, 0), JSON.stringify({ drawn, moved }));
  await shot("whiteboard-picked");
  // The lower right corner of its outline, which runs clear of its caption.
  const corner = await run(`(() => {
    const box = pieceBounds(pickedWb(), WB_OUTLINE / wb.view.scale), on = wb.canvas.getBoundingClientRect();
    return [on.left + (box.x + box.w - wb.view.x) * wb.view.scale, on.top + (box.y + box.h - wb.view.y) * wb.view.scale];
  })()`);
  await drag(mouse, corner, [-80, -50]);
  await settled();
  const sized = await look();
  const times = sized.picture[2] / moved.picture[2];
  const inside = ({ picture, circle }) => [(circle[0] - picture[0]) / picture[2], (circle[1] - picture[1]) / picture[3], circle[2] / picture[2], circle[3] / picture[3]];
  check("a corner scales both in proportion, and the corner across stays", times > 0.3 && times < 0.95 && sized.steps === moved.steps + 1 && same(sized.picture.slice(0, 2), moved.picture.slice(0, 2))
    && Math.abs(sized.picture[3] / moved.picture[3] - times) < 0.005 && same(inside(sized), inside(moved), 0.005), JSON.stringify({ moved, sized, times }));
  await shot("whiteboard-resized");
  await run("document.getElementById('wb-undo').click(); true");
  await settled();
  const unsized = await look();
  await run("document.getElementById('wb-undo').click(); true");
  await settled();
  const unmoved = await look();
  check("one Undo each puts both back", same(unsized.picture, moved.picture, 0) && same(unsized.circle, moved.circle, 0) && same(unmoved.picture, drawn.picture, 0) && same(unmoved.circle, drawn.circle, 0), JSON.stringify({ unsized, unmoved }));

  // The eraser, rubbed across the circle and the picture under it.
  await run("document.getElementById('wb-eraser').click(); true");
  await dragFrom(await onPicture(0.4, 0.5), await onPicture(0.9, 0.5));
  await settled();
  const rubbed = await look();
  check("a rub over a mark on a picture takes the mark and leaves the picture", !rubbed.circle && Boolean(rubbed.picture) && same(rubbed.picture, drawn.picture, 0), JSON.stringify(rubbed));

  // A finger, on a phone.
  await sizePhone(390, 844);
  await cdp("Emulation.setTouchEmulationEnabled", { enabled: true, maxTouchPoints: 5 });
  try {
    await openBoard();
    await until("state.phone === true", "the phone layout");
    before = await look();
    await drag(finger, await onPicture(0.5, 0.5), DRAG);
    after = await look();
    check("a finger's drag that begins on a picture moves the board too", boardWent(before, after, DRAG), JSON.stringify({ before, after }));
    await opens(finger);
    check("and a finger's tap opens the picture", same((await look()).picture, before.picture, 0));
    await drag(finger, await onPicture(0.5, 0.5), [40, 70], { hold: true });
    await settled();
    after = await look();
    check("held by a finger, it is picked up and moves", after.picked && after.picture[1] > before.picture[1] + 30, JSON.stringify({ before, after }));
    await shot("whiteboard-picked-phone");
  } finally {
    await cdp("Emulation.setTouchEmulationEnabled", { enabled: false });
    await cdp("Emulation.clearDeviceMetricsOverride", {});
  }
};

checks.history_timeline = async () => {
  // The wrapper captures its fixture when each request starts, including the first Home poll.
  const fixture = await cdp("Page.addScriptToEvaluateOnNewDocument", {
    source: FIXTURE + "\nwindow.fixture = { activity: () => [], sessions: () => [] };",
  });
  const click = (selector) => run(`document.querySelector(${JSON.stringify(selector)}).click(); true`);
  const summary = `(() => {
    const bar = document.querySelector(".history-summary");
    const list = document.querySelector(".history-page .group");
    const rect = bar.getBoundingClientRect();
    const divider = getComputedStyle(bar.lastElementChild);
    return bar.children.length === 2 && rect.height > 0 && rect.top >= 0 && rect.bottom < innerHeight
      && (!list || rect.bottom <= list.getBoundingClientRect().top)
      && divider.borderLeftWidth === "1px" && divider.borderLeftColor === historyColor("hairline")
      && bar.firstElementChild.textContent === workingCount() + "Working"
      && bar.lastElementChild.textContent === waitingCount() + "Need you";
  })()`;
  const inspect = async (label, cards, filtered = false) => {
    const facts = await run(`(() => {
      const page = document.querySelector(".history-page");
      const rows = [...page.querySelectorAll(".group > .list-row.with-project")];
      const expected = ${cards} ? historyTasks.filter(t => !${filtered} || t.project_id === state.historyProject)
        : state.cards.filter(c => c.stage === "history" || !c.room_id).sort((a,b) => b.updated_at - a.updated_at);
      // An open conversation says what it does or waits on, or at rest whether a terminal has it.
      const word = c => c.stage === "history" || waitingOn(c).length || IN_MOTION.includes(c.stage) ? stageWord(c) : openInTerminal(c) ? "Terminal" : "Open";
      const keys = rows.map(r => r.dataset.historyTask || r.dataset.historyId);
      const rect = node => node.getBoundingClientRect();
      return {
        theme: document.documentElement.dataset.theme,
        summary: ${summary},
        buttons: rows.every(r => r.matches("button:enabled") && r.tabIndex === 0),
        order: keys.length > 0 && keys.join() === expected.map(r => r.id).join() && (${cards} || closedRows.every(r => keys.includes(r.id))),
        width: page.scrollWidth <= page.clientWidth && document.documentElement.scrollWidth <= innerWidth,
        rail: page.querySelectorAll(".group").length === 1 && rows.every((r,i) => {
          const line = getComputedStyle(r,"::before"), dot = getComputedStyle(r,"::after");
          return line.width === "1px" && line.backgroundColor === historyColor("timeline-line")
            && line.top === (i ? "0px" : "23px") && (i === rows.length-1 ? line.height === "23px" : line.bottom === "0px")
            && dot.width === "9px" && dot.height === "9px" && dot.borderRadius === "50%"
            && dot.backgroundColor === historyColor(i ? "timeline-muted" : "timeline-marker")
            && parseFloat(line.left) === parseFloat(dot.left) + 4
            && Math.abs(rect(r.querySelector(".title")).top - rect(r).top + 10.5 - parseFloat(dot.top) - 4.5) < 1;
        }),
        status: rows.every((r,i) => {
          const failed = expected[i]?.outcome === "failed" && (${cards} || expected[i].stage === "history");
          const says = r.querySelector(".state-label").textContent;
          return (getComputedStyle(r).backgroundColor === historyColor("red-soft")) === failed
            && says === (${cards} ? expected[i]?.done_at ? "Done" : "Deleted" : word(expected[i]));
        }),
        readable: rows.every((r,i) => {
          const [title, project, status, time] = r.children;
          const item = expected[i];
          const full = new Date((item.done_at || item.archived_at || item.updated_at)*1000).toLocaleString();
          return rect(title).bottom <= rect(time).top && rect(project).right <= rect(status).left
            && rect(status).right <= rect(time).left && rect(time).right <= innerWidth && rect(time).width > 0
            && time.scrollWidth <= time.clientWidth && time.textContent && time.dataset.tip === full
            && time.getAttribute("aria-label") === full && title.scrollHeight <= title.clientHeight + 1;
        }),
      };
    })()`);
    check(label, label.includes(facts.theme) && Object.values(facts).every(Boolean), JSON.stringify(facts));
  };
  const end = async (label) => {
    await run('document.querySelector(".history-page").scrollTop = 100000; true');
    await until('!document.querySelector(".history-page.more-below")', "fade clears at the end");
    check(label + " last row reachable", await run(`(() => {
      const row = document.querySelector(".history-page .group > :last-child");
      row.focus({preventScroll:true});
      const box = row.getBoundingClientRect();
      const limit = state.phone ? document.querySelector("#dock-orb").getBoundingClientRect().top : innerHeight;
      return box.bottom <= limit && box.top >= 0 && document.activeElement === row
        && row.contains(document.elementFromPoint(box.left + 40, box.bottom - 8));
    })()`));
    await run('document.querySelector(".history-page").scrollTop = 0; true');
  };
  let saved;
  try {
    await cdp("Page.navigate", { url: page });
    await until("document.readyState === 'complete' && typeof appearance !== 'undefined'", "appearance before History");
    saved = await run("({theme:appearance.current, stored:localStorage.getItem('unimatrix.appearance')})");
    for (const phone of [false, true]) for (const theme of ["light", "dark"]) {
      await sizeWindow(phone ? 320 : 1280, phone ? 720 : 840);
      await openDemo();
      const label = (phone ? "phone-" : "desktop-") + theme;
      await run(`(() => {
        appearance.set("${theme}");
        window.historyColor = token => {
          const probe = document.createElement("span");
          probe.style.backgroundColor = "var(--" + token + ")";
          document.body.append(probe);
          const color = getComputedStyle(probe).backgroundColor;
          probe.remove();
          return color;
        };
        const at = Math.floor(Date.now()/1000);
        const base = state.cards.find(c => c.stage === "history");
        const active = structuredClone(state.cards.filter(c => c.stage !== "history"));
        const other = state.projects.find(p => p.id !== base.project_id);
        const titles = ["Verify checkout on mobile", "Director", "Review delivery dates", "Keep delivery preferences across devices and restore saved addresses after signing back in"];
        window.closedRows = Array.from({length:18}, (_, i) => ({
          ...base, id: i ? "closed-" + i : base.id, title: titles[i] || "Review order " + i,
          name: i === 1 ? null : "Robin", role: i === 1 ? "director" : null,
          outcome: i === 0 ? "failed" : i === 2 ? "cancelled" : "done", updated_at: at - (i === 3 ? 2 : i)*180,
        }));
        window.historyTasks = closedRows.map((c,i) => ({
          id:"past-" + i, title:i === 1 ? "Update delivery dates" : c.title, notes:[], brief:"",
          project_id:i % 2 ? other.id : base.project_id, updated_at:at + i,
          lane:i === 2 ? "ideas" : "done", done_at:i === 2 ? null : at - i*240,
          archived_at:i === 1 ? null : i === 2 ? at - 480 : at,
          card_id:i === 0 ? base.id : null, harness:"codex",
        }));
        window.historyLive = true;
        window.historyEmpty = false;
        window.fixture = {
          cards: () => historyEmpty ? [] : [...closedRows.slice(2), ...closedRows.slice(0,2), ...(historyLive ? active : [])],
          card: detail => ({...detail, card:closedRows[0]}),
          projects: items => items.map(p => ({...p,busy:false})), activity: () => [], sessions: () => [],
          history: () => historyEmpty ? [] : [...historyTasks].reverse(),
        };
        state.activity = [];
        return loadAll();
      })()`);
      if (phone) {
        await click("#nav-more");
        await until('!!document.querySelector("#more-list #nav-history")', "History under More");
        await sleep(400);
      }
      await click(phone ? "#more-list #nav-history" : "#sidebar #nav-history");
      await until('!!document.querySelector(".history-page.more-below") && !document.querySelector(".scrim")', "scrollable History");
      await sleep(400);
      await inspect("conversations " + label, false);
      check(label + " live and archived identities", await run(`workingCount() > 0 && waitingCount() > 0 &&
        document.querySelector('[data-history-id="closed-1"]').children[1].textContent === targetOf(closedRows[1]).projectName &&
        document.querySelector(".history-failed .title").textContent.includes("Robin")`));
      await shot("history-conversations-" + label);
      check(label + " long title wraps", await run(`document.querySelector('[data-history-id="closed-3"] .title').offsetHeight > 21 || !state.phone`));
      await end("conversations " + label);
      await run('document.querySelector(".history-failed").focus(); true');
      await press("Enter");
      await until('state.openCard === closedRows[0].id && !!document.querySelector(".card-view")', "closed conversation");
      await run("closeCard(); true");
      await until('!!document.querySelector(".history-controls")', "return to History");
      await click('.history-controls [data-value="cards"]');
      await until('document.querySelectorAll("#card-history .history-task-row").length === 18', "all cards");
      await sleep(400);
      await inspect("cards " + label, true);
      await shot("history-cards-" + label);
      await end("cards " + label);
      await run('document.querySelector("[data-history-task]").focus(); true');
      await press("Enter");
      await until('!!document.querySelector("#task-restore") && !!document.querySelector("#task-open") && !!document.querySelector("#task-purge")', "archived task actions");
      await run("closeSheet(); true");
      await until('!document.querySelector(".scrim")', "return to Cards");
      for (const filter of [true, false]) {
        await click("#history-project");
        await run(`[...document.querySelectorAll(".menu .menu-item")].find(el => el.textContent === (${filter} ?
          projectLabel(state.projects.find(p => p.id === historyTasks[1].project_id)) : "All projects")).click(); true`);
        await until(`state.historyProject === (${filter} ? historyTasks[1].project_id : "all")`, "project choice");
        await inspect("project " + filter + " " + label, true, filter);
        if (filter) {
          await run(`document.querySelector('[data-history-task="past-5"]').focus({ preventScroll: true });
            document.querySelector(".history-page").scrollTop = 60;
            window.historyOffset = document.querySelector(".history-page").scrollTop;
            window.historyLive = false;
            state.activity = [];
            loadAll()`);
          const zero = await run(`(() => {
            const page = document.querySelector(".history-page");
            const bar = page.querySelector(".history-summary");
            return {
              working: workingCount(), waiting: waitingCount(), activity: state.activity.length,
              focused: document.activeElement.dataset.historyTask ?? null, activeId: document.activeElement.id,
              tab: state.historyTab, project: state.historyProject, expectedProject: historyTasks[1].project_id,
              before: historyOffset, after: page.scrollTop, maxScroll: page.scrollHeight - page.clientHeight,
              summary: ${summary}, displayed: bar.innerText, bounds: bar.getBoundingClientRect().toJSON(),
              viewport: [innerWidth, innerHeight], theme: appearance.current,
            };
          })()`);
          check(label + " zero counts keep focus, selection and scroll",
            zero.working === 0 && zero.waiting === 0 && zero.focused === "past-5"
            && zero.tab === "cards" && zero.project === zero.expectedProject
            && zero.before === 60 && zero.after === zero.before && zero.summary, JSON.stringify(zero));
          await run("window.historyLive = true; loadAll()");
          await run('document.querySelector(".history-page").scrollTop = 0; true');
        }
      }
      await run("window.historyEmpty = true; loadTaskHistory(true)");
      await until('!!document.querySelector("#no-card-history")', "empty cards");
      await click('.history-controls [data-value="conversations"]');
      await run("loadAll()");
      await until('!!document.querySelector("#no-history")', "empty conversations");
      check(label + " empty lists keep counts without fade", await run(`${summary} && !document.querySelector(".history-page.more-below")`));
      await run("window.fixture = null; loadAll()");
      await run('navigate("files"); true');
      await until('!!document.querySelector(".list-row.file-row")', "files rows");
      check(label + " normal files", await run(`!document.querySelector(".history-page") &&
        getComputedStyle(document.querySelector(".list-row.file-row"),"::after").content === "none"`));
    }
  } finally {
    await run(`window.fixture = null;
      for (const key of ["historyColor", "historyOffset", "historyLive", "historyEmpty", "closedRows", "historyTasks"]) delete window[key];
      appearance.set("${saved?.theme ?? "light"}");
      if (${saved?.stored == null}) localStorage.removeItem("unimatrix.appearance");
      else localStorage.setItem("unimatrix.appearance", ${JSON.stringify(saved?.stored ?? null)}); true`).catch(() => {});
    await cdp("Page.removeScriptToEvaluateOnNewDocument", { identifier: fixture.result.identifier });
    await cdp("Emulation.clearDeviceMetricsOverride");
  }
};

checks.card_history = async () => {
  await openDemo();
  await run("navigate('board'); true");
  await until("Boolean(document.getElementById('clean-done'))", "the demo board");
  // Archive a Done card via Clean up Done and an Idea card via Delete.
  const doneTitle = await run("board.tasks.find((t) => t.lane === 'done')?.title");
  const ideaTitle = await run("board.tasks.find((t) => t.lane === 'ideas')?.title");
  check("demo board starts with Done and Ideas cards", Boolean(doneTitle && ideaTitle), JSON.stringify({ doneTitle, ideaTitle }));

  await run("document.getElementById('clean-done').click(); true");
  await until("Boolean(document.getElementById('confirm-clean-done'))", "clean done confirmation");
  await run("document.getElementById('confirm-clean-done').click(); true");
  await until("board.tasks.every((t) => t.lane !== 'done')", "done column cleared");

  await run(`document.querySelector('.task[data-lane="ideas"]').click(); true`);
  await until("Boolean(document.getElementById('task-delete'))", "idea sheet");
  await run("document.getElementById('task-delete').click(); true");
  await until("Boolean(document.getElementById('confirm-delete-task'))", "delete idea confirmation");
  await run("document.getElementById('confirm-delete-task').click(); true");
  await until(`!board.tasks.some((t) => t.title === ${JSON.stringify(ideaTitle)})`, "idea archived");

  // Switch to History -> Cards and confirm both appear with Done and Deleted labels.
  await run("navigate('history'); true");
  await until("Boolean(document.querySelector('.history-controls .segmented'))", "History segmented switch");
  await run("document.querySelectorAll('.history-controls .segmented button')[1].click(); true");
  await until("Boolean(document.getElementById('card-history'))", "card history list");
  const rows = await run("[...document.querySelectorAll('[data-history-task]')].map((el) => ({ title: el.dataset.title, status: el.dataset.status }))");
  check("History -> Cards shows archived Done and Deleted cards",
    rows.some((r) => r.title === doneTitle && r.status === "done") && rows.some((r) => r.title === ideaTitle && r.status === "deleted"),
    JSON.stringify(rows));
  await shot("history-cards");

  // Open the archived Done card: it shows Restore, Open, and Delete permanently.
  await run(`document.querySelector('[data-history-task][data-title=' + JSON.stringify(${JSON.stringify(doneTitle)}) + ']').click(); true`);
  await until("Boolean(document.getElementById('task-restore'))", "archived card sheet");
  const archivedSheet = await run("({ restore: Boolean(document.getElementById('task-restore')), open: Boolean(document.getElementById('task-open')), purge: Boolean(document.getElementById('task-purge')) })");
  check("archived Done card sheet has Restore, Open, and Delete permanently", archivedSheet.restore && archivedSheet.open && archivedSheet.purge, JSON.stringify(archivedSheet));

  // Restore the archived Done card back to Done.
  await run("document.getElementById('task-restore').click(); true");
  await until("!document.querySelector('.scrim')", "sheet closed after restore");
  await run("navigate('board'); true");
  await until(`board.tasks.some((t) => t.title === ${JSON.stringify(doneTitle)} && t.lane === 'done')`, "restored card back on board");
  check("restored card reappears in Done on the board", true);

  // Permanently delete the archived Idea card from History -> Cards.
  await run("navigate('history'); true");
  await until("Boolean(document.getElementById('card-history'))", "card history list again");
  await run(`document.querySelector('[data-history-task][data-title=' + JSON.stringify(${JSON.stringify(ideaTitle)}) + ']').click(); true`);
  await until("Boolean(document.getElementById('task-purge'))", "archived idea sheet");
  await run("document.getElementById('task-purge').click(); true");
  await until("Boolean(document.getElementById('confirm-purge-task'))", "permanent delete confirmation");
  await run("document.getElementById('confirm-purge-task').click(); true");
  await until(`!document.querySelector('[data-history-task][data-title=' + JSON.stringify(${JSON.stringify(ideaTitle)}) + ']')`, "purged card removed from history");
  check("Delete permanently removes the card from History", true);
};

/**
 * A conversation's bar at every width it takes, in the panel beside Home and as the page: nothing in it lies on
 * anything else or past its edge, the agent's name keeps its room and the title shows, its board card's where it has one. Where it is too
 * narrow for one line, what to do goes up beside the way back, as on a phone, and whom it talks to has the line under
 * them, in the same place whatever there is to do.
 */
checks.head = async () => {
  await openDemo();
  const idle = await run("state.cards.find((one) => one.stage === 'your_turn' && !one.ask && !one.room_id && !one.role)?.id ?? null");
  const working = await run("state.cards.find((one) => one.stage === 'running' && !one.ask && !one.room_id && !one.role)?.id ?? null");
  const measure = `(() => {
    const bar = document.querySelector('.detail-head');
    const box = bar.getBoundingClientRect();
    const pieces = [...bar.querySelectorAll(':scope > *, .head-place > *')].filter((node) => !node.classList.contains('head-place') && node.getClientRects().length)
      .map((node) => ({ id: node.id || node.className, rect: node.getBoundingClientRect(), clipped: node.scrollWidth > node.clientWidth + 1 && !node.matches('h1, .back, .mini-orb') }));
    const overlaps = [];
    for (const [index, one] of pieces.entries()) for (const other of pieces.slice(index + 1)) {
      const [a, b] = [one.rect, other.rect];
      if (a.left < b.right - 0.5 && b.left < a.right - 0.5 && a.top < b.bottom - 0.5 && b.top < a.bottom - 0.5) overlaps.push(one.id + ' on ' + other.id);
    }
    // An ellipsis keeps the whole text laid out, so the name is whole when its text is no wider than its box.
    const name = document.getElementById('card-place');
    const text = document.createRange();
    text.selectNodeContents(name);
    const [said, shown, place] = [text.getBoundingClientRect().width, name.getBoundingClientRect().width, bar.querySelector('.head-place').getBoundingClientRect().width];
    const tops = (selector) => [...bar.querySelectorAll(selector)].map((node) => Math.round(node.getBoundingClientRect().top));
    const title = document.querySelector('#board-link .truncate') ?? document.querySelector('#conversations .truncate');
    return {
      width: Math.round(box.width), panel: Boolean(document.getElementById('panel')), name: name.textContent, back: document.getElementById('back').textContent,
      overlaps, outside: pieces.filter(({ rect }) => rect.left < box.left - 0.5 || rect.right > box.right + 0.5).map(({ id }) => id),
      clipped: pieces.filter(({ clipped }) => clipped).map(({ id }) => id),
      nameWhole: said <= shown + 0.5,
      // A name too long for its line is cut where the rest needs the room, and never under half of it.
      nameKept: shown >= Math.min(said, place / 2) - 1,
      nameTop: Math.round(name.getBoundingClientRect().top),
      title: title ? Math.round(title.getBoundingClientRect().width) : null,
      actionsBesideBack: Math.max(...tops(':scope > .btn')) < Math.min(...tops('.head-place > *')),
      backAlone: !bar.querySelector(':scope > .btn') && tops(':scope > .back')[0] < Math.min(...tops('.head-place > *')),
      rows: new Set(pieces.map(({ rect }) => Math.round(rect.top + rect.height / 2))).size,
    };
  })()`;
  const open = async (id, ready) => {
    await run(`openCard(${JSON.stringify(id)})`);
    await until(`state.detail?.card.id === ${JSON.stringify(id)} && ${ready}`, "the conversation");
    await sleep(400);
    return run(measure);
  };
  const sound = (bar) => !bar.overlaps.length && !bar.outside.length && !bar.clipped.length;
  const ONE_LINE = 1000;
  const IDLE = "['open-terminal', 'board-link', 'whiteboard-link'].every((one) => document.getElementById(one))";
  // The panel from its narrowest to its widest, then the page in windows too narrow for the panel.
  for (const [width, panel] of [[1280, true], [1400, true], [1800, true], [1260, false], [1100, false], [900, false]]) {
    await run("closeCard(); true");
    await cdp("Emulation.setDeviceMetricsOverride", { width, height: 820, deviceScaleFactor: 1, mobile: false });
    try {
      await sleep(300);
      const bar = await open(idle, IDLE);
      const where = `${panel ? "beside Home" : "as the page"} in a ${width} px window (${bar.width} px bar)`;
      check(`${where}: it is ${panel ? "in the panel" : "the page"}`, bar.panel === panel, JSON.stringify(bar));
      check(`${where}: nothing in the bar lies on anything else, runs past its edge or out of its own box, the name is whole and the title shows`,
        sound(bar) && bar.nameWhole && bar.title >= 60, JSON.stringify(bar));
      check(`${where}: ${bar.width >= ONE_LINE ? "it is one line" : "what to do is beside the way back, above whom it talks to"}`,
        bar.width >= ONE_LINE ? bar.rows === 1 : bar.actionsBesideBack && bar.rows === 2, JSON.stringify(bar));
      await shot(`head-${width}`);
      if (width === 1280) {
        // An agent at work has Stop where the others were, and its name is where theirs was.
        await run("closeCard(); true");
        const busy = await open(working, "Boolean(document.getElementById('stop'))");
        check("beside Home, a working agent's bar keeps its name where an idle one's is, under Stop",
          busy.panel && sound(busy) && busy.nameWhole && busy.actionsBesideBack && busy.nameTop === bar.nameTop, JSON.stringify(busy));
      }
      if (width === 1800) {
        // A new agent has nothing to do yet: the way back is on its line alone, and the name where the others' is.
        await run("closeCard(); true");
        await run("openFresh(state.projects.find((project) => project.id === state.cards.find((one) => one.id === " + JSON.stringify(idle) + ").project_id)); true");
        await until("state.openCard && isFresh(state.openCard) && Boolean(document.querySelector('#panel .detail-head #card-place'))", "a new agent's conversation");
        await sleep(400);
        const fresh = await run(measure);
        check("beside Home, a new agent's bar with nothing to do has the way back alone above its name, where the others have theirs",
          fresh.panel && sound(fresh) && fresh.nameWhole && fresh.backAlone && fresh.nameTop === bar.nameTop, JSON.stringify(fresh));
        await shot("head-fresh");
      }
    } finally {
      await cdp("Emulation.clearDeviceMetricsOverride", {});
    }
  }

  // The longest it gets, where it is tightest: a name of 40 letters and its card In progress, in the narrowest panel,
  // and as the page, back to Whiteboard, just narrower than one line takes and just wide enough for it.
  const longest = `(() => {
    state.detail.card = { ...state.detail.card, name: 'Checkout, payments and refunds agent #12' };
    state.detail.tasks = state.detail.tasks.map((task) => ({ ...task, lane: 'in_progress', archived_at: null }));
    hosts.headKey = null;
    paintDetail();
    return ${measure};
  })()`;
  for (const [width, view] of [[1272, "home"], [1231, "whiteboard"], [1232, "whiteboard"]]) {
    await run("closeCard(); true");
    await cdp("Emulation.setDeviceMetricsOverride", { width, height: 820, deviceScaleFactor: 1, mobile: false });
    try {
      await sleep(300);
      await run(`navigate(${JSON.stringify(view)}); true`);
      await sleep(300);
      await open(idle, IDLE);
      const bar = await run(longest);
      check(`the longest bar ${bar.panel ? "beside Home" : `as the page back to ${bar.back}`} in a ${width} px window (${bar.width} px bar): nothing lies on anything else or past its edge, the name keeps half its line and the title shows`,
        sound(bar) && bar.name.length === 40 && bar.nameKept && bar.title >= 40 && (view === "home") === bar.panel, JSON.stringify(bar));
      await shot(`head-longest-${width}`);
    } finally {
      await cdp("Emulation.clearDeviceMetricsOverride", {});
    }
  }
  await run("closeCard(); navigate('home'); true");
};

/**
 * When each message came stands on it, beside who wrote it: the time today, Yesterday and the time, the weekday within
 * the week, the date before that. The whole date and time is the tooltip of that time and of nothing else, so the words
 * have none. Messages read in together from a session that began in a terminal show no time, and neither does one still
 * on its way. The demo's conversation from yesterday says so at every hour of the day.
 */
checks.times = async () => {
  await openDemo();
  const id = await run("state.cards.find((one) => one.stage === 'your_turn' && !one.ask && !one.room_id && !one.role)?.id ?? null");
  await run(`openCard(${JSON.stringify(id)})`);
  await until(`state.detail?.card.id === ${JSON.stringify(id)} && Boolean(document.getElementById('message'))`, "a conversation");
  await sleep(300);
  // What a message on screen says of when it came, with its tooltips as they are shown and as they are read out.
  const read = `(node) => {
    const tips = (one) => one ? [one.dataset.tip ?? null, one.getAttribute('aria-description')] : null;
    return { at: node.dataset.at === undefined ? null : Number(node.dataset.at), tips: tips(node), body: tips(node.querySelector('.body')),
      times: [...node.querySelectorAll('time.message-at')].map((time) => ({ at: Number(time.dataset.at), text: time.textContent, iso: time.dateTime, tips: tips(time), seen: time.getClientRects().length > 0 })) };
  }`;
  // Where a message's time is: beside the name on one line, and over the words.
  const place = `(node) => {
    const box = (selector) => { const found = node.querySelector(selector); if (!found) return null; const { left, right, top, bottom, width } = found.getBoundingClientRect(); return { left, right, top, bottom, width }; };
    const [head, who, time, body] = ['.message-head', '.message-head > .who', '.message-head > .message-at', '.body'].map(box);
    return { head, who, time, body, beside: Boolean(who && time) && time.left - who.right >= 7 && time.left - who.right <= 9 && time.top < who.bottom && who.top < time.bottom,
      over: Boolean(time && body) && time.bottom <= body.top + 1, within: Boolean(time) && time.left >= 0 && time.right <= innerWidth };
  }`;
  const OLD = "'.time-line, .message-time, #newest-time'";
  // Messages days, hours and minutes apart, painted as the conversation shows them.
  const paint = `(messages) => {
    state.detail.messages = messages.map(([role, text, created_at], index) => ({ id: 'timed-' + index, role, text, created_at, queued: false }));
    paintDetail();
    const nodes = [...document.getElementById('messages').children].filter((node) => !node.matches('.message.live'));
    return { shown: nodes.map(${read}), places: nodes.map(${place}), old: document.querySelectorAll(${OLD}).length, others: nodes.filter((node) => !node.matches('.message')).length };
  }`;
  const painted = await run(`(() => {
    const today = new Date();
    const at = (days, hour, minute) => Math.floor(new Date(today.getFullYear(), today.getMonth(), today.getDate() - days, hour, minute).getTime() / 1000);
    const said = [
      ['reply', 'The cart takes any coupon.', at(12, 16, 20)],
      ['project_agent', 'It never checks the amount.', at(12, 16, 21)],
      ['reply', 'Go.', at(3, 9, 30)],
      ['project_agent', 'On it.', at(3, 9, 32)],
      ['reply', 'Any news?' + TRANSCRIBED_NOTE, at(1, 18, 5)],
      ['project_agent', 'The tests pass.', at(1, 18, 14)],
      ['said', 'The tests pass.', at(1, 18, 24)],
      ['note', 'Its folder is free again.', at(1, 18, 25)],
      ['reply', 'Ship it.', at(0, 9, 41)],
      ['project_agent', 'Done: it is on dev.', at(0, 9, 42)],
    ];
    const day = (when, options) => new Date(when * 1000).toLocaleDateString([], options);
    return { ...(${paint})(said), said: said.map(([, , when]) => when), labels: said.map(([, , when]) => saidAt(when)), full: said.map(([, , when]) => fullTime(when)),
      date: day(said[0][2], { day: 'numeric', month: 'short' }), weekday: day(said[2][2], { weekday: 'long' }) };
  })()`);
  const { shown, places, said, labels, full } = painted;
  check("every message shows its own time once, as it came, and carries it in data-at",
    shown.length === said.length && shown.every(({ at, times }, index) => at === said[index] && times.length === 1 && times[0].seen && times[0].at === said[index]
      && times[0].text === labels[index] && Date.parse(times[0].iso) === said[index] * 1000), JSON.stringify(shown));
  const alone = (label) => /\d/.test(label) && !/[a-z]{3}/i.test(label.replace(/[AP]M/i, ""));
  const texts = shown.map(({ times }) => times[0]?.text ?? "");
  check("it reads as a phone's messages app: the date before the week, the weekday within it, Yesterday, then the time alone today",
    texts.slice(0, 2).every((text) => text.startsWith(painted.date)) && texts.slice(2, 4).every((text) => text.startsWith(`${painted.weekday} `))
      && texts.slice(4, 8).every((text) => text.startsWith("Yesterday ") && alone(text.slice("Yesterday ".length))) && texts.slice(8).every(alone), JSON.stringify(texts));
  const same = (tips, expected) => tips !== null && tips[0] === expected && tips[1] === expected;
  check("no message and no words have a date or a time for a tooltip: they keep only what they said before",
    shown.every(({ tips }, index) => same(tips, index === 4 ? "Transcribed from speech" : null))
      && shown.every(({ body }, index) => same(body, { 6: "Said aloud", 7: "Noted by its machine" }[index] ?? null)), JSON.stringify(shown.map(({ tips, body }) => [tips, body])));
  check("the whole date and time is the tooltip of the time itself", shown.every(({ times }, index) => same(times[0].tips, full[index])), JSON.stringify(shown.map(({ times }) => times)));
  check("there are no time lines between the messages and no time under the newest", painted.old === 0 && painted.others === 0, JSON.stringify(painted));
  const own = [0, 2, 4, 8];
  check("an agent's time is beside its name, over its words", places.every((one, index) => own.includes(index) || (one.beside && one.over && one.within)), JSON.stringify(places));
  check("the user's own has the time alone, over the right end of its bubble",
    own.every((index) => !places[index].who && places[index].over && Math.abs(places[index].body.right - places[index].time.right - 4) <= 1), JSON.stringify(own.map((index) => places[index])));
  check("a bubble of one word is no wider for the time over it", places[2].body.width < places[2].time.width, JSON.stringify(places[2]));
  await shot("times-desktop");

  // The day decides what a time reads as, not how many hours ago it was.
  const turns = await run(`(() => {
    const on = (day, hour, minute) => new Date(2026, 2, day, hour, minute);
    const read = (when, now) => saidAt(when.getTime() / 1000, now);
    const weekday = on(13, 12, 0).toLocaleDateString([], { weekday: 'long' });
    return { today: read(on(20, 0, 1), on(20, 23, 59)), night: read(on(19, 23, 59), on(20, 0, 1)), far: read(on(19, 0, 1), on(20, 23, 59)), before: read(on(18, 23, 59), on(20, 0, 1)),
      six: read(on(14, 12, 0), on(20, 0, 1)), seven: read(on(13, 12, 0), on(20, 23, 59)), weekday };
  })()`);
  check("the day turns at midnight: Yesterday is the day before, the weekday goes back six days, and a week ago is a date",
    alone(turns.today) && turns.night.startsWith("Yesterday ") && turns.far.startsWith("Yesterday ") && !turns.before.startsWith("Yesterday ")
      && !alone(turns.six) && !turns.six.startsWith("Yesterday ") && !turns.seven.startsWith(turns.weekday) && !alone(turns.seven), JSON.stringify(turns));

  // A newer message has its own time at once, and the one before it keeps its.
  const newer = await run(`(() => {
    const before = state.detail.messages.map((message) => [message.role, message.text, message.created_at]);
    const now = Math.floor(Date.now() / 1000);
    return { ...(${paint})([...before, ['reply', 'Thanks.', now]]), now, label: saidAt(now) };
  })()`);
  check("a newer message has its own time at once, and every other keeps its own",
    newer.shown.every(({ times }) => times.length === 1) && newer.shown.at(-1).at === newer.now && newer.shown.at(-1).times[0].at === newer.now
      && newer.shown.at(-1).times[0].text === newer.label && newer.old === 0, JSON.stringify(newer.shown));
  const sending = await run(`(${read})(sendingView({ text: 'On its way', pictures: [] }, state.detail.card)[0])`);
  check("a message still on its way shows no time and carries none", sending.at === null && sending.times.length === 0 && same(sending.tips, null), JSON.stringify(sending));

  // Read in together from a session begun in a terminal, every message carries the same second: none shows a time.
  const together = await run(`(() => {
    const at = Math.floor(Date.now() / 1000) - 7200;
    return { ...(${paint})([['reply', 'Fix the build.', at], ['project_agent', 'Fixed.', at], ['reply', 'And the tests?', at], ['project_agent', 'Green.', at]]), at };
  })()`);
  check("messages read in together from a session show no time, have no tooltip of one, and still carry data-at",
    together.shown.length === 4 && together.shown.every(({ at, times, tips, body }) => at === together.at && times.length === 0 && same(tips, null) && same(body, null)) && together.old === 0,
    JSON.stringify(together));

  // An image's tag ends with its time in each of its forms, and keeps its own tooltip.
  const images = await run(`(() => {
    const image = (index, about) => ({ role: 'image', text: JSON.stringify({ id: 'shown-' + index, name: 'cart.png', caption: 'The cart', ...about }), created_at: 1760000000 + index * 60, queued: false });
    const numbered = [image(0, { number: 1 }), image(1, { number: 2 }), image(2, { whiteboard: true })];
    const views = [...timedMessages(numbered, { ...state.detail.card, whiteboard: true }), ...timedMessages([image(3, {})], { ...state.detail.card, whiteboard: false })];
    return views.map((node) => ({ ...(${read})(node), tag: node.querySelector('.image-tag').dataset.tip ?? null, last: node.querySelector('.image-tag').lastElementChild.matches('time.message-at') }));
  })()`);
  check("an image's tag ends with its time, on the whiteboard or off it, and keeps its own tooltip",
    images.every(({ at, times, tips, last }, index) => at === 1760000000 + index * 60 && times.length === 1 && times[0].at === at && last && same(tips, null))
      && images.map(({ tag }) => tag).join("|") === "On the whiteboard|On the whiteboard|The whiteboard as it went with this message|The cart", JSON.stringify(images));
  await run("closeCard(); true");

  // The demo's own plan line and picture, in their conversations.
  const demo = async (title, ready) => {
    const open = await run(`state.cards.find((one) => one.title === ${JSON.stringify(title)})?.id ?? null`);
    await run(`openCard(${JSON.stringify(open)})`);
    await until(`state.detail?.card.id === ${JSON.stringify(open)} && Boolean(document.querySelector(${JSON.stringify(`#messages ${ready}`)}))`, `the conversation ${title}`);
    await sleep(400);
  };
  const tail = (selector, words) => run(`(() => {
    const line = document.querySelector(${JSON.stringify(`#messages ${selector}`)});
    const [box, text, time] = [line, line.querySelector(${JSON.stringify(words)}), line.querySelector('.message-at')].map((node) => node?.getBoundingClientRect());
    return { each: [...document.querySelectorAll('#messages > .message[data-at]')].every((node) => node.querySelectorAll('.message-at').length === 1),
      text: text?.width ?? 0, apart: Boolean(time) && text.right <= time.left, within: Boolean(time) && time.right <= box.right && time.top >= box.top && time.bottom <= box.bottom };
  })()`);
  await demo("Show delivery dates at checkout", ".image-tag");
  const picture = await tail(".image-tag", ".image-name");
  check("a picture's time is after its name, inside its tag", picture.each && picture.text > 0 && picture.apart && picture.within, JSON.stringify(picture));
  await shot("times-image");
  await run("closeCard(); true");
  await demo("Clearer message when a coupon has expired", ".plan-line");
  const plan = await tail(".plan-line", ".plan-line-text");
  check("a plan line's time is at its end, after its words", plan.each && plan.text > 0 && plan.apart && plan.within, JSON.stringify(plan));
  await shot("times-plan");
  check("the words of a message have nothing to show on hover", await run("[...document.querySelectorAll('#messages > .message .body')].every((body) => !body.closest('[data-tip], [data-whole]'))"));
  await run("document.querySelector('#messages .message-at').dispatchEvent(new MouseEvent('mouseover', { bubbles: true })); true");
  await until("document.querySelector('.tip:not([hidden])')?.textContent === fullTime(Number(document.querySelector('#messages .message-at').dataset.at))", "the whole date and time over a message's time");
  await run("hideTip(); closeCard(); true");

  // On a phone: the demo's conversation that began yesterday, with the page's clock just after midnight, shortly before
  // six, and as it is.
  const clockAt = (hour, minute) => `(() => {
    const Real = Date;
    const start = new Real();
    start.setHours(${hour}, ${minute}, 0, 0);
    const shift = start.getTime() - Real.now();
    window.Date = class extends Real {
      constructor(...given) { if (given.length) super(...given); else super(Real.now() + shift); }
      static now() { return Real.now() + shift; }
    };
  })()`;
  await cdp("Emulation.setDeviceMetricsOverride", { width: 411, height: 923, deviceScaleFactor: 2.625, mobile: true });
  await cdp("Emulation.setTouchEmulationEnabled", { enabled: true, maxTouchPoints: 5 });
  try {
    for (const clock of [[0, 5], [5, 55], null]) {
      const moved = clock ? await cdp("Page.addScriptToEvaluateOnNewDocument", { source: clockAt(...clock) }) : null;
      try {
        await openDemo();
        await until("state.phone === true", "the App on a phone");
        await demo("Dark mode for the settings screen", ".message-at");
        const phone = await run(`(() => {
          const nodes = [...document.querySelectorAll('#messages > .message[data-at]')];
          return { hour: new Date().getHours(), shown: nodes.map(${read}), places: nodes.map(${place}), whos: nodes.map((node) => node.querySelector('.who')?.textContent ?? null), old: document.querySelectorAll(${OLD}).length,
            past: [...document.querySelectorAll('#messages *')].filter((node) => node.offsetParent !== null && node.getBoundingClientRect().right > innerWidth + 1).length };
        })()`);
        const when = clock ? `at ${clock.map((part) => String(part).padStart(2, "0")).join(":")}` : "now";
        check(`on a phone, ${when}, the demo's conversation began yesterday`,
          (!clock || phone.hour === clock[0]) && phone.shown.length >= 2 && phone.shown[0].times[0]?.text.startsWith("Yesterday ") && phone.shown[0].at < phone.shown[1].at, JSON.stringify(phone));
        check(`on a phone, ${when}, each message's time is beside who wrote it, the user too, within the screen`,
          phone.whos[0] === "You" && phone.shown.every(({ times }) => times.length === 1) && phone.places.every(({ beside, over, within }) => beside && over && within) && phone.old === 0 && phone.past === 0, JSON.stringify(phone));
        if (!clock) await shot("times-phone");
      } finally {
        if (moved) await cdp("Page.removeScriptToEvaluateOnNewDocument", { identifier: moved.result.identifier });
      }
    }
  } finally {
    await cdp("Emulation.setTouchEmulationEnabled", { enabled: false });
    await cdp("Emulation.clearDeviceMetricsOverride");
  }
};

/**
 * A project's Director: the agent that leads it, first under its project, by the project's name and never numbered, with
 * nothing to approve and nothing to open in a terminal. Move to History in its conversation starts it over: the old one
 * stays in History for good, and a fresh one takes its place, with its agents.
 */
checks.director = async () => {
  await openDemo();
  // The demo's Admin Dashboard has a Director already, which handed its export to an agent of its own: that agent
  // goes by "Admin Dashboard Agent #1" wherever it is named, and the Director by "Admin Dashboard Director". Agent #2
  // is done with its card and stays until the round's check.
  const led = await run(`(() => {
    const project = state.projects.find((one) => one.name === "Admin Dashboard");
    const agent = state.cards.find((card) => card.project_id === project.id && card.director_agent && card.stage !== "history");
    const director = state.cards.find((card) => card.project_id === project.id && isDirector(card));
    return { director: project.director, agent: agent?.id ?? null, by: agent?.spawned_by ?? null, leads: director?.id ?? null };
  })()`);
  check("the demo has a Director with an agent of its own", led.director === true && led.agent && led.by === led.leads, JSON.stringify(led));
  // Done with its card but not let go yet, an agent has the colour for waiting, and its orb's tooltip says for what.
  await until("Boolean(document.querySelector('.menu-agent .mini-orb[data-mood=\"waiting-on\"][data-tip]'))", "the agent that waits for the check in the side menu");
  const waiting = await run(`(() => {
    const card = state.cards.find((one) => one.waits_for);
    const orb = document.querySelector('.menu-agent[data-card="' + card?.id + '"] .mini-orb');
    return { id: card?.id ?? null, by: card?.spawned_by ?? null, mood: orb?.dataset.mood ?? null, tip: orb?.dataset.tip ?? null };
  })()`);
  check("an agent whose card waits for the round's check is waiting-on, and its orb's tooltip says Waits for the check",
    waiting.by === led.leads && waiting.mood === "waiting-on" && waiting.tip === "Waits for the check", JSON.stringify(waiting));
  // On Home the agent is a row in the card of its Director, which is quiet.
  const row = `.hub .project-card[data-card="${led.leads}"] .child-row[data-card="${led.agent}"]`;
  await until(`Boolean(document.querySelector('.menu-agent[data-card="${led.agent}"]')) && Boolean(document.querySelector('${row}'))`, "the Director's agent in the side menu and on Home");
  // Its plan is with its Director, which proceeds it in the demo after a while: until then its row on Home says whom
  // it is with, and nothing of it waits for the user or chimes. Proceed is in its conversation, further down.
  const held = await run(`(() => {
    const card = state.cards.find((one) => one.id === ${JSON.stringify(led.agent)});
    const row = document.querySelector('${row}');
    return { kind: card.ask?.kind ?? null, with: card.ask_with ?? null, status: row.querySelector('.status-text').textContent, state: row.dataset.state, heldBy: row.dataset.heldBy ?? null,
      mood: row.querySelector('.mini-orb')?.dataset.mood ?? null,
      counted: waitingAsks().some((one) => one.id === card.id), waits: waitsForUser(card.id) };
  })()`);
  check("the demo's Director agent has a plan with Admin Dashboard Director", held.kind === "plan" && held.with === "Admin Dashboard Director", JSON.stringify(held));
  check("its row on Home reads With Admin Dashboard Director",
    held.status === "With Admin Dashboard Director" && held.state === "waiting-on" && held.heldBy === "Admin Dashboard Director" && held.mood !== "yours", JSON.stringify(held));
  check("a plan with its Director does not wait for the user", !held.counted && !held.waits, JSON.stringify(held));
  // Given back to the user, it waits for them as any plan does.
  const back = await run(`(() => {
    const kept = state.cards;
    state.cards = kept.map((one) => one.id === ${JSON.stringify(led.agent)} ? { ...one, ask_with: undefined } : one);
    const seen = { counted: waitingAsks().some((one) => one.id === ${JSON.stringify(led.agent)}), waits: waitsForUser(${JSON.stringify(led.agent)}) };
    state.cards = kept;
    return seen;
  })()`);
  check("once the plan is the user's again, it waits for them", back.counted && back.waits, JSON.stringify(back));
  await run(`document.querySelector('${row}').scrollIntoView({ block: "center" }); true`);
  await sleep(600);
  await shot("director-plan-held-home");
  const named = await run(`(() => {
    const card = state.cards.find((one) => one.id === ${JSON.stringify(led.agent)});
    const menu = [...document.querySelectorAll('.menu-agent[data-project="Admin Dashboard"]')].map((entry) => entry.dataset.name);
    const home = document.querySelector('${row}');
    // A sibling started by the Director numbers both; an agent anyone else started keeps its project's name.
    const sibling = { ...card, id: "sibling", number: 2 }, other = { ...card, id: "other", number: 3, director_agent: undefined, spawned_by: card.id };
    const kept = state.cards;
    state.cards = [...kept, sibling, other];
    const two = { first: agentLabel(card), second: agentLabel(sibling), spoken: agentLabel(sibling, true), other: agentLabel(other) };
    state.cards = kept;
    return { menu, home: home.querySelector(".child-name").textContent, tip: home.dataset.tip, spoken: agentLabel(card, true), two,
      // A project whose name ends in the word "Agent" has it once.
      once: agentLabel({ id: "x", project_id: "elsewhere", project_name: "Support agent", director_agent: true, number: 1 }) };
  })()`);
  check("the side menu reads Admin Dashboard Director, then Admin Dashboard Agent #1 and #2",
    JSON.stringify(named.menu) === JSON.stringify(["Admin Dashboard Director", "Admin Dashboard Agent #1", "Admin Dashboard Agent #2"]), JSON.stringify(named));
  check("its row on Home is Admin Dashboard Agent #1, spawned by Admin Dashboard Director, and is said as Admin Dashboard Agent 1",
    named.home === "Admin Dashboard Agent #1" && named.tip.includes("Spawned by Admin Dashboard Director") && named.spoken === "Admin Dashboard Agent 1", JSON.stringify(named));
  check("with a sibling they are Admin Dashboard Agent #1 and #2, said as Agent 2, and an agent the Director did not start keeps its project's name",
    named.two.first === "Admin Dashboard Agent #1" && named.two.second === "Admin Dashboard Agent #2" && named.two.spoken === "Admin Dashboard Agent 2" && named.two.other === "Admin Dashboard #3", JSON.stringify(named.two));
  check("a project named Something Agent does not get Agent twice", named.once === "Support agent", JSON.stringify(named));
  await run(`document.querySelector('.menu-agent[data-card="${led.agent}"]').scrollIntoView({ block: "center" }); document.querySelector('${row}').scrollIntoView({ block: "center" }); true`);
  await sleep(1500);
  await shot("director-agent-home");
  // A name cut short shows whole in its tooltip, before what the tooltip says, and keeps it in data-name and aria-label.
  // A name shown whole adds nothing to its tooltip.
  const hover = (selector) => run(`(async () => {
    const node = document.querySelector(${JSON.stringify(selector)});
    hideTip();
    node.dispatchEvent(new MouseEvent("mouseover", { bubbles: true }));
    await new Promise((done) => setTimeout(done, 500));
    const text = node.matches(".truncate") ? node : node.querySelector(".truncate");
    return { tip: document.querySelector(".tip:not([hidden])")?.textContent ?? null, own: node.dataset.tip ?? null, cut: text.scrollWidth > text.clientWidth,
      name: node.closest("[data-name]")?.dataset.name ?? null, label: node.getAttribute("aria-label") };
  })()`);
  const whole = "Admin Dashboard Agent #1";
  const menuTip = await hover(`.menu-agent[data-card="${led.agent}"]`);
  check("cut short in the side menu, its tooltip leads with Admin Dashboard Agent #1, as its data-name and aria-label say",
    menuTip.cut && menuTip.tip?.startsWith(whole) && menuTip.name === whole && menuTip.label === whole, JSON.stringify(menuTip));
  const shownWhole = await hover(`.menu-agent[data-project="Storefront"]`);
  check("a name shown whole in the side menu adds nothing to its tooltip", !shownWhole.cut && shownWhole.tip === shownWhole.own, JSON.stringify(shownWhole));
  const homeTip = await hover(row);
  check("its row's tooltip on Home says who spawned it, after Admin Dashboard Agent #1 only where the name is cut short",
    homeTip.tip === (homeTip.cut ? `${whole}. ${homeTip.own}` : homeTip.own) && homeTip.own.includes("Spawned by Admin Dashboard Director") && homeTip.name === whole && homeTip.label === whole, JSON.stringify(homeTip));
  await shot("director-agent-tip");
  await run("hideTip(); true");
  await run(`openCard(${JSON.stringify(led.agent)}); true`);
  await until(`state.openCard === ${JSON.stringify(led.agent)} && Boolean(document.getElementById("card-place")) && Boolean(document.querySelector(".message .who"))`, "the Director's agent's conversation");
  const opened = await run(`({ head: document.getElementById("card-place").textContent, who: [...document.querySelectorAll(".message .who")].map((one) => one.textContent),
    to: [...document.querySelectorAll("#talk-targets .target, .target")].map((one) => one.textContent) })`);
  check("its conversation is headed Admin Dashboard Agent #1, and the card it carries out came from Admin Dashboard Director",
    opened.head === "Admin Dashboard Agent #1" && opened.who[0] === "Admin Dashboard Director", JSON.stringify(opened));
  check("the bar talks to Admin Dashboard Agent #1", opened.to.includes("Admin Dashboard Agent #1"), JSON.stringify(opened));
  // In its conversation, the plan says whom it is with, with Proceed beside it.
  await until("Boolean(document.getElementById('plan-panel'))", "the plan above the box");
  const bar = await run(`({ state: document.getElementById("plan-panel").dataset.state, with: document.getElementById("held-with")?.textContent ?? null,
    proceed: Boolean(document.getElementById("proceed")), waiting: document.getElementById("plan-state")?.textContent ?? null })`);
  check("its conversation's plan reads With Admin Dashboard Director, with Proceed beside it and no Waiting for you",
    bar.state === "held" && bar.with === "With Admin Dashboard Director" && bar.proceed && bar.waiting === null, JSON.stringify(bar));
  // The bar has room for the whole name. One cut short, as a longer one would be, is whole in its tooltip.
  const headWhole = await hover("#card-place");
  check("shown whole in its conversation's head, it adds nothing to its tooltip", !headWhole.cut && headWhole.tip === headWhole.own, JSON.stringify(headWhole));
  await run("document.querySelector('.head-place h1').style.maxWidth = '120px'; true");
  const headTip = await hover("#card-place");
  await run("document.querySelector('.head-place h1').style.maxWidth = ''; true");
  check("cut short in its conversation's head, its tooltip leads with Admin Dashboard Agent #1, then its agent program",
    headTip.cut && headTip.tip === `${whole}. ${headTip.own}` && headTip.own.includes(" on ") && headTip.name === whole && headTip.label === whole, JSON.stringify(headTip));
  await run("hideTip(); true");
  await sleep(300);
  await shot("director-agent-conversation");
  await run(`openCard(${JSON.stringify(led.leads)}); true`);
  await until(`state.openCard === ${JSON.stringify(led.leads)} && Boolean(document.getElementById("card-place"))`, "the Director's conversation");
  check("the Director's conversation is headed Admin Dashboard Director", (await run(`document.getElementById("card-place").textContent`)) === "Admin Dashboard Director");
  await run("closeCard(); true");

  // Another agent asked it for a card: its machine puts that to the user, as a question on the Director's card. One of its
  // options is longer than Home offers as a button, so Home says Answer, and the whole note is read before anything is pressed.
  const request = { id: "card-request", kind: "question", questions: [{ id: "0", header: "", multiple: false,
    question: "Put this card on the board, as Storefront asks?\n\nThe export stops at row 100\n\nSteps:\n1. Filter the orders by country.\n2. Export them.\n\nThe file ends at row 100, whatever the filter.",
    options: ["Put it on the board", "Put it on the board and run it", "No"].map((label) => ({ label, description: "" })) }] };
  /** Has the machine say the conversation `id` waits on `ask`, until `unask`. */
  const askOn = (id, ask) => run(`(() => { const standIn = window.invokeStandIn; window.unaskedStandIn = standIn; window.invokeStandIn = async (command, args) => {
    const answer = await standIn(command, args);
    if (command !== "api" || args?.method !== "GET") return answer;
    const asked = (one) => one?.id === ${JSON.stringify(id)} ? { ...one, stage: "your_turn", ask: ${JSON.stringify(ask)} } : one;
    if (args.path === "/v1/cards") return answer.map(asked);
    return args.path.startsWith("/v1/cards/") && answer?.card ? { ...answer, card: asked(answer.card) } : answer; }; return true; })()`);
  const unask = () => run("closeSheet(); window.invokeStandIn = window.unaskedStandIn; closeCard(); loadAll(); true").catch(() => {});
  await askOn(led.leads, request);
  const onHome = `.agent[data-card="${led.leads}"]`;
  try {
    await run("loadAll(); true");
    await until(`state.view === "home" && Boolean(document.querySelector('${onHome} [data-action="answer"]'))`, "the card request on Home");
    const wanted = await run(`(() => {
      const card = state.cards.find((one) => one.id === ${JSON.stringify(led.leads)}), project = state.projects.find((one) => one.id === card.project_id);
      // The phone's own rows: the Director's agent has one too, so the Director's row stands for the Director alone.
      const home = document.querySelector('${onHome}'), tiles = phoneTiles(project), tile = tiles.find((one) => one.card?.id === card.id);
      const acts = (node) => [...node.querySelectorAll("button.row-act:not(.card-details)")].map((button) => [button.dataset.action, button.textContent]);
      return { status: home.querySelector(".status-text").textContent, state: home.dataset.state, acts: acts(home), row: acts(homeRow(tile, tiles).node) };
    })()`);
    check("a card another agent asks the Director for waits for the user on Home with Answer alone, on a phone's row too",
      wanted.status.startsWith("Waiting for you") && wanted.state === "asking" && JSON.stringify(wanted.acts) === '[["answer","Answer"]]' && JSON.stringify(wanted.row) === '[["answer","Answer"]]', JSON.stringify(wanted));
    await run(`document.querySelector('${onHome}').scrollIntoView({ block: "center" }); true`);
    await sleep(400);
    await shot("director-card-request-home");
    await run(`document.querySelector('${onHome} [data-action="answer"]').click(); true`);
    await until("Boolean(document.querySelector('#ask-sheet .question-text'))", "the card request, opened");
    await sleep(400);
    const sheetAsk = await run(`(() => {
      const text = document.querySelector("#ask-sheet .question-text");
      return { text: text.innerText, cut: text.scrollHeight > text.clientHeight + 1 || text.scrollWidth > text.clientWidth + 1,
        options: [...document.querySelectorAll("#ask-sheet .question-option .option-text")].map((option) => option.textContent) };
    })()`);
    check("opened, it shows who asks, the title and the whole note, each on its own lines, and three options",
      sheetAsk.text.trim() === request.questions[0].question && !sheetAsk.cut && JSON.stringify(sheetAsk.options) === JSON.stringify(request.questions[0].options.map((option) => option.label)), JSON.stringify(sheetAsk));
    await shot("director-card-request");
    await run("closeSheet(); true");
    // In the Director's conversation the question reads the same, above the box.
    await run(`openCard(${JSON.stringify(led.leads)}); true`);
    await until(`state.openCard === ${JSON.stringify(led.leads)} && Boolean(document.querySelector("#question-panel .question-text"))`, "the card request in the Director's conversation");
    const inTalk = await run(`({ text: document.querySelector("#question-panel .question-text").innerText, options: document.querySelectorAll("#question-panel .question-option").length })`);
    check("its conversation shows the same question", inTalk.text.trim() === request.questions[0].question && inTalk.options === 3, JSON.stringify(inTalk));
    await sleep(300);
    await shot("director-card-request-conversation");
  } finally {
    await unask();
  }
  await until(`!state.cards.find((card) => card.id === ${JSON.stringify(led.leads)}).ask`, "the card request gone");

  /**
   * A step an agent asks leave for is allowed on Home only where its row shows all of it. A longer one has Answer there,
   * which opens it in a box that scrolls to its last line, with Deny and Allow on screen under it all the while.
   */
  const checkSteps = async (where, picture) => {
    const id = await run(`state.cards.find((card) => card.title === "Push notifications when an order ships").id`);
    const act = `.agent .row-act.primary[data-card="${id}"]`;
    const short = { id: "step-short", kind: "permission", action: `Run ${"npm test -- ".repeat(8)}coupons` };
    const long = { id: "step-long", kind: "permission", action: ["Run npm ci", ...Array.from({ length: 120 }, (_, part) => `npm run check -- --part ${part + 1}`), "rm -rf dist"].join("\n") };
    const onRow = (ask) => `document.querySelector('${act}')?.closest(".agent").textContent.includes(${JSON.stringify(ask.action)})`;
    await askOn(id, short);
    try {
      await run("loadAll(); true");
      await until(onRow(short), "a short step on Home");
      const row = await run(`(() => {
        const button = document.querySelector('${act}'), words = button.closest(".agent").querySelector(".card-words, .row-line .status-text");
        return { act: button.dataset.action, says: button.textContent, whole: words.textContent === ${JSON.stringify(short.action)} && words.scrollHeight <= words.clientHeight + 1 && words.scrollWidth <= words.clientWidth + 1 };
      })()`);
      check(`${where}, a short step has Allow beside all of its words`, row.act === "allow" && row.says === "Allow" && row.whole, JSON.stringify(row));
      await shot(`${picture}-short`);
    } finally {
      await unask();
    }
    await askOn(id, long);
    try {
      await run("loadAll(); true");
      await until(onRow(long), "a long step on Home");
      const acts = await run(`[...document.querySelector('${act}').closest(".agent").querySelectorAll('.row-act[data-card="${id}"]')].map((button) => [button.dataset.action, button.textContent])`);
      check(`${where}, a long step has Answer and no Allow`, JSON.stringify(acts) === '[["answer","Answer"]]', JSON.stringify(acts));
      /** Its box in `holder`: whether all of it is there to scroll to, and whether each answer is under it, on screen and free, before and after. */
      const boxIn = (holder) => run(`(() => {
        const holder = document.querySelector(${JSON.stringify(holder)}), box = holder.querySelector(".permission-action"), words = document.createRange();
        const reached = () => ["deny", "allow"].map((name) => {
          const button = holder.querySelector('[data-action="' + name + '"]'), at = button.getBoundingClientRect();
          return at.top >= box.getBoundingClientRect().bottom && button.contains(document.elementFromPoint(at.left + at.width / 2, at.top + at.height / 2));
        });
        const first = reached();
        box.scrollTop = box.scrollHeight;
        words.setStart(box.firstChild, box.firstChild.length - 1);
        words.setEnd(box.firstChild, box.firstChild.length);
        const last = words.getBoundingClientRect(), edge = box.getBoundingClientRect();
        return { whole: box.textContent === ${JSON.stringify(long.action)}, scrolls: box.scrollHeight > box.clientHeight + 1, end: last.top >= edge.top && last.bottom <= edge.bottom, reached: [...first, ...reached()] };
      })()`);
      const told = (seen) => seen.whole && seen.scrolls && seen.end && seen.reached.every(Boolean);
      await run(`document.querySelector('${act}').click(); true`);
      await until(`document.getElementById("ask-sheet")?.dataset.ask === "step-long" && Boolean(document.querySelector("#ask-sheet .permission-action"))`, "the long step, opened");
      await sleep(500);
      const inSheet = await boxIn("#ask-sheet");
      check(`${where}, Answer opens all of it in a box that scrolls, with Deny and Allow in view under it`, told(inSheet), JSON.stringify(inSheet));
      await shot(`${picture}-sheet`);
      await run(`closeSheet(); openCard(${JSON.stringify(id)}); true`);
      await until(`state.detail?.card.id === ${JSON.stringify(id)} && !state.detail.shown && Boolean(document.querySelector("#permission-panel .permission-action"))`, "the long step in its conversation");
      await sleep(500);
      const inTalk = await boxIn("#permission-panel");
      check(`${where}, its conversation shows it in such a box too`, told(inTalk), JSON.stringify(inTalk));
      await shot(`${picture}-conversation`);
    } finally {
      await unask();
    }
    await until(`!state.openCard && !document.getElementById("ask-sheet") && state.cards.find((card) => card.id === ${JSON.stringify(id)}).ask?.id !== "step-long"`, "Home without the long step");
  };
  await checkSteps("on Home", "step");

  // A project without a Director yet, switched on below.
  const project = await run(`(() => {
    const open = (one) => openOf(one.id).length;
    const found = state.projects.filter((one) => !one.shared && !one.director && ownsProject(one.id) && projectOnline(one)).sort((a, b) => open(b) - open(a))[0];
    return { id: found.id, name: found.name, machine: found.machine_name, agents: open(found), harness: found.harness, agent: HARNESS[found.harness] };
  })()`);
  const pid = JSON.stringify(project.id);
  const listed = () => run(`[...document.querySelectorAll('.menu-agent[data-project-id="${project.id}"]')].map((entry) => entry.dataset.name)`);
  const before = await listed();
  // The App has no Director switch: it is switched in the Bridge window on the project's machine.
  await run(`openCardFacts(state.projects.find((one) => one.id === ${pid})); true`);
  await until("Boolean(document.getElementById('card-controls'))", "the project's sheet");
  const switches = await run(`[...document.querySelectorAll("#card-controls [role=switch]")].map((one) => one.id)`);
  check("a project's sheet in the App has no Director switch", switches.join() === "card-voice,card-auto", JSON.stringify(switches));
  await run("closeSheet(); true");
  // Switched on in the Bridge window, as the demo's machine plays it here.
  await run(`invoke("set_director", { projectId: ${pid}, on: true }).then(() => loadAll()).then(() => true)`);
  await until(`state.projects.find((one) => one.id === ${pid})?.director === true && state.cards.some((card) => card.project_id === ${pid} && card.role === "director" && card.stage !== "history")`, "the project's Director");
  const director = await run(`(({ id, number, whiteboard }) => ({ id, number: number ?? null, whiteboard }))(state.cards.find((card) => card.project_id === ${pid} && card.role === "director"))`);
  const did = JSON.stringify(director.id);
  await until(`Boolean(document.querySelector('.menu-agent[data-card="${director.id}"]'))`, "the Director in the side menu");
  const after = await listed();
  check("the Director is first under its project, by the project's name, and the project's agents keep their names and numbers",
    after[0] === `${project.name} Director` && JSON.stringify(after.slice(1)) === JSON.stringify(before) && director.number === null, JSON.stringify({ before, after, director }));
  await shot("director-side-menu");
  check("with nothing to do it has no card on Home", (await run(`state.view === "home" && !document.querySelector('.agent[data-card="${director.id}"]')`)) === true);

  // Its own sheet: no other agent to switch to and no Move to History, and the switch that made it, to put it away.
  await run(`openCardFacts(state.projects.find((one) => one.id === ${pid}), state.cards.find((card) => card.id === ${did})); true`);
  await until("Boolean(document.getElementById('card-facts'))", "the Director's sheet");
  const sheet = await run(`(() => {
    const project = state.projects.find((one) => one.id === ${pid}), card = state.cards.find((one) => one.id === ${did});
    return { title: document.getElementById("sheet-title").textContent, clear: Boolean(document.getElementById("card-clear")), open: Boolean(document.getElementById("card-open")),
      on: Boolean(document.getElementById("card-director")), auto: Boolean(document.getElementById("card-auto")), mark: agentMark(project, 17, null, card).tagName, others: agentMark(project).tagName,
      project: project.harness, facts: Object.fromEntries([...document.querySelectorAll("#card-facts .fact")].map((fact) => [fact.querySelector(".fact-label").textContent, fact.querySelector(".fact-value").textContent])),
      models: modelsFor(project.harness).map((offered) => offered.label) };
  })()`);
  check("its sheet is named for it and opens it, with no switch, no Move to History, no Auto-approve and no other agent to switch to",
    sheet.title === `${project.name} Director` && sheet.open && !sheet.on && !sheet.clear && !sheet.auto && sheet.mark !== "BUTTON" && sheet.others === "BUTTON", JSON.stringify(sheet));
  // It changes no file itself, so what may be changed is said on its project's sheet, for the agents it starts.
  check("its sheet says it runs on its project's agent program, with one of its models, and has no access of its own",
    sheet.facts.Agent === project.agent && !("Access" in sheet.facts) && (!sheet.facts.Model || sheet.models.includes(sheet.facts.Model)), JSON.stringify(sheet));
  await sleep(400);
  await shot("director-sheet");
  await run("closeSheet(); true");

  // Its conversation: talked to as any agent, with a whiteboard as any has, but never opened in a terminal. Move to
  // History is there once something was said in it.
  await run(`openCard(${did}); true`);
  await until(`state.openCard === ${did} && Boolean(document.getElementById("card-place")) && !state.detail.shown`, "the Director's conversation");
  const unsaid = await run(`({ messages: state.detail.messages.length, replaced: state.detail.card.replaced, close: Boolean(document.getElementById("close-card")) })`);
  check("with nothing said in it yet, its conversation has no Move to History", unsaid.messages === 0 && unsaid.replaced === false && !unsaid.close, JSON.stringify(unsaid));
  await typeInto("message", "Where is the coupon check?");
  await press("Enter");
  await until(`state.cards.find((card) => card.id === ${did})?.stage === "your_turn" && state.detail?.card.stage === "your_turn" && state.detail.messages.some((message) => message.role === "project_agent")`, "the Director's answer", 20000);
  const talk = await run(`(() => {
    const card = state.cards.find((one) => one.id === ${did});
    return { name: document.getElementById("card-place").textContent, close: document.getElementById("close-card")?.dataset.tip ?? null, terminal: Boolean(document.getElementById("open-terminal")),
      whiteboard: Boolean(document.getElementById("whiteboard-link")), plan: Boolean(card.ask), session: Boolean(card.session_id), home: onHomeNow({ ...card, stage: "running" }),
      agent: conversationAgent(card, state.projects.find((one) => one.id === card.project_id)) };
  })()`);
  check("its conversation is named for it and has Whiteboard and Move to History, but no terminal, and it answers without a plan",
    talk.name === `${project.name} Director` && Boolean(talk.close) && !talk.terminal && talk.whiteboard && !talk.plan && talk.session, JSON.stringify(talk));
  check("Move to History says in its tooltip that the Director's notes and work stay",
    talk.close === "Moves this conversation to History and starts a new one. Its notes and its work stay.", JSON.stringify(talk));
  check("it is still on its agent program once it has answered", talk.agent === project.agent, JSON.stringify(talk));
  // What it did while it answered has left the screen before the picture is taken.
  await until("!document.querySelector('.message.live')", "its work to leave the conversation", 10000);
  check("at work it is on Home", talk.home === true, JSON.stringify(talk));
  await shot("director-conversation");
  // Nothing is offered that its machine would refuse: no new name and no Clear, on its card or in its menu.
  const offered = await run(`(() => {
    const project = state.projects.find((one) => one.id === ${pid}), card = state.cards.find((one) => one.id === ${did});
    const agent = openOf(project.id).find((one) => !isDirector(one)) ?? null;
    const alone = tilesOf(project, [card]), both = agent ? tilesOf(project, [card, agent]) : null;
    const tile = projectCard(alone[0], alone);
    openConversations(document.getElementById("card-place"), card);
    const menu = { open: Boolean(document.getElementById("new-conversation")), rename: Boolean(document.getElementById("rename-agent")) };
    closeOpenMenu?.();
    const last = lastInProject(project.id);
    rememberInProject(card);
    const kept = JSON.stringify(lastInProject(project.id)) === JSON.stringify(last);
    // A plan of another conversation's, which the Director's card stands in for only while it is the project's one card.
    const plan = { ...(agent ?? card), id: "another", role: undefined, ask: { id: "p1", kind: "plan", plan: "Change the cart." }, stage: "your_turn" };
    const cards = state.cards;
    state.cards = [...cards, plan];
    const standsIn = projectCard(alone[0], alone);
    const decided = { status: standsIn.dataset.state, proceed: Boolean(standsIn.querySelector('[data-action="proceed"]')), row: Boolean(homeRow(alone[0], alone).node.querySelector('[data-action="proceed"]')) };
    state.cards = cards;
    pendingAgents.set(project.id, { before: project.harness });
    const harness = cardHarness({ ...card, session_id: null }, { ...project, harness: project.harness === "codex" ? "claude" : "codex" });
    pendingAgents.delete(project.id);
    rest([card]);
    const rests = !agentsOf(project).some((one) => one.id === card.id);
    return { rename: Boolean(tile.querySelector('[data-action="rename"]')), clear: Boolean(tile.querySelector('[data-action="clear"]')), name: tile.querySelector(".agent-name").tagName, menu, kept,
      first: both ? [tileScope(both[0], both).first, tileScope(both[1], both).first] : null, only: tileScope(alone[0], alone).first, decided, harness, rests };
  })()`);
  check("its card on Home offers no new name and no Clear, and neither does its conversations' menu",
    !offered.rename && !offered.clear && offered.name === "SPAN" && offered.menu.open && !offered.menu.rename, JSON.stringify(offered));
  check("opening it leaves the conversation its project's card opens as it was", offered.kept, JSON.stringify(offered));
  check("an agent's card stands in for the project's other conversations, the Director's only while it is the project's one card",
    (offered.first === null || (offered.first[0] === false && offered.first[1] === true)) && offered.only === true, JSON.stringify(offered));
  check("another conversation's plan shows on its card as waiting, with no Proceed to press there",
    offered.decided.status === "asking" && !offered.decided.proceed && !offered.decided.row, JSON.stringify(offered));
  check("it keeps its agent program while its project's agents are switched, and it never rests off a phone's Home",
    offered.harness === project.harness && !offered.rests, JSON.stringify(offered));
  await run("closeCard(); true");

  // Its whiteboard is any conversation's: Whiteboard in its conversation opens its board, named for it, which the
  // picker lists first under its project; a stroke and Send take the board along, and the demo's Director draws back.
  await run(`openCard(${did}); true`);
  await until(`state.openCard === ${did} && Boolean(document.getElementById("whiteboard-link"))`, "Whiteboard in the Director's conversation");
  await sleep(300);
  await shot("director-whiteboard-link");
  await run(`document.getElementById("whiteboard-link").click(); true`);
  await until(`state.view === "whiteboard" && wb.loaded === ${did} && Boolean(document.getElementById("wb-canvas"))`, "the Director's whiteboard");
  const page = await run(`(() => {
    const listed = whiteboardCards().filter((card) => card.project_id === ${pid}).map((card) => card.id);
    return { agent: document.getElementById("wb-agent").textContent, notice: document.getElementById("wb-notice").hidden ? null : document.getElementById("wb-notice").textContent,
      first: listed[0] === ${did}, listed: listed.length, off: wb.stage.classList.contains("off") };
  })()`);
  check("Whiteboard opens the Director's board, named for it, with no notice, and the picker lists it first under its project",
    page.agent === `${project.name} Director` && page.notice === null && page.first && !page.off, JSON.stringify(page));
  const canvas = await run("(() => { const box = document.getElementById('wb-canvas').getBoundingClientRect(); return [box.left, box.top, box.width, box.height]; })()");
  const on = (fx, fy) => [Math.round(canvas[0] + canvas[2] * fx), Math.round(canvas[1] + canvas[3] * fy)];
  await run("document.getElementById('wb-pen').click(); true");
  await dragFrom(on(0.2, 0.5), on(0.45, 0.42));
  await until("!wb.queue.length && !wb.flushing && wb.pieces.some((piece) => piece.kind === 'ink' && piece.by === 'you')", "the stroke on the Director's board");
  await run(`(() => { const standIn = window.invokeStandIn; window.sentWith = null; window.boardStandIn = standIn;
    window.invokeStandIn = (command, args) => { if (command === "send_instruction") window.sentWith = args; return standIn(command, args); }; return true; })()`);
  await run("talk.box.value = ''; sendPresence(); true");
  await until("window.sentWith !== null", "the board sent to the Director");
  const sentTo = await run("window.sentWith");
  await run("window.invokeStandIn = window.boardStandIn; true");
  check("Send takes the Director's board along, as one attachment", sentTo.cardId === director.id && sentTo.attachments?.length === 1, JSON.stringify(sentTo));
  await until("wb.pieces.some((piece) => piece.by === 'agent' && piece.kind === 'text')", "the Director drawing back", 15000);
  await until(`state.cards.find((card) => card.id === ${did})?.stage === "your_turn"`, "the Director's answer", 15000);
  const drawnBack = await run(`({ back: wb.pieces.filter((piece) => piece.by === "agent").map((piece) => piece.kind).sort().join(), said: state.cards.find((card) => card.id === ${did}).last_agent_message })`);
  check("the demo's Director draws back on its board, and asks whether to put it on the board as a card",
    drawnBack.back === "arrow,text" && drawnBack.said.endsWith("Shall I put that on the board as a card?"), JSON.stringify(drawnBack));
  await run("document.getElementById('wb-fit').click(); true");
  await sleep(500);
  await shot("director-whiteboard");
  await run(`openCard(${did}); true`);
  await until(`state.detail?.card.id === ${did} && Boolean(document.querySelector('[data-action="open-snapshot"]'))`, "the board in the Director's conversation");
  const tagged = await run(`({ boards: document.querySelectorAll('[data-action="open-snapshot"]').length, last: [...document.querySelectorAll(".message")].at(-1)?.textContent ?? "" })`);
  check("its conversation shows the Whiteboard tag and its answer", tagged.boards === 1 && tagged.last.includes("on the board as a card"), JSON.stringify(tagged));
  await sleep(300);
  await shot("director-whiteboard-conversation");
  await run("closeCard(); true");

  // A Director on a machine from before a Director had a whiteboard or could start over: its page says what is needed, and
  // its conversation offers neither, since that machine would refuse both.
  await run(`(() => { const standIn = window.invokeStandIn; window.olderStandIn = standIn; window.invokeStandIn = async (command, args) => {
    const answer = await standIn(command, args);
    if (command === "api" && args?.method === "GET" && args.path.startsWith("/v1/cards")) {
      const strip = (one) => { if (one?.id === ${did}) { one.whiteboard = false; delete one.replaced; } };
      if (Array.isArray(answer)) answer.forEach(strip); else strip(answer?.card);
    }
    return answer; }; return true; })()`);
  await run("loadAll(); true");
  await until(`state.cards.find((card) => card.id === ${did})?.whiteboard === false`, "the Director's card from an older machine");
  await run(`openCard(${did}); true`);
  await until(`state.detail?.card.id === ${did} && state.detail.card.whiteboard === false && !state.detail.shown && Boolean(document.getElementById("card-place"))`, "the Director's conversation from an older machine");
  const olderLink = await run(`Boolean(document.getElementById("whiteboard-link"))`);
  const olderClose = await run(`({ close: Boolean(document.getElementById("close-card")), messages: state.detail.messages.length, stage: state.detail.card.stage, told: "replaced" in state.detail.card })`);
  check("on an older machine, which says nothing of a newer conversation, its conversation has no Move to History",
    !olderClose.close && olderClose.messages > 0 && olderClose.stage === "your_turn" && !olderClose.told, JSON.stringify(olderClose));
  await run(`closeCard(); selectProject(${did}); navigate("whiteboard"); true`);
  await until("Boolean(document.getElementById('wb-notice')) && !document.getElementById('wb-notice').hidden", "why the Director has no board");
  const older = await run("document.getElementById('wb-notice').textContent");
  check("on an older machine its page says a newer Bridge Service is needed, and its conversation has no Whiteboard",
    older === `${project.machine} needs a newer Bridge Service for a Director's whiteboard` && !olderLink, JSON.stringify({ older, olderLink }));
  await sleep(300);
  await shot("director-whiteboard-older");
  await run("window.invokeStandIn = window.olderStandIn; loadAll(); navigate('home'); true");
  await until(`state.cards.find((card) => card.id === ${did})?.whiteboard === true`, "the Director's whiteboard back");

  // Switched off, its conversation goes to History and the project's agents are as before.
  await run(`invoke("set_director", { projectId: ${pid}, on: false }).then(() => loadAll()).then(() => true)`);
  await until(`state.projects.find((one) => one.id === ${pid})?.director === false && state.cards.find((card) => card.id === ${did})?.stage === "history"`, "the Director switched off");
  await until(`!document.querySelector('.menu-agent[data-card="${director.id}"]')`, "the side menu without it");
  check("switched off, it leaves the side menu and the project's agents are as before", JSON.stringify(await listed()) === JSON.stringify(before), JSON.stringify(await listed()));
  // Its conversation in History says so where the next message would be written, and takes none.
  await run(`openCard(${did}); true`);
  await until("Boolean(document.getElementById('director-off'))", "the switched-off Director's conversation");
  const closed = await run(`(async () => {
    const tried = {};
    for (const [name, send] of [["message", () => invoke("send_instruction", { cardId: ${did}, action: "message", text: "Are you there?" })], ["name", () => api("POST", "/v1/cards/" + ${did} + "/name", { name: "Boss" })]]) {
      try { await send(); tried[name] = "taken"; } catch (error) { tried[name] = String(error?.message ?? error); }
    }
    const card = state.cards.find((one) => one.id === ${did});
    return { says: document.getElementById("director-off").textContent, box: Boolean(document.querySelector("#message:not([readonly])")), tried, stage: card.stage, name: card.name ?? null };
  })()`);
  check("switched off, its conversation says so in place of the message box",
    closed.says === `${project.name} Director is switched off` && !closed.box, JSON.stringify(closed));
  check("the demo's machine takes no message and no name for it either, as a real one does",
    closed.tried.message.includes("switched off") && closed.tried.name.includes("goes by its project's name") && closed.stage === "history" && closed.name === null, JSON.stringify(closed));
  await shot("director-off-conversation");
  await run("closeCard(); true");
  // Switched on again it is the same conversation, with what was said in it.
  await run(`invoke("set_director", { projectId: ${pid}, on: true }).then(() => loadAll()).then(() => true)`);
  const again = await run(`state.cards.filter((card) => card.project_id === ${pid} && card.role === "director").map((card) => [card.id, card.stage])`);
  check("switched on again it is the same conversation", again.length === 1 && again[0][0] === director.id && again[0][1] !== "history", JSON.stringify(again));

  // Move to History in its conversation: the old one goes to History for good, and a fresh, empty one opens in its place,
  // with what was half typed.
  const HALF = "And the gift cards?";
  // Opens a Director's conversation as it stands, with Move to History in its bar.
  const openToMove = async (id) => {
    await run(`openCard(${JSON.stringify(id)}); true`);
    await until(`state.detail?.card.id === ${JSON.stringify(id)} && !state.detail.shown && Boolean(document.getElementById("close-card")) && Boolean(document.getElementById("message"))`, "Move to History in a Director's conversation");
  };
  // Presses it, and gives back the conversation that took its place, with whether the button went grey at once.
  const startOver = async (id) => {
    const grey = await run(`(() => { document.getElementById("close-card").click(); return document.getElementById("close-card")?.disabled ?? null; })()`);
    await until(`state.openCard !== ${JSON.stringify(id)} && state.detail?.card.role === "director" && state.detail.card.id === state.openCard && !state.detail.shown && !state.busy`, "the fresh Director's conversation");
    return { id: await run("state.openCard"), grey };
  };
  // Whether a control or a line shows all its words, inside the window.
  const uncut = (id) => run(`(() => {
    const node = document.getElementById(${JSON.stringify(id)}), box = node.getBoundingClientRect();
    return node.scrollWidth <= node.clientWidth + 1 && box.width > 0 && box.left >= 0 && box.right <= innerWidth + 1;
  })()`);
  // What a Director's open conversation shows, and where the side menu has it.
  const shows = () => run(`(() => {
    const box = document.querySelector("#message:not([readonly])"), name = state.detail.card.project_name;
    const menu = [...document.querySelectorAll(".menu-agent[data-card]")];
    return { name: document.getElementById("card-place").textContent, messages: state.detail.messages.length, lines: document.querySelectorAll(".messages .message").length, stage: state.detail.card.stage,
      close: Boolean(document.getElementById("close-card")), whiteboard: Boolean(document.getElementById("whiteboard-link")),
      says: document.querySelector("#director-replaced, #director-off")?.textContent ?? null, box: box ? box.value : null, to: box?.dataset.card ?? null,
      menu: menu.filter((entry) => entry.dataset.project === name).map((entry) => entry.dataset.card), picked: menu.filter((entry) => entry.getAttribute("aria-pressed") === "true").map((entry) => entry.dataset.card) };
  })()`);
  await openToMove(director.id);
  await typeInto("message", HALF);
  await sleep(300);
  check("Move to History shows whole in the Director's bar", (await uncut("close-card")) === true);
  await shot("director-move-to-history");
  const moved = await startOver(director.id);
  const fid = JSON.stringify(moved.id);
  await until(`Boolean(document.querySelector('.menu-agent[data-card="${moved.id}"]'))`, "the fresh Director in the side menu");
  const renewed = await shows();
  check("Move to History goes grey at once, and opens a fresh Director with nothing said, no button and the message box",
    moved.grey === true && renewed.name === `${project.name} Director` && renewed.messages === 0 && renewed.lines === 0 && !renewed.close && renewed.says === null && renewed.to === moved.id, JSON.stringify({ moved, renewed }));
  check("what was half typed comes along", renewed.box === HALF && (await run(`draftOf(${did})`)) === "", JSON.stringify(renewed));
  const inMenu = await listed();
  check("the fresh one is first in the side menu and the one picked, the old one is gone from it, and the project's agents keep their names",
    renewed.menu[0] === moved.id && !renewed.menu.includes(director.id) && renewed.picked.join() === moved.id && inMenu[0] === `${project.name} Director` && JSON.stringify(inMenu.slice(1)) === JSON.stringify(before),
    JSON.stringify({ renewed, inMenu, before }));
  await sleep(300);
  await shot("director-fresh");
  await run(`keepDraft(${fid}, ""); closeCard(); navigate("history"); true`);
  await until("state.view === 'history' && document.querySelectorAll('.list-row').length > 0", "History");
  const ROWS = `[...document.querySelectorAll('.list-row[data-card="Director"][data-stage="history"]')].filter((row) => row.children[1]?.textContent === ${JSON.stringify(project.name)})`;
  check("History lists the old one", (await run(`${ROWS}.length`)) === 1, String(await run(`${ROWS}.length`)));
  await run(`${ROWS}[0].click(); true`);
  await until(`state.openCard === ${did} && !state.detail.shown && Boolean(document.getElementById("director-replaced"))`, "the old conversation, from History");
  const archive = await shows();
  check("opened, it reads that its Director has a newer conversation, with what was said in it and no box, button or Whiteboard",
    archive.says === `${project.name} Director has a newer conversation` && archive.messages > 0 && archive.lines > 0 && archive.box === null && !archive.close && !archive.whiteboard && archive.stage === "history", JSON.stringify(archive));
  check("that line shows whole", (await uncut("director-replaced")) === true);
  const refused = await run(`(async () => {
    const tried = {};
    for (const [name, send] of [["message", () => invoke("send_instruction", { cardId: ${did}, action: "message", text: "Are you there?" })], ["close", () => api("POST", "/v1/cards/" + ${did} + "/close")]]) {
      try { await send(); tried[name] = "taken"; } catch (error) { tried[name] = String(error?.message ?? error); }
    }
    await loadAll();
    return { tried, directors: state.cards.filter((card) => card.project_id === ${pid} && isDirector(card)).map((card) => [card.id, card.stage, card.replaced]) };
  })()`);
  const two = [[moved.id, false], [director.id, true]].sort();
  check("the demo's machine takes no message for it and no second move, as a real one does, and there is one fresh Director",
    refused.tried.message.includes("newer conversation") && refused.tried.close.includes("newer conversation") && JSON.stringify(refused.directors.map(([id, , replaced]) => [id, replaced]).sort()) === JSON.stringify(two), JSON.stringify(refused));
  await shot("director-replaced");
  await run("closeCard(); navigate('home'); true");
  // Off and on again after that, it is the fresh one that goes and comes back.
  await run(`invoke("set_director", { projectId: ${pid}, on: false }).then(() => loadAll()).then(() => true)`);
  await run(`openCard(${fid}); true`);
  await until(`state.openCard === ${fid} && !state.detail.shown && Boolean(document.getElementById("director-off"))`, "the fresh Director switched off");
  const off = await shows();
  await run(`openCard(${did}); true`);
  await until(`state.openCard === ${did} && !state.detail.shown && Boolean(document.getElementById("director-replaced"))`, "the old conversation while the Director is off");
  const older2 = await shows();
  await run("closeCard(); true");
  check("switched off, the fresh one says so, and the old one still has a newer conversation",
    off.says === `${project.name} Director is switched off` && older2.says === `${project.name} Director has a newer conversation`, JSON.stringify({ off, older2 }));
  await run(`invoke("set_director", { projectId: ${pid}, on: true }).then(() => loadAll()).then(() => true)`);
  const both = await run(`state.cards.filter((card) => card.project_id === ${pid} && isDirector(card)).map((card) => [card.id, card.stage !== "history"]).sort()`);
  check("switched on again it is the same fresh conversation, two Director conversations in all",
    JSON.stringify(both) === JSON.stringify([[moved.id, true], [director.id, false]].sort()), JSON.stringify(both));

  // Admin Dashboard's Director started an agent of its own, which is the fresh one's once it starts over.
  await openToMove(led.leads);
  const heir = await startOver(led.leads);
  await until(`document.querySelector('.menu-agent[data-card="${led.agent}"]')?.dataset.spawnedBy === ${JSON.stringify(heir.id)}`, "its agent under the fresh Director");
  const nested = await run(`(() => {
    const menu = [...document.querySelectorAll('.menu-agent[data-project="Admin Dashboard"]')].map((entry) => [entry.dataset.card, entry.dataset.name, entry.dataset.depth ?? null]);
    return { menu, by: state.cards.find((card) => card.id === ${JSON.stringify(led.agent)}).spawned_by };
  })()`);
  check("started over, a Director keeps its agents, nested under the fresh one in the side menu",
    nested.by === heir.id && JSON.stringify(nested.menu) === JSON.stringify([[heir.id, "Admin Dashboard Director", null], [led.agent, "Admin Dashboard Agent #1", "1"], [waiting.id, "Admin Dashboard Agent #2", "1"]]), JSON.stringify(nested));
  await run("closeCard(); true");

  // A card it handed out says so on the board: waiting its turn in Next, then in review on In progress, or the owner's to review.
  const tiles = await run(`(() => {
    const base = { id: "directed-sample", project_id: ${pid}, title: "Coupons", brief: "Add coupons to the cart.", notes: [], position: 1, card_id: null, stage: null };
    const said = (task) => { const tile = taskTile(task); return [tile.querySelector(".task-status")?.textContent ?? "", tile.dataset.directed ?? null]; };
    return { waiting: said({ ...base, lane: "next", directed: "waiting" }), review: said({ ...base, lane: "in_progress", directed: "review", stage: "your_turn" }),
      owner: said({ ...base, lane: "in_progress", directed: "owner", stage: "your_turn" }), lane: laneName({ ...base, lane: "in_progress", directed: "owner" }), own: said({ ...base, lane: "todo" }),
      done: said({ ...base, lane: "done", directed: "owner", done_at: Math.floor(Date.now() / 1000) - 300 }), taken: said({ ...base, lane: "in_progress", directed: "owner", stage: "running" }),
      takenLane: laneName({ ...base, lane: "in_progress", directed: "owner", stage: "running" }) };
  })()`);
  check("a card the Director handed out says so on the board, and one in review is In review, not waiting for its agent",
    tiles.waiting.join() === "Queued by the Director,waiting" && tiles.review.join() === "In review,review" && tiles.owner.join() === "Yours to review,owner"
      && tiles.lane === "In review" && tiles.own[1] === null, JSON.stringify(tiles));
  check("once it is done, or its agent works for the owner, it says what any card says",
    tiles.done[0].startsWith("Done") && !tiles.taken[0].includes("review") && tiles.takenLane === "In progress", JSON.stringify(tiles));
  // As the owner sees them on the project's board, with the board's own looks held while the picture is taken.
  await run(`(() => { chooseBoardProjectQuietly(${pid}); navigate("board"); return true; })()`);
  await until(`board.tasks !== null && board.projectId === ${pid} && Boolean(document.querySelector('.lane'))`, "the project's board");

  // The owner's check on a card, for the Director to run it: on their own cards waiting on the board, never on the
  // Director's own, one it handed out or one under way, nor on a board without a Director or of someone else's project.
  const checkable = await run(`(() => {
    const base = { project_id: ${pid}, title: "Coupons", brief: "Add coupons to the cart.", notes: [], position: 1, card_id: null, stage: null, origin_card_id: null };
    const has = (task) => Boolean(taskTile(task).querySelector('[data-action="approve"]'));
    const kept = state.projects;
    const as = (change, task) => { state.projects = kept.map((one) => one.id === ${pid} ? { ...one, ...change } : one); try { return has(task); } finally { state.projects = kept; } };
    return { idea: has({ ...base, id: "c1", lane: "ideas", brief: "" }), todo: has({ ...base, id: "c2", lane: "todo" }), next: has({ ...base, id: "c3", lane: "next" }),
      running: has({ ...base, id: "c4", lane: "in_progress" }), done: has({ ...base, id: "c5", lane: "done" }), directed: has({ ...base, id: "c6", lane: "next", directed: "waiting" }),
      own: has({ ...base, id: "c7", lane: "todo", origin_card_id: ${fid} }), without: as({ director: false }, { ...base, id: "c8", lane: "todo" }),
      member: as({ role: "plan" }, { ...base, id: "c9", lane: "todo" }) };
  })()`);
  check("a card waiting on the board has a check for the Director, but not one under way, done, handed out or written by the Director",
    checkable.idea && checkable.todo && checkable.next && !checkable.running && !checkable.done && !checkable.directed && !checkable.own, JSON.stringify(checkable));
  check("a board without a Director, or someone else's project, has no check at all", !checkable.without && !checkable.member, JSON.stringify(checkable));
  const made = await run(`api("POST", "/v1/projects/" + ${pid} + "/tasks", { title: "Tidy the cart page", lane: "todo", brief: "# Tidy the cart page\\n\\n- Line up the totals." }).then((task) => task.id)`);
  await run("loadBoard(true).then(() => true)");
  const checkOf = `document.querySelector('.task[data-task="${made}"] [data-action="approve"]')`;
  await until(`Boolean(${checkOf})`, "the new card's check");
  const tap = (expect) => run(`(() => {
    const standIn = window.realStandIn ?? window.invokeStandIn;
    window.realStandIn = standIn;
    window.checkSent = [];
    window.invokeStandIn = (command, args) => { if (command === "set_card_check") window.checkSent.push(args); return standIn(command, args); };
    ${checkOf}.click();
    const now = ${checkOf};
    return { pressed: now.getAttribute("aria-pressed"), busy: now.getAttribute("aria-busy"), opened: Boolean(document.querySelector(".scrim")) };
  })()`).then(async (tapped) => {
    await until(`!board.pending.size && board.tasks.find((task) => task.id === "${made}")?.checked === ${expect}`, `the machine to take the check as ${expect}`);
    const settled = await run(`(() => { window.invokeStandIn = window.realStandIn; window.realStandIn = undefined; const task = board.tasks.find((one) => one.id === "${made}");
      return { sent: window.checkSent, title: task.title, brief: task.brief, pressed: ${checkOf}?.getAttribute("aria-pressed") }; })()`);
    return { tapped, ...settled };
  });
  const tappedOn = await tap(true);
  check("tapping the check fills it at once, greyed until the machine answers, without opening the card",
    tappedOn.tapped.pressed === "true" && tappedOn.tapped.busy === "true" && !tappedOn.tapped.opened, JSON.stringify(tappedOn));
  check("its press is signed with the card's words as on screen, and the card stays checked",
    tappedOn.sent.length === 1 && tappedOn.sent[0].taskId === made && tappedOn.sent[0].projectId === project.id && tappedOn.sent[0].checked === true
      && tappedOn.sent[0].title === tappedOn.title && tappedOn.sent[0].brief === tappedOn.brief && tappedOn.pressed === "true", JSON.stringify(tappedOn));
  await sleep(300);
  await shot("director-check");
  const tappedOff = await tap(false);
  check("tapped again the check goes", tappedOff.tapped.pressed === "false" && tappedOff.sent.length === 1 && tappedOff.sent[0].checked === false && tappedOff.pressed === "false", JSON.stringify(tappedOff));
  await tap(true);
  await run(`changeTask(board.tasks.find((one) => one.id === "${made}"), { title: "Tidy the whole cart page" }).then(() => true)`);
  check("renamed, a card loses its check, which held for the words it was set on",
    (await run(`board.tasks.find((one) => one.id === "${made}")?.checked === false && ${checkOf}?.getAttribute("aria-pressed") === "false"`)) === true);
  // The board read after that press is back before the board's looks are held for the picture.
  await run("loadBoard(true).then(() => true)");
  await until("!board.asking && !board.pending.size", "the board to settle");

  const drawn = await run(`(() => {
    board.asking = true;
    const card = (id, title, lane, directed) => ({ id, project_id: ${pid}, title, lane, directed, brief: "# " + title + "\\n\\n- " + title + ".", notes: [], position: 900, card_id: null, stage: null });
    board.tasks = [...board.tasks.filter((task) => !task.directed),
      card("directed-1", "Refuse a coupon larger than the order", "in_progress", "review"),
      card("directed-2", "Receipt layout", "in_progress", "owner"),
      card("directed-3", "README: how to run the tests", "next", "waiting")];
    paintMain(false);
    const start = Boolean(document.getElementById("start-next")), owners = board.tasks.some((task) => task.lane === "next" && !task.directed);
    return { tiles: [...document.querySelectorAll(".task[data-directed]")].map((tile) => [tile.dataset.lane, tile.querySelector(".task-status")?.textContent]), start, owners };
  })()`);
  check("on the board itself they read Queued by the Director, In review and Yours to review",
    JSON.stringify(drawn.tiles.map(([, said]) => said).sort()) === JSON.stringify(["In review", "Queued by the Director", "Yours to review"]), JSON.stringify(drawn));
  check("Next offers Start only for the owner's own cards, never for one the Director queued", drawn.start === drawn.owners, JSON.stringify(drawn));
  await sleep(300);
  await shot("director-board");

  // Batches in Next: the Director's cards in the order they run, a thin line between the batches, and in each status's
  // tooltip the card's batch, or the cards it waits for in its place.
  const batches = await run(`(() => {
    const card = (id, title, batch, position, extra) => ({ id, project_id: ${pid}, title, lane: "next", directed: "waiting", batch, brief: "# " + title + "\\n\\n- " + title + ".", notes: [], position, card_id: null, stage: null, ...extra });
    board.tasks = [...board.tasks.filter((task) => !task.directed && task.lane !== "next"),
      card("batch-2a", "Totals on the receipt", 2, 901, { after: ["batch-1a", "batch-1b"] }), card("batch-1a", "Refuse big coupons", 1, 902),
      card("batch-1b", "Receipt layout", 1, 903), card("batch-2b", "Check the round", 3, 904)];
    paintMain(false);
    const lane = document.querySelector('.lane[data-lane="next"] .lane-cards');
    return [...lane.children].map((node) => node.classList.contains("lane-batch") ? "line " + node.dataset.batch
      : node.dataset.batch + " " + node.dataset.title + " (" + node.querySelector(".task-status")?.dataset.tip + ")");
  })()`);
  check("Next shows the Director's cards batch by batch, a thin line between batches, each card's batch or the cards it waits for in its tooltip",
    JSON.stringify(batches) === JSON.stringify(["1 Refuse big coupons (Batch 1)", "1 Receipt layout (Batch 1)", "line 2", "2 Totals on the receipt (After Refuse big coupons, Receipt layout)", "line 3", "3 Check the round (Batch 3)"]),
    JSON.stringify(batches));
  await sleep(300);
  await shot("director-batches");

  // The round's check on the board: the Bridge Service adds it after the round's cards, named after them, as a batch
  // of its own; a card it sent back waits before it in Next, and it runs again after that card. At work it is in In
  // progress, and with the owner it reads Yours to review, as any card of the Director's does.
  const checking = await run(`(() => {
    const card = (id, title, lane, directed, batch, extra) => ({ id, project_id: ${pid}, title, lane, directed, batch, brief: "# " + title + "\\n\\n- " + title + ".", notes: [], position: 900, card_id: null, stage: null, ...extra });
    const round = "Check: Refuse big coupons, Receipt layout";
    board.tasks = [...board.tasks.filter((task) => !task.directed && task.lane !== "next"),
      card("round-1", "Refuse big coupons", "done", "done", null, { done_at: Math.floor(Date.now() / 1000) - 600 }),
      card("round-2", "Receipt layout", "next", "waiting", 1), card("round-check", round, "next", "waiting", 2)];
    paintMain(false);
    const lane = document.querySelector('.lane[data-lane="next"] .lane-cards');
    const next = [...lane.children].map((node) => node.classList.contains("lane-batch") ? "line " + node.dataset.batch
      : node.dataset.batch + " " + node.dataset.title + " (" + node.querySelector(".task-status")?.textContent + ", " + node.querySelector(".task-status")?.dataset.tip + ")");
    const start = Boolean(document.getElementById("start-next"));
    const tile = (task) => { const drawn = taskTile(task); return drawn.querySelector(".task-status")?.textContent ?? ""; };
    const atWork = { ...board.tasks.at(-1), lane: "in_progress", directed: "working", batch: null, stage: "running", card_id: "check-agent" };
    const owners = { ...atWork, directed: "owner", stage: "your_turn" };
    return { next, start, working: [laneName(atWork), tile(atWork) !== "Queued by the Director"], owner: [laneName(owners), tile(owners)] };
  })()`);
  check("the round's check waits in Next as a batch of its own, after the card it sent back, both queued by the Director",
    JSON.stringify(checking.next) === JSON.stringify(["1 Receipt layout (Queued by the Director, Batch 1)", "line 2", "2 Check: Refuse big coupons, Receipt layout (Queued by the Director, Batch 2)"]) && !checking.start,
    JSON.stringify(checking));
  check("at work the check is in In progress, and with the owner it reads Yours to review in In review",
    JSON.stringify(checking.working) === JSON.stringify(["In progress", true]) && JSON.stringify(checking.owner) === JSON.stringify(["In review", "Yours to review"]), JSON.stringify(checking));
  await sleep(300);
  await shot("director-check");
  await run("board.asking = false; navigate('home'); true");

  // On phones of every width: a plan with its Director, above the box and in its sheet. The demo's Director proceeds it
  // 28 seconds after the demo opens, so it comes first.
  await cdp("Emulation.setTouchEmulationEnabled", { enabled: true, maxTouchPoints: 5 });
  try {
    await sizePhone(360, 780);
    await openDemo();
    await until("state.phone === true", "the App on a narrow phone");
    // The demo starts afresh, with new ids.
    const ids = await run(`(() => {
      const lead = state.cards.find((card) => card.project_name === "Admin Dashboard" && isDirector(card) && card.stage !== "history");
      return { lead: lead.id, agent: state.cards.find((card) => card.spawned_by === lead.id && card.stage !== "history").id };
    })()`);
    await run(`openCard(${JSON.stringify(ids.agent)}); true`);
    await until(`state.detail?.card.id === ${JSON.stringify(ids.agent)} && !state.detail.shown && Boolean(document.getElementById("held-with"))`, "the held plan on a phone");
    await sleep(500);
    for (const [width, height] of PHONES) {
      await sizePhone(width, height);
      await sleep(250);
      const found = await misfits("#plan-panel");
      const bar = await run(`(() => {
        const chip = document.getElementById("held-with"), box = (id) => document.getElementById(id).getBoundingClientRect();
        const line = document.querySelector("#plan-panel .plan-bar-open").getBoundingClientRect();
        return { says: chip.textContent, holder: chip.dataset.holder, label: chip.getAttribute("aria-label"), tip: chip.dataset.tip, beside: box("held-with").top < line.bottom && box("held-with").left >= line.right - 1,
          gist: Math.round(box("plan-gist").width), proceed: box("proceed").left >= 0 && box("proceed").right <= innerWidth && box("proceed").bottom <= innerHeight && box("proceed").top >= line.bottom - 1 };
      })()`);
      check(`at ${width} wide the held plan's bar reads With Director beside its first line, with Proceed on screen under it`,
        allFit(found) && bar.says === "With Director" && bar.beside && bar.proceed && bar.gist >= 80, JSON.stringify({ found, bar }));
      check(`and at ${width} its label and its tooltip have the Director's whole name`,
        bar.holder === "Admin Dashboard Director" && bar.label === "With Admin Dashboard Director" && bar.tip.startsWith("Admin Dashboard Director "), JSON.stringify(bar));
      if (width !== 390) await shot(`plan-held-bar-${width}`);
    }
    await run(`document.querySelector("#plan-panel .plan-bar-open").click(); true`);
    await until(`Boolean(document.querySelector('#ask-sheet [data-action="held"]'))`, "the held plan's sheet on a phone");
    await sleep(500);
    for (const [width, height] of PHONES) {
      await sizePhone(width, height);
      await sleep(250);
      await run(`document.querySelector(".sheet").scrollTop = document.querySelector(".sheet").scrollHeight; true`);
      const found = await misfits("#ask-sheet .plan-actions");
      const acts = await run(`[...document.querySelectorAll("#ask-sheet .plan-actions > *")].map((node) => { const box = node.getBoundingClientRect(); return { name: node.dataset.action, on: box.top >= 0 && box.bottom <= innerHeight }; })`);
      check(`at ${width} wide its sheet has whom it is with and all four buttons, whole and inside it`,
        allFit(found) && acts.map(({ name }) => name).join() === "held,cancel-plan,later,schedule,proceed" && acts.every(({ on }) => on), JSON.stringify({ found, acts }));
      if (width === 360) await shot("plan-held-sheet-360");
    }
    await run("closeSheet(); true");
    await sleep(400);
    await run("closeCard(); true");
    await until(`!state.openCard && Boolean(document.querySelector("#projects .home-row"))`, "Home after the held plan");
    await sizePhone(360, 780);
    await sleep(400);

    // A card another agent asks for, with a note as long as a note can be, on the narrowest phone: the user sees the whole
    // of it before pressing anything. Nothing cuts it, and what it is on scrolls to its last word and every answer.
    const opening = "Put this card on the board, as Storefront asks?\n\nThe export stops at row 100\n\n";
    const note = `${(opening + "Filter the orders by country, export them and count the rows in the file. ".repeat(20)).slice(0, 999)}.`;
    const long = { ...request, id: "card-request-long", questions: [{ ...request.questions[0], question: note }] };
    await askOn(ids.lead, long);
    try {
      await run("loadAll(); true");
      const row = `#projects .home-row[data-card="${ids.lead}"]`;
      await until(`Boolean(document.querySelector('${row} [data-action="answer"]'))`, "the card request on a phone's Home");
      /** How the note stands in `holder`, on the page that scrolls it, and what can be reached at its foot. */
      const reading = (holder, scroller) => run(`(() => {
        const holder = document.querySelector(${JSON.stringify(holder)}), page = document.querySelector(${JSON.stringify(scroller)}), text = holder.querySelector(".question-text");
        const bar = document.getElementById("tabbar"), style = getComputedStyle(text), inSheet = Boolean(page.closest(".sheet"));
        const foot = () => Math.min(page.getBoundingClientRect().bottom, inSheet || getComputedStyle(bar).display === "none" ? innerHeight : bar.getBoundingClientRect().top);
        const inSight = (box) => box.top >= page.getBoundingClientRect().top - 1 && box.bottom <= foot() + 1 && box.left >= 0 && box.right <= innerWidth;
        // The first words of the note, where they are when it opens.
        const words = document.createRange();
        words.setStart(text.firstChild, 0);
        words.setEnd(text.firstChild, 8);
        page.scrollTop = 0;
        const first = inSight(words.getBoundingClientRect());
        const cut = text.scrollHeight > text.clientHeight + 1 || text.scrollWidth > text.clientWidth + 1 || style.webkitLineClamp !== "none" || style.maxHeight !== "none" || /(auto|scroll|hidden|clip)/.test(style.overflowY);
        page.scrollTop = page.scrollHeight;
        const options = [...holder.querySelectorAll(".question-option")];
        const reached = [options.at(-1), holder.querySelector(".question-other"), holder.querySelector('[data-action="skip"]')].map((node) => inSight(node.getBoundingClientRect()));
        page.scrollTop = 0;
        return { text: text.textContent, size: style.fontSize, first, cut, options: options.length, reached };
      })()`);
      const told = (seen) => seen.text === note && note.length === 1000 && !seen.cut && seen.options === 3;
      await run(`openCard(${JSON.stringify(ids.lead)}); true`);
      await until(`state.detail?.card.id === ${JSON.stringify(ids.lead)} && !state.detail.shown && Boolean(document.querySelector("#question-panel .question-text"))`, "the card request in its conversation on a phone");
      await sleep(500);
      const opens = await run(`document.querySelector(".card-body").scrollTop`);
      const talk = await reading("#question-panel", ".card-body");
      check("on a phone a conversation shows the whole note of 1,000 characters, uncut, with its three options", told(talk), JSON.stringify({ ...talk, text: talk.text.length }));
      check("it opens at the note's first line, and scrolls until the last option, Other and Skip are clear of the tab bar", opens === 0 && talk.first && talk.reached.every(Boolean), JSON.stringify({ opens, ...talk, text: talk.text.length }));
      check("a long note reads as text, smaller than a short question", talk.size === "16px", talk.size);
      await shot("card-request-phone-360-top");
      const keeps = await run(`(() => {
        const page = document.querySelector(".card-body");
        page.scrollTop = Math.round((page.scrollHeight - page.clientHeight) / 2);
        const from = page.scrollTop;
        paintDetail();
        const painted = page.scrollTop;
        // The panel itself made again, as when another agent's reply changes it.
        hosts.composerKey = null;
        paintDetail();
        return { from, painted, again: document.querySelector(".card-body").scrollTop };
      })()`);
      check("drawn again, the conversation stays where it was read", keeps.from > 0 && keeps.painted === keeps.from && keeps.again === keeps.from, JSON.stringify(keeps));
      await run(`document.querySelector(".card-body").scrollTop = document.querySelector(".card-body").scrollHeight; true`);
      await sleep(200);
      await shot("card-request-phone-360-foot");
      await run("closeCard(); true");
      await until(`!state.openCard && Boolean(document.querySelector('${row} [data-action="answer"]'))`, "Home with the card request");
      await sleep(400);
      await run(`document.querySelector('${row} [data-action="answer"]').click(); true`);
      await until(`Boolean(document.querySelector("#ask-sheet .question-text"))`, "the card request's sheet on a phone");
      await sleep(500);
      const sheetOpens = await run(`document.querySelector(".sheet").scrollTop`);
      const inSheet = await reading("#ask-sheet", ".sheet");
      check("the sheet from Home shows the whole note too, uncut, with its three options", told(inSheet), JSON.stringify({ ...inSheet, text: inSheet.text.length }));
      check("it opens at the note's first line as well, and scrolls to the last option, Other and Skip", sheetOpens === 0 && inSheet.first && inSheet.reached.every(Boolean), JSON.stringify({ sheetOpens, ...inSheet, text: inSheet.text.length }));
    } finally {
      await unask();
    }
    await sleep(400);
    await checkSteps("on a phone", "step-phone-360");
    await sleep(400);

    // The board's rows at 360: the Director's longest words are short, so the title keeps the room, with the whole of them
    // in the label and the tooltip. The board's own looks are held while its cards are the check's.
    await run(`(() => { chooseBoardProjectQuietly(${pid}); navigate("board"); return true; })()`);
    await until(`board.tasks !== null && !board.asking && board.projectId === ${pid} && Boolean(document.querySelector(".lane"))`, "the board on a narrow phone");
    const said = await run(`(() => {
      board.asking = true;
      const card = (id, title, lane, directed, extra) => ({ id, project_id: ${pid}, title, lane, directed, brief: "# " + title + "\\n\\n- " + title + ".", notes: [], position: 900, card_id: null, stage: null, ...extra });
      board.tasks = [card("row-1", "Refuse a coupon larger than the order", "in_progress", "owner"), card("row-2", "Receipt layout for long orders", "next", "waiting", { batch: 1 }),
        card("row-3", "Totals on the receipt and in the export", "todo", null, { briefing: true })];
      paintMain(false);
      return Object.fromEntries([...document.querySelectorAll(".task")].map((tile) => {
        const status = tile.querySelector(".task-status"), word = status.querySelector(".truncate");
        return [tile.dataset.task, { title: Math.round(tile.querySelector(".task-title").getBoundingClientRect().width), says: status.textContent, whole: word.scrollWidth <= word.clientWidth + 1, label: status.getAttribute("aria-label"), tip: status.dataset.tip }];
      }));
    })()`);
    check("on a phone the board's rows read To review, Queued and Briefing, whole, and their titles keep the room",
      JSON.stringify(["row-1", "row-2", "row-3"].map((id) => said[id]?.says)) === JSON.stringify(["To review", "Queued", "Briefing"]) && Object.values(said).every(({ title, whole }) => title >= 150 && whole), JSON.stringify(said));
    check("and say it in full in their label and their tooltip, before the batch",
      JSON.stringify(["row-1", "row-2", "row-3"].map((id) => [said[id]?.label, said[id]?.tip]))
        === JSON.stringify([["Yours to review", "Yours to review"], ["Queued by the Director", "Queued by the Director. Batch 1"], ["Writing the brief…", "Writing the brief…"]]), JSON.stringify(said));
    await sleep(300);
    await shot("board-status-360");
    await run("board.asking = false; navigate('home'); true");
  } finally {
    await cdp("Emulation.setTouchEmulationEnabled", { enabled: false });
    await cdp("Emulation.clearDeviceMetricsOverride");
  }

  // On a phone the Director is the first row of its project, and its sheet fits the screen.
  await cdp("Emulation.setDeviceMetricsOverride", { width: 411, height: 923, deviceScaleFactor: 2.625, mobile: true });
  await cdp("Emulation.setTouchEmulationEnabled", { enabled: true, maxTouchPoints: 5 });
  try {
    await openDemo();
    await until("state.phone === true", "the App on a phone");
    await run(`invoke("set_director", { projectId: ${pid}, on: true }).then(() => loadAll()).then(() => true)`);
    await until(`state.cards.some((card) => card.project_id === ${pid} && card.role === "director" && card.stage !== "history")`, "the Director on a phone");
    const rows = await run(`phoneTiles(state.projects.find((one) => one.id === ${pid})).filter((tile) => !tile.work).map((tile) => agentLabel(tile.card))`);
    check("on a phone it is its project's first row, by the project's name", rows[0] === `${project.name} Director` && !rows.slice(1).some((name) => name.endsWith("Director")), JSON.stringify(rows));
    await run(`openCardFacts(state.projects.find((one) => one.id === ${pid})); true`);
    await until("Boolean(document.getElementById('card-controls'))", "the phone's sheet");
    await sleep(450);
    const past = await run("[...document.querySelectorAll('.sheet *')].filter((node) => node.offsetParent !== null && node.getBoundingClientRect().right > innerWidth + 1).map((node) => node.id || node.className || node.tagName).slice(0, 4)");
    check("on a phone the project's sheet fits the screen", past.length === 0, JSON.stringify(past));
    await shot("director-phone-sheet");
    await run("closeSheet(); true");
    // Its board opens from More while the bar talks to it, with the tools and the bar in view.
    const phoneDirector = await run(`state.cards.find((card) => card.project_id === ${pid} && card.role === "director" && card.stage !== "history").id`);
    await run(`selectProject(${JSON.stringify(phoneDirector)}); true`);
    await run("document.getElementById('nav-more').click(); true");
    await until("Boolean(document.getElementById('nav-whiteboard'))", "More's sheet");
    await sleep(500);
    await run("document.getElementById('nav-whiteboard').click(); true");
    await until(`state.view === 'whiteboard' && wb.loaded === ${JSON.stringify(phoneDirector)} && !document.querySelector('.scrim')`, "the Director's whiteboard from More");
    await sleep(500);
    const phoneBoard = await run(`(() => {
      const tools = document.getElementById('wb-tools').getBoundingClientRect(), stage = document.getElementById('wb-stage').getBoundingClientRect();
      const bar = document.getElementById('tabbar'), barTop = bar && !bar.hidden ? bar.getBoundingClientRect().top : innerHeight;
      return { agent: document.getElementById('wb-agent').textContent, tools: tools.right <= innerWidth + 1 && tools.left >= -1 && tools.height > 0, stage: stage.bottom <= barTop + 1,
        bar: Boolean(bar && !bar.hidden), notice: !document.getElementById('wb-notice').hidden };
    })()`);
    check("on a phone, More → Whiteboard shows the Director's board, with the tools and the bar in view",
      phoneBoard.agent === `${project.name} Director` && phoneBoard.tools && phoneBoard.stage && phoneBoard.bar && !phoneBoard.notice, JSON.stringify(phoneBoard));
    await shot("director-whiteboard-phone");
    // Move to History on a phone: the one word in its conversation's bar, and the fresh one opens in its place.
    await run("navigate('home'); true");
    const lead = await run(`state.cards.find((card) => card.project_name === "Admin Dashboard" && isDirector(card) && card.stage !== "history").id`);
    await openToMove(lead);
    await typeInto("message", HALF);
    await sleep(500);
    check("on a phone Move to History shows whole in the Director's bar", (await uncut("close-card")) === true);
    await shot("director-move-to-history-phone");
    const next = await startOver(lead);
    const fresh = await shows();
    check("on a phone it opens a fresh Director with nothing said, no button, and the message box with what was half typed",
      next.grey === true && fresh.name === "Admin Dashboard Director" && fresh.messages === 0 && fresh.lines === 0 && !fresh.close && fresh.says === null && fresh.to === next.id && fresh.box === HALF, JSON.stringify({ next, fresh }));
    await sleep(500);
    await shot("director-fresh-phone");
    await run(`openCard(${JSON.stringify(lead)}); true`);
    await until(`state.openCard === ${JSON.stringify(lead)} && !state.detail.shown && Boolean(document.getElementById("director-replaced"))`, "the old conversation on a phone");
    const kept = await shows();
    check("on a phone the old one reads that its Director has a newer conversation, whole and with no box",
      kept.says === "Admin Dashboard Director has a newer conversation" && kept.box === null && !kept.close && kept.messages > 0 && (await uncut("director-replaced")) === true, JSON.stringify(kept));
    await sleep(500);
    await shot("director-replaced-phone");
    await run("closeCard(); true");
  } finally {
    await cdp("Emulation.setTouchEmulationEnabled", { enabled: false });
    await cdp("Emulation.clearDeviceMetricsOverride");
  }
};

// Holds the demo's stories, the steps its agents take by themselves from 18 seconds on, until a check has one happen.
// While `holding` is a time in milliseconds, a step that comes after just that is held too, such as an agent's answer.
const HELD_STORIES = `(() => {
  const real = window.setTimeout;
  window.heldSteps = [];
  window.holding = null;
  window.setTimeout = (step, ms = 0, ...rest) => {
    if (ms < 18000 && ms !== window.holding) return real(step, ms, ...rest);
    window.heldSteps.push({ ms, step: () => step(...rest) });
    // No timer has this id, so clearing it stops nothing else.
    return 0;
  };
})();`;

/**
 * Everything that waits for the user in one place. A Director's decision stays above the box however much is said, until
 * it is settled, and a message says which one was on screen. Decisions lists all that waits, over every project, decides
 * each kind right there, and keeps what was settled, to look up or change, with the secrets under a tab of their own.
 */
checks.decisions = async () => {
  const scripts = [];
  for (const source of [FIXTURE, HELD_STORIES]) scripts.push((await cdp("Page.addScriptToEvaluateOnNewDocument", { source })).result.identifier);
  const DATABASE = "Which database should the order reports read from?";
  const COLUMNS = "Which columns should the Excel export have?";
  const same = (one, other) => JSON.stringify(one) === JSON.stringify(other);
  /** Has a step of the demo's own stories happen now, by the seconds it comes after. */
  const story = (seconds) => run(`heldSteps.filter(({ ms }) => ms === ${seconds * 1000}).forEach(({ step }) => step()); true`);
  /** Whether something comes to hold within `ms`, for what the page learns a moment later. Unlike `until`, the check goes on without it. */
  const holds = async (expression, ms = 8000) => {
    for (const started = Date.now(); Date.now() - started < ms; await sleep(100)) if (await run(expression)) return true;
    return false;
  };
  /** Until nothing slides or fades any more, so the page can be measured. What repeats, such as an orb's breath, goes on. */
  const atRest = () => holds("document.getAnimations().every((one) => one.playState !== 'running' || one.effect.getComputedTiming().endTime === Infinity)");
  /** Reads every conversation again, and is done once the page shows it. */
  const readAgain = () => run("loadAll().then(() => true)");
  const waits = () => run("waitingCount()");
  const badge = () => run("document.querySelector('#nav-decisions .badge')?.textContent ?? '0'");
  const sent = () => run("window.instructions");
  const tap = async (selector) => {
    const [x, y] = await middleOf(selector);
    await cdp("Input.dispatchMouseEvent", { type: "mousePressed", x, y, button: "left", buttons: 1, clickCount: 1 });
    await cdp("Input.dispatchMouseEvent", { type: "mouseReleased", x, y, button: "left", buttons: 0, clickCount: 1 });
  };
  const click = (selector) => run(`document.querySelector(${JSON.stringify(selector)}).click(); true`);
  /** The conversations and the decisions this check is about, whose ids are new each time the demo opens. */
  const known = () => run(`(() => {
    const lead = state.cards.find((card) => isDirector(card) && card.stage !== "history");
    const titled = (title) => state.cards.find((card) => card.title === title);
    const [database, columns] = [${JSON.stringify(DATABASE)}, ${JSON.stringify(COLUMNS)}].map((question) => lead.decisions.find((one) => one.question === question));
    return { lead: lead.id, agent: titled("Export orders as a spreadsheet").id, database: database.id, columns: columns.id, task: columns.card,
      coupon: titled("Clearer message when a coupon has expired").id, dark: titled("Dark mode for the settings screen").id, notifications: titled("Push notifications when an order ships").id };
  })()`);
  const open = async (id, ready) => {
    await run(`openCard(${JSON.stringify(id)}); true`);
    await until(`state.detail?.card.id === ${JSON.stringify(id)} && !state.detail.shown && Boolean(document.querySelector(${JSON.stringify(ready)}))`, `a conversation with ${ready}`);
    await atRest();
  };
  /** What is above the box of the conversation open. */
  const panel = () => run(`(() => {
    const panel = document.getElementById("question-panel");
    if (!panel) return null;
    const options = [...panel.querySelectorAll("button.question-option")];
    return { ask: panel.dataset.ask, folded: "folded" in panel.dataset, text: (panel.querySelector(".question-text") ?? document.getElementById("question-gist")).textContent,
      count: document.getElementById("ask-count")?.textContent ?? null, next: Boolean(document.getElementById("ask-next")), skip: Boolean(document.getElementById("question-skip")),
      other: Boolean(document.getElementById("question-other")), options: options.map((option) => option.querySelector(".option-text").textContent),
      marks: options.map((option) => option.querySelector(".option-mark")?.textContent ?? ""), asker: panel.querySelector(".asked-for")?.textContent ?? null,
      about: [...document.querySelectorAll("#question-about > *")].map((part) => part.textContent) };
  })()`);
  const said = () => run("state.detail.messages.filter((message) => message.role === 'project_agent').length");
  /** Waits until the Director has answered once more than `before` times and its turn is over. */
  const answered = (before) => until(`state.detail.card.stage === "your_turn" && state.detail.messages.filter((message) => message.role === "project_agent").length > ${before}`, "the Director's answer", 15000);
  /** Waits until a conversation that is not open has worked on a message and rests again. */
  const rested = async (id) => {
    const stage = `state.cards.find((card) => card.id === ${JSON.stringify(id)}).stage`;
    await until(`["queued", "running"].includes(${stage})`, "the Director at work");
    await until(`${stage} === "your_turn"`, "the Director at rest", 15000);
  };
  const both = async (name) => {
    for (const theme of ["light", "dark"]) {
      await run(`appearance.set("${theme}"); true`);
      await sleep(300);
      await shot(`${name}-${theme}`);
    }
    await run('appearance.set("light"); true');
  };
  try {
    // ---- Home and the conversation -----------------------------------------------------
    await sizeWindow(1400, 820);
    await openDemo({ decisions: true });
    let ids = await known();
    const tile = `.hub .agent[data-card="${ids.lead}"]`;
    const onHome = () => run(`(() => {
      const tile = document.querySelector('${tile}');
      return tile && { state: tile.dataset.state, status: tile.querySelector(".status-text").textContent, line: tile.querySelector(".card-words").textContent,
        acts: [...tile.querySelectorAll(".card-answers button")].map((button) => [button.textContent, button.classList.contains("primary")]) };
    })()`);
    await until(`Boolean(document.querySelector('${tile} .card-answers button'))`, "the Director's decision on Home");
    const home = await onHome();
    check("a Director's card on Home shows its oldest decision, with the answer it recommends in blue",
      home.state === "asking" && home.status.startsWith("Waiting for you") && home.line === DATABASE && same(home.acts, [["Postgres", true], ["SQLite", false]]), JSON.stringify(home));
    check("Decisions counts all that waits, two decisions, a question and a plan, and Home counts nothing",
      (await waits()) === 4 && (await badge()) === "4" && (await run("document.querySelector('#nav-home .badge') === null")) === true, `${await waits()} ${await badge()}`);
    await sleep(900);
    await shot("decisions-home");

    await click(`${tile} [data-action="open"]`);
    await until(`state.openCard === ${JSON.stringify(ids.lead)} && !state.detail?.shown && Boolean(document.querySelector("#question-panel"))`, "the Director's conversation");
    await atRest();
    const first = await panel();
    check("Details opens the conversation with that decision above the box, the first of two, without Skip",
      first.text === DATABASE && first.count === "1 of 2" && first.next && !first.skip && first.other && same(first.options, ["Postgres", "SQLite"]), JSON.stringify(first));
    check("the first option says Recommended, and nothing is said of a board card where it has none", same(first.marks, ["Recommended", ""]) && first.about.length === 0, JSON.stringify(first));
    check("Recommended stands at the option's right end", await run(`(() => {
      const mark = document.querySelector("#question-panel .option-mark").getBoundingClientRect(), option = document.querySelector("#question-option-1").getBoundingClientRect();
      return mark.right <= option.right && option.right - mark.right <= 24 && mark.left > option.left + option.width / 2;
    })()`));

    // Typed, while the Director works, and after its answer: the decision stays where it is. The answer, five seconds
    // after the words in the demo, is held until its work has been looked at.
    const words = "How much work would switching later be?";
    let before = await said();
    await run("window.instructions = []; window.holding = 5000; true");
    await typeInto("message", words);
    await click("#send");
    await until("window.instructions.length === 1", "the message on its way");
    const [typed] = await sent();
    check("a message says which decision is on screen, on a line of its own after the words", typed.action === "message" && typed.cardId === ids.lead && typed.text === `${words}\n\n(About ${ids.database}.)`, JSON.stringify(typed));
    await until("state.detail.card.stage === 'running' && Boolean(document.querySelector('.message.live .agent-steps')?.textContent)", "the Director's steps");
    await run("window.holding = null; true");
    // The orbs follow what its machine says of its work, which is read apart from its conversation.
    await holds(`["thinking", "working"].includes(orbState(state.detail.card)) && ["thinking", "working"].includes(document.querySelector('.menu-agent[data-card="${ids.lead}"] .mini-orb').dataset.mood)`);
    const working = await run(`(() => {
      const entry = document.querySelector('.menu-agent[data-card="${ids.lead}"]'), talk = document.querySelector(".messages").textContent;
      return { stop: Boolean(document.getElementById("stop")), orb: orbState(state.detail.card), mood: entry.querySelector(".mini-orb").dataset.mood, bold: entry.classList.contains("waiting"),
        shown: talk.includes(${JSON.stringify(words)}), line: talk.includes("(About") };
    })()`);
    check("while the Director works the decision stays, with Stop there and its steps running", (await panel())?.text === DATABASE && working.stop, JSON.stringify(working));
    check("its orbs show the work, not that it waits, and the side menu keeps its name bold", ["thinking", "working"].includes(working.orb) && working.mood !== "yours" && working.bold, JSON.stringify(working));
    check("the message shows in the conversation without that line", working.shown && !working.line, JSON.stringify(working));
    await both("decisions-working");
    await story(5);
    await answered(before);
    // Its machine's word that the work is over comes up to two seconds after the answer.
    const yours = await holds("orbState(state.detail.card) === 'yours'");
    check("after its answer its orb waits for the user", yours, JSON.stringify(await run("({ orb: orbState(state.detail.card), stage: state.detail.card.stage, working: liveOf(state.detail.card)?.working ?? null })")));
    check("and the decision is still there", (await panel())?.text === DATABASE, JSON.stringify(await panel()));
    check("and nothing in the conversation has the line", (await run("document.querySelector('.messages').textContent.includes('(About')")) === false, await run("document.querySelector('.messages').textContent.match(/.{0,80}\\(About.{0,60}/)?.[0] ?? ''"));

    // A recording goes the same way, the line before its note.
    before = await said();
    await run('localStorage.setItem("unimatrix.answers-aloud-offered", "1"); window.instructions = []; true');
    await tap("#dock-orb");
    await until("recording.active && recording.samples >= 24000", "a second and a half recorded");
    await tap("#dock-orb");
    await until("window.instructions.length === 1", "the recording's words", 15000);
    const [spoken] = await sent();
    check("a recording says it too, before the note that it was transcribed",
      spoken.text === `Also show it in the order confirmation email.\n\n(About ${ids.database}.)\n\n${await run("TRANSCRIBED_NOTE")}`, JSON.stringify(spoken));
    await answered(before);
    await readAgain();
    check("and the decision stays through that as well", (await panel())?.text === DATABASE, JSON.stringify(await panel()));

    // Three at once: what another agent asks the Director for is one of them, and another agent can be who a decision is for.
    await run(`(() => {
      const request = { id: "card-request", kind: "question", questions: [{ id: "0", header: "", multiple: false, question: "Put this card on the board, as Storefront asks?",
        options: ["Put it on the board", "No"].map((label) => ({ label, description: "" })) }] };
      const asked = (card) => card?.id !== ${JSON.stringify(ids.lead)} ? card
        : { ...card, ask: request, decisions: card.decisions.map((one) => one.question === ${JSON.stringify(COLUMNS)} ? { ...one, asker: "Billing" } : one) };
      window.fixture = { cards: (cards) => cards.map(asked), card: (detail) => ({ ...detail, card: asked(detail.card) }) };
      loadAll();
      return true;
    })()`);
    await until('document.getElementById("ask-count")?.textContent === "2 of 3"', "a third thing that waits");
    check("with something else asked meanwhile, the one on screen stays there", (await panel()).text === DATABASE);
    await click("#ask-next");
    const third = await panel();
    check("Next turns to the next, with its board card, what waits on it, and whom it is asked for",
      third.text === COLUMNS && third.count === "3 of 3" && same(third.about, [ids.task.title, "Its brief, and the help page"]) && third.asker === "for Billing" && same(third.marks, ["Recommended", ""]), JSON.stringify(third));
    check("Next keeps the focus, so it can be pressed again", (await run('document.activeElement?.id')) === "ask-next");
    await both("decisions-three");
    await click("#question-hide");
    const folded = await panel();
    check("Hide folds it to one line that keeps the count and Next", folded.folded && folded.text === COLUMNS && folded.count === "3 of 3" && folded.next, JSON.stringify(folded));
    await both("decisions-folded");
    await click("#ask-next");
    const wrapped = await panel();
    check("Next goes from the last to the first, and what was folded stays folded", wrapped.folded && wrapped.count === "1 of 3" && wrapped.ask === "card-request", JSON.stringify(wrapped));
    await click("#question-show");
    check("the Director's own question is one of them, with Skip as ever", (await panel()).skip === true);
    await click("#ask-next");
    check("opened once, they are all open again", same([(await panel()).folded, (await panel()).text], [false, DATABASE]), JSON.stringify(await panel()));
    await run("window.fixture = null; loadAll(); true");
    await until('document.getElementById("ask-count")?.textContent === "1 of 2"', "the two decisions alone");

    // What it is about opens on its board, and the message follows the one on screen.
    await click("#ask-next");
    check("a message is about the one turned to", (await run(`aboutDecision(${JSON.stringify(ids.lead)})`)) === ids.columns);
    await click('#question-about [data-action="decision-card"]');
    await until('Boolean(document.getElementById("task-sheet"))', "the board card's sheet");
    check("the board card's title opens its sheet over the conversation", (await run('document.getElementById("task-sheet").dataset.task')) === ids.task.id && (await run("state.openCard")) === ids.lead);
    await run("closeSheet(); closeCard(); navigate('home'); true");
    await until(`document.querySelector('${tile} .card-words')?.textContent === ${JSON.stringify(COLUMNS)}`, "Home showing the one turned to");
    check("Home's card shows that one, with Answer where its options are long", same((await onHome()).acts, [["Answer", true]]), JSON.stringify(await onHome()));

    // From Home's box a message is about the one its card shows. From any other page it is about none.
    await run(`selectProject(${JSON.stringify(ids.lead)}); window.instructions = []; true`);
    await typeInto("message", "Which is safer?");
    await click("#send");
    await until("window.instructions.length === 1", "the message from Home");
    check("a message from Home is about the decision on the Director's card", (await sent())[0].text === `Which is safer?\n\n(About ${ids.columns}.)`, JSON.stringify(await sent()));
    await rested(ids.lead);
    await run("navigate('board'); window.instructions = []; true");
    await until("state.view === 'board' && Boolean(document.getElementById('message'))", "the Board");
    await typeInto("message", "Is anything late?");
    await click("#send");
    await until("window.instructions.length === 1", "the message from the Board");
    check("a message from another page is about none", (await sent())[0].cardId === ids.lead && (await sent())[0].text === "Is anything late?", JSON.stringify(await sent()));
    await rested(ids.lead);
    await open(ids.dark, "#question-panel");
    check("nor is one while an agent's own question is on screen", (await run(`aboutDecision(${JSON.stringify(ids.dark)})`)) === null && (await panel()).skip === true);

    // Words that settle one: it goes, the next shows, and the line that says so stays in the conversation.
    await open(ids.lead, "#question-panel");
    await click("#ask-next");
    before = await said();
    const counted = await waits();
    await typeInto("message", "Go with Postgres");
    await click("#send");
    await answered(before);
    await until(`!document.getElementById("ask-count")`, "the decision settled in words");
    const settled = await run(`api("GET", "/v1/decisions")`);
    check("words that settle one take it off, and the other one shows", (await panel()).text === COLUMNS, JSON.stringify(await panel()));
    check("and the number falls by one", await holds(`waitingCount() === ${counted - 1} && document.querySelector('#nav-decisions .badge')?.textContent === "${counted - 1}"`), `${await waits()} ${await badge()}`);
    check("it is kept as said, with its line in the conversation", settled[0].question === DATABASE && settled[0].answer === "Postgres" && settled[0].how === "words"
      && (await run(`document.querySelector(".messages").textContent.includes("Decided: \\u201c${DATABASE}\\u201d Postgres.")`)) === true, JSON.stringify(settled[0]));

    // Home's Answer opens a sheet that is about that one decision: something else asked leaves it, and it goes with the decision.
    await run("closeCard(); navigate('home'); true");
    await until(`Boolean(document.querySelector('${tile} [data-action="answer"]'))`, "Answer on Home");
    await click(`${tile} [data-action="answer"]`);
    await until(`document.getElementById("ask-sheet")?.dataset.ask === ${JSON.stringify(ids.columns)}`, "the decision's sheet");
    check("its sheet has the decision whole, without Skip", (await run(`(() => { const sheet = document.getElementById("ask-sheet"); return sheet.querySelector(".question-text").textContent === ${JSON.stringify(COLUMNS)} && !sheet.querySelector('[data-action="skip"]') && Boolean(sheet.querySelector('[data-action="decision-card"]')); })()`)) === true);
    await run(`(() => {
      const asked = (card) => card?.id !== ${JSON.stringify(ids.lead)} ? card : { ...card, ask: { id: "another", kind: "question", questions: [{ id: "0", header: "", multiple: false, question: "Anything else?", options: [{ label: "No", description: "" }] }] } };
      window.fixture = { cards: (cards) => cards.map(asked) };
      return true;
    })()`);
    await until(`loadAll(), state.cards.find((card) => card.id === ${JSON.stringify(ids.lead)}).ask?.id === "another"`, "something else asked");
    await readAgain();
    check("something else asked leaves the sheet as it is", (await run('document.getElementById("ask-sheet")?.dataset.ask')) === ids.columns);
    await run(`invoke("send_instruction", { cardId: ${JSON.stringify(ids.lead)}, action: "answer", text: ${JSON.stringify(JSON.stringify({ ask: ids.columns, answers: [{ question: "0", answer: "Whatever the user ticks" }] }))} }).then(() => { window.fixture = null; loadAll(); return true; })`);
    await until('!document.getElementById("ask-sheet")', "the sheet gone once the decision was settled on another device");
    check("settled on another device, its sheet closes and the number falls", await holds(`waitingCount() === ${counted - 2}`), String(await waits()));

    // Picks in the conversation: each takes that one off alone, and leaves the Director as it was.
    await reloadDemo({ decisions: true });
    ids = await known();
    await open(ids.lead, "#question-panel");
    await run("window.instructions = []; true");
    const quiet = await run("({ stage: state.detail.card.stage, messages: state.detail.messages.length })");
    const greyed = await run(`(() => {
      document.querySelector("#question-option-1").click();
      return [...document.querySelectorAll("#question-panel button.question-option")].map((option) => option.disabled && option.getAttribute("aria-busy") === "true");
    })()`);
    check("a pick greys its options at once", same(greyed, [true, true]), JSON.stringify(greyed));
    await until(`document.getElementById("question-panel")?.dataset.ask === ${JSON.stringify(ids.columns)}`, "the next decision");
    const picked = await run("({ stage: state.detail.card.stage, messages: state.detail.messages.length })");
    check("a pick is the answer to that decision alone, and the next one shows",
      same((await sent()).map(({ action, cardId, text }) => [action, cardId, text]), [["answer", ids.lead, JSON.stringify({ ask: ids.database, answers: [{ question: "0", answer: "Postgres" }] })]])
      && (await panel()).count === null && !(await panel()).next, JSON.stringify(await sent()));
    check("it starts no turn and says nothing in the conversation", same(picked, quiet), JSON.stringify({ quiet, picked }));
    check("the number falls by one", (await waits()) === 3 && (await badge()) === "3", `${await waits()} ${await badge()}`);
    await typeInto("question-other", "The CSV's, and the order date");
    await press("Enter");
    await until('!document.getElementById("question-panel")', "the last decision settled");
    check("an answer of one's own settles one too", JSON.parse((await sent()).at(-1).text).answers[0].answer === "The CSV's, and the order date" && (await badge()) === "2", JSON.stringify(await sent()));
    await run("closeCard(); navigate('home'); true");
    // Its agent's plan is with it, so its card stays on Home, at rest.
    const quietLead = `.hub .agent[data-card="${ids.lead}"]`;
    await until(`document.querySelector('${quietLead}')?.dataset.state === "ready" && !document.querySelector('${quietLead} .card-answers')`, "the Director's card at rest on Home, which waits for nothing");

    // ---- the page ------------------------------------------------------------------------
    await reloadDemo({ decisions: true });
    ids = await known();
    await story(20);
    await story(32);
    await until("waitingCount() === 6", "everything that can wait");
    const asks = await run(`Object.fromEntries([["permission", ${JSON.stringify(ids.notifications)}], ["secret", ${JSON.stringify(ids.agent)}], ["plan", ${JSON.stringify(ids.coupon)}], ["question", ${JSON.stringify(ids.dark)}]]
      .map(([kind, id]) => [kind, state.cards.find((card) => card.id === id).ask.id]))`);
    const entry = (ask) => `.decision-entry[data-ask="${ask}"]`;
    const page = () => run(`({
      tab: document.querySelector(".decisions-page .segmented .active")?.dataset.value ?? null, tabs: [...document.querySelectorAll(".decisions-page .segmented button")].map((button) => button.textContent),
      groups: [...document.querySelectorAll(".decision-group")].map((group) => [group.querySelector(".section-head").textContent, [...group.querySelectorAll(".decision-entry")].map((one) => one.dataset.kind)]),
      blue: [...document.querySelectorAll(".decision-entry")].map((one) => one.querySelectorAll(".primary").length), entries: document.querySelectorAll(".decision-entry").length })`);
    await run("state.decisionsTab = 'secrets'; true");
    await click("#nav-decisions");
    await until("state.view === 'decisions' && document.querySelectorAll('.decision-entry').length === 6", "Decisions with everything that waits");
    const full = await page();
    check("the menu opens Decisions on what waits, beside what was decided and the secrets", full.tab === "waiting" && same(full.tabs, ["Waiting", "Decided", "Secrets"]), JSON.stringify(full));
    check("all that waits is there by project: the project that waited longest first, and in it the oldest first",
      same(full.groups, [["Mobile App", ["question", "permission"]], ["Storefront", ["plan"]], ["Admin Dashboard", ["decision", "decision", "secret"]]]), JSON.stringify(full.groups));
    check("the menu's number is what the page lists", (await badge()) === "6" && (await waits()) === 6 && full.entries === 6, `${await badge()} ${await waits()} ${full.entries}`);
    check("no entry has two blue buttons", full.blue.every((count) => count <= 1), JSON.stringify(full.blue));
    const entries = await run(`(() => {
      const of = (ask) => document.querySelector('.decision-entry[data-ask="' + ask + '"]');
      const acts = (ask) => [...of(ask).querySelectorAll(".panel-actions button")].map((button) => button.textContent);
      const asks = ${JSON.stringify(asks)};
      return { names: [...document.querySelectorAll(".decision-entry .entry-name")].map((name) => name.textContent), whens: [...document.querySelectorAll(".decision-entry .entry-when")].every((when) => when.textContent),
        talk: [...document.querySelectorAll(".decision-entry .entry-talk")].every((button) => button.textContent === "Talk"),
        plan: acts(asks.plan), lines: of(asks.plan).querySelectorAll(".plan-gist > span").length, permission: acts(asks.permission), secret: acts(asks.secret), question: acts(asks.question),
        decision: acts(${JSON.stringify(ids.database)}), ids: new Set([...document.querySelectorAll(".decisions-page [id]")].map((node) => node.id)).size === document.querySelectorAll(".decisions-page [id]").length };
    })()`);
    check("each says whose it is, since when, and Talk", entries.names.length === 6 && entries.names.at(-2) === "Admin Dashboard Director" && entries.whens && entries.talk, JSON.stringify(entries));
    check("each has what decides it elsewhere: a plan its four, a permission and a secret theirs, a question Skip, and a decision its options alone",
      same(entries.plan, ["Cancel", "Later", "Schedule", "Proceed"]) && entries.lines === 3 && same(entries.permission, ["Deny", "Always", "Allow"]) && same(entries.secret, ["Deny", "Always", "Allow"])
      && same(entries.question, ["Skip"]) && entries.decision.length === 0, JSON.stringify(entries));
    check("no id is on the page twice", entries.ids);
    await both("decisions-page");

    // Talk opens the conversation with that entry on top, and leaves a decision open.
    for (const [kind, ask, card, shown] of [["a decision", ids.columns, ids.lead, "#question-panel"], ["a question", asks.question, ids.dark, "#question-panel"], ["a plan", asks.plan, ids.coupon, "#plan-panel"],
      ["a permission", asks.permission, ids.notifications, "#permission-panel"], ["a secret", asks.secret, ids.agent, "#request-panel"]]) {
      await click(`${entry(ask)} [data-action="talk"]`);
      await until(`state.detail?.card.id === ${JSON.stringify(card)} && !state.detail.shown && Boolean(document.querySelector(${JSON.stringify(shown)}))`, `the conversation of ${kind}`);
      const top = await run(`({ ask: document.querySelector(${JSON.stringify(shown)}).dataset.ask ?? null, count: document.getElementById("ask-count")?.textContent ?? null })`);
      check(`Talk on ${kind} opens its conversation with that on top`, (top.ask === ask || kind === "a plan") && (kind !== "a decision" || top.count === "2 of 2"), JSON.stringify(top));
      if (kind === "a secret") await shot("decisions-secret-conversation");
      await run("closeCard(); true");
      await until("!state.openCard && document.querySelectorAll('.decision-entry').length === 6", "Decisions again");
      await atRest();
    }

    // An answer being typed stays, with its caret, while the list around it changes and the page is painted again.
    const box = `${entry(ids.columns)} .question-other-box`;
    await run(`window.typedIn = document.querySelector(${JSON.stringify(box)}); typedIn.focus(); true`);
    await cdp("Input.insertText", { text: "Both, with" });
    await run("typedIn.setSelectionRange(4, 4); true");
    await story(30);
    await until("document.querySelectorAll('.decision-entry[data-kind=\"plan\"]').length === 2", "another plan on the page");
    await run("paintMain(false); true");
    const kept = await run(`({ same: document.querySelector(${JSON.stringify(box)}) === typedIn, focused: document.activeElement === typedIn, words: typedIn.value, caret: [typedIn.selectionStart, typedIn.selectionEnd] })`);
    check("typing in Other survives a change of the list and a repaint, with its caret", kept.same && kept.focused && kept.words === "Both, with" && same(kept.caret, [4, 4]), JSON.stringify(kept));

    /** Presses what decides an entry, and checks that it shows at once, that the entry goes, and that the number falls by one. */
    const decide = async (name, ask, control) => {
      const count = await waits();
      const grey = await run(`(() => {
        const control = () => document.querySelector(${JSON.stringify(`${entry(ask)} ${control}`)});
        control().click();
        return !control() || (control().disabled && control().getAttribute("aria-busy") === "true");
      })()`);
      await until(`!document.querySelector(${JSON.stringify(entry(ask))})`, `${name} gone from the page`);
      check(`${name} is decided on the page: grey at once, then gone, and the number falls by one`, grey && (await waits()) === count - 1 && (await badge()) === String(count - 1), JSON.stringify({ grey, count, now: await waits(), badge: await badge() }));
    };
    await run("window.instructions = []; typedIn.setSelectionRange(10, 10); true");
    await cdp("Input.insertText", { text: " a choice" });
    const total = await waits();
    await press("Enter");
    await until(`!document.querySelector(${JSON.stringify(entry(ids.columns))})`, "the answer of one's own");
    check("Enter in Other settles the decision with those words", JSON.parse((await sent())[0].text).answers[0].answer === "Both, with a choice" && (await waits()) === total - 1, JSON.stringify(await sent()));
    // What was settled last comes first, by the second.
    await sleep(1200);
    await decide("a decision", ids.database, ".question-option:nth-child(2)");
    await decide("a permission", asks.permission, '[data-action="allow"]');
    await decide("a secret", asks.secret, '[data-action="always"]');
    const second = await run(`document.querySelector('.decision-entry[data-kind="plan"]:not([data-ask="${asks.plan}"])').dataset.ask`);
    await decide("a plan put off", second, '[data-action="later"]');
    await click(`${entry(asks.plan)} [data-action="open-plan"]`);
    await until(`document.getElementById("ask-sheet")?.dataset.ask === ${JSON.stringify(asks.plan)} && Boolean(document.querySelector("#ask-sheet .plan-whole"))`, "the plan whole");
    check("a press on a plan's lines opens it whole", (await run('document.querySelector("#ask-sheet .plan-whole").textContent.includes("app/cart/CouponField.tsx")')) === true);
    await run("closeSheet(); true");
    await decide("a plan", asks.plan, '[data-action="proceed"]');
    await decide("a question", asks.question, ".question-option:nth-child(1)");
    // The question's answer brings that agent's plan, which is cancelled there too.
    await until("document.querySelectorAll('.decision-entry').length === 1", "the plan the answer leads to", 12000);
    await click('.decision-entry [data-action="cancel-plan"]');
    await until('Boolean(document.getElementById("confirm-cancel-plan"))', "whether to cancel it");
    await click("#confirm-cancel-plan");
    await until('Boolean(document.getElementById("no-decisions"))', "nothing left");
    check("with nothing left it says Nothing waiting, and the menu has no number",
      (await run('document.getElementById("no-decisions").textContent')) === "Nothing waiting" && (await badge()) === "0" && (await run('document.querySelectorAll(".empty-state").length')) === 1);
    await both("decisions-empty");

    // Decided: the newest first, each to look up, to change, or to talk over.
    const tab = (value) => click(`.decisions-page .segmented [data-value="${value}"]`);
    const rows = () => run(`[...document.querySelectorAll("#decided .decided-row")].map((row) => ({ id: row.dataset.decision, how: row.dataset.how, tip: row.dataset.tip,
      text: [".title", ".decided-answer", ".decided-place"].map((part) => row.querySelector(part).textContent), when: Boolean(row.querySelector(".decided-when").textContent) }))`);
    await tab("decided");
    await until('document.querySelectorAll("#decided .decided-row").length === 3', "what was decided");
    const decided = await rows();
    check("Decided has a row each, the newest first: the question, the answer, the project and when",
      same(decided.map(({ text }) => text), [[DATABASE, "SQLite", "Admin Dashboard"], [COLUMNS, "Both, with a choice", "Admin Dashboard"], ["Who may export the orders?", "Admins and the support team", "Admin Dashboard"]])
      && decided.every(({ when }) => when), JSON.stringify(decided));
    check("the tooltip says who, and whether it was picked or said", same(decided.map(({ tip }) => tip), ["Picked by Demo", "Picked by Demo", "Said by Demo"]), JSON.stringify(decided));
    const settledSheet = () => run(`(() => {
      const sheet = document.getElementById("decided-sheet");
      return sheet && { text: sheet.querySelector(".question-text").textContent, chosen: [...sheet.querySelectorAll(".question-option.selected .option-text")].map((option) => option.textContent),
        other: sheet.querySelector(".question-other-box")?.value ?? null, own: Boolean(sheet.querySelector(".question-other.selected")), off: [...sheet.querySelectorAll("button.question-option")].every((option) => option.disabled),
        skip: Boolean(sheet.querySelector('[data-action="skip"]')), talk: Boolean(document.getElementById("decided-talk")) };
    })()`);
    await click(`[data-decision="${ids.database}"]`);
    await until('Boolean(document.getElementById("decided-sheet"))', "what was picked");
    const pick = await settledSheet();
    check("a press opens the question with the option chosen marked, Other and Talk", pick.text === DATABASE && same(pick.chosen, ["SQLite"]) && pick.other === "" && !pick.own && !pick.off && !pick.skip && pick.talk, JSON.stringify(pick));
    await atRest();
    await both("decisions-decided-sheet");
    await click("#decided-sheet .question-option:nth-child(1)");
    await until('!document.getElementById("decided-sheet") && document.querySelector("#decided .decided-row .decided-answer")?.textContent === "Postgres"', "the answer changed");
    const changed = (await rows())[0];
    check("another pick changes the answer, and the tooltip says what it was", changed.id === ids.database && changed.tip === "Picked by Demo · Was SQLite" && (await badge()) === "0", JSON.stringify(changed));
    await click('#decided .decided-row[data-how="words"]');
    await until('Boolean(document.getElementById("decided-sheet"))', "what was said");
    const ownWords = await settledSheet();
    check("one settled in the user's own words has those marked, in Other", ownWords.own && ownWords.other === "Admins and the support team" && ownWords.chosen.length === 0, JSON.stringify(ownWords));
    await click("#decided-talk");
    await until(`state.openCard === ${JSON.stringify(ids.lead)} && !document.querySelector(".scrim")`, "the Director's conversation");
    check("Talk there opens the Director's conversation", (await run("state.openCard")) === ids.lead);
    await run("closeCard(); true");
    await until('state.view === "decisions" && document.querySelectorAll("#decided .decided-row").length === 3', "Decided again");
    await run("window.fixture = { decisions: (list) => list.map(({ director, ...one }) => one) }; loadDecided().then(() => true)");
    await click(`[data-decision="${ids.columns}"]`);
    await until('Boolean(document.getElementById("decided-sheet"))', "a decision of a Director that is off");
    const readOnly = await settledSheet();
    check("with its Director off a decision can only be read, its answer marked", readOnly.off && readOnly.other === null && !readOnly.talk && same(readOnly.chosen, ["Both, with a choice"]), JSON.stringify(readOnly));
    await run("closeSheet(); window.fixture = null; true");

    // Secrets: what may be used now, and every use.
    await tab("secrets");
    await until('Boolean(document.querySelector("#allowed-now .grant-row")) && Boolean(document.querySelector("#secret-log .log-row"))', "the secrets");
    const secrets = await run(`({ allowed: [...document.querySelectorAll("#allowed-now .grant-row")].map((row) => [row.dataset.secret, row.dataset.lasts]), heads: [...document.querySelectorAll(".decisions-page .section-head")].map((head) => head.textContent),
      log: [...document.querySelectorAll("#secret-log .log-row")].slice(0, 3).some((row) => row.textContent.includes("ORDERS_API_TOKEN")), entries: document.querySelectorAll(".decision-entry").length })`);
    check("Secrets has Allowed now, with the one just allowed, and the Log", same(secrets.heads, ["Allowed now", "Log"]) && secrets.allowed.some(([name, lasts]) => name === "ORDERS_API_TOKEN" && lasts === "conversation") && secrets.log && secrets.entries === 0, JSON.stringify(secrets));
    await both("decisions-secrets");

    // ---- alerts ----------------------------------------------------------------------------
    await reloadDemo({ decisions: true });
    ids = await known();
    const alerted = (card, asking) => run(`window.fixture = { opened: ${JSON.stringify({ card, asking })} }; openTappedCard().then(() => true)`);
    await run(`turnTo(waitingOn(state.cards.find((card) => card.id === ${JSON.stringify(ids.lead)}))[0]); true`);
    await alerted(ids.lead, "question");
    await until(`state.openCard === ${JSON.stringify(ids.lead)} && Boolean(document.getElementById("question-panel"))`, "the conversation from an alert");
    check("an alert about a question opens the conversation with the newest decision on top", (await panel()).text === COLUMNS && (await panel()).count === "2 of 2", JSON.stringify(await panel()));
    await alerted(ids.agent, "secret");
    await until("state.view === 'decisions' && !state.openCard && Boolean(document.querySelector('.decisions-page'))", "Decisions from an alert");
    check("one about a secret opens Decisions on what waits", (await page()).tab === "waiting");
    await alerted(ids.agent, "used_secret");
    await until("Boolean(document.getElementById('secret-log'))", "the secrets from an alert");
    check("one about a secret that was used opens Secrets", (await page()).tab === "secrets");
    await alerted(ids.coupon, "plan");
    await until(`state.openCard === ${JSON.stringify(ids.coupon)} && Boolean(document.getElementById("plan-panel"))`, "the plan from an alert");
    check("one about a plan opens its conversation, as before", (await run("state.openCard")) === ids.coupon);

    // ---- a Bridge Service from before --------------------------------------------------------
    await run(`(() => {
      const before = ({ decisions, ...card }) => card;
      window.fixture = { cards: (cards) => cards.map(before), card: (detail) => ({ ...detail, card: before(detail.card) }), decisions: () => { throw "unknown route"; } };
      state.decided = null;
      closeCard();
      navigate("decisions");
      return true;
    })()`);
    await until("loadAll(), document.querySelectorAll('.decision-entry').length === 2", "Decisions with an older machine");
    const older = await page();
    check("from a machine without decisions, its agents' question and plan are there all the same", same(older.groups, [["Mobile App", ["question"]], ["Storefront", ["plan"]]]) && (await badge()) === "2", JSON.stringify(older));
    await tab("decided");
    await until("Boolean(document.getElementById('no-decided'))", "nothing decided");
    check("Decided says Nothing decided yet, with no word about the machine", (await run("document.getElementById('no-decided').textContent === 'Nothing decided yet' && !document.querySelector('.toast')")) === true);
    await shot("decisions-none-decided");

    // ---- a phone -------------------------------------------------------------------------------
    await cdp("Emulation.setTouchEmulationEnabled", { enabled: true, maxTouchPoints: 5 });
    await sizePhone(411, 923);
    await reloadDemo({ decisions: true });
    await until("state.phone === true", "the App on a phone");
    ids = await known();
    await story(20);
    await story(32);
    await until("waitingCount() === 6", "everything that can wait on a phone");
    const row = `#projects .home-row[data-card="${ids.lead}"]`;
    await until(`Boolean(document.querySelector('${row} .row-act'))`, "the Director's row");
    const rowSays = await run(`(() => { const row = document.querySelector('${row}'); return { words: row.textContent.includes(${JSON.stringify(DATABASE)}), acts: [...row.querySelectorAll(".row-act")].map((act) => [act.textContent, act.classList.contains("primary")]) }; })()`);
    check("a phone's row shows the decision and its answers too", rowSays.words && same(rowSays.acts, [["Postgres", true], ["SQLite", false]]), JSON.stringify(rowSays));
    const past = `[...document.querySelectorAll(".main *, #tabbar *")].filter((node) => node.offsetParent !== null && node.getBoundingClientRect().right > innerWidth + 1 && !node.closest(".lights")).map((node) => node.className || node.tagName).slice(0, 4)`;
    for (const [width, height] of [[411, 923], [360, 780]]) {
      await sizePhone(width, height);
      await run("navigate('decisions'); true");
      await until("document.querySelectorAll('.decision-entry').length === 6", `Decisions at ${width}`);
      await atRest();
      check(`at ${width} wide nothing on Decisions reaches past the screen`, (await run(past)).length === 0, JSON.stringify(await run(past)));
      const cut = [];
      for (const [index] of (await page()).blue.entries()) {
        await run(`document.querySelectorAll(".check-entry").forEach((one) => one.classList.remove("check-entry")); [...document.querySelectorAll(".decision-entry > .send-panel, .decision-entry > .request")][${index}].classList.add("check-entry"); true`);
        const found = await misfits(".check-entry");
        if (!allFit(found)) cut.push(found);
      }
      check(`and at ${width} every button is whole and clear of the next`, cut.length === 0, JSON.stringify(cut));
      await both(`decisions-phone-${width}`);
      await run("navigate('home'); true");
      await open(ids.lead, "#question-panel");
      await run(`turnTo(waitingOn(state.detail.card)[1]); paintDetail(); true`);
      await atRest();
      const room = await run(`({ panel: document.getElementById("question-panel").getBoundingClientRect().height, high: innerHeight, text: document.querySelector("#question-panel .question-text").textContent })`);
      check(`at ${width} the decision leaves the conversation room`, room.text === COLUMNS && room.panel <= room.high * 0.6, JSON.stringify(room));
      check(`and nothing of it at ${width} reaches past the screen`, (await run(past)).length === 0, JSON.stringify(await run(past)));
      await both(`decisions-phone-talk-${width}`);
      await click("#question-hide");
      await atRest();
      check(`folded at ${width}, its line has the question, the count and Next`, same([(await panel()).folded, (await panel()).count, (await panel()).next], [true, "2 of 2", true]) && (await run(past)).length === 0, JSON.stringify(await panel()));
      await shot(`decisions-phone-folded-${width}`);
      await click("#question-show");
      await run("closeCard(); true");
      // Its step of Back is taken back a moment after the conversation goes, and the next screen comes after that.
      await until("!state.openCard && !back.quiet", "Home after the conversation");
    }
    await run("navigate('decisions'); true");
    await tab("decided");
    await until('document.querySelectorAll("#decided .decided-row").length === 1', "Decided on a phone");
    const phoneRow = await run('[".title", ".decided-answer", ".decided-place", ".decided-when"].map((part) => document.querySelector(`#decided ${part}`).getClientRects().length > 0)');
    check("on a phone a row under Decided has all four: the question, the answer, the project and when", phoneRow.every(Boolean) && (await run(past)).length === 0, JSON.stringify(phoneRow));
    await both("decisions-phone-decided");
    await tab("secrets");
    await until('Boolean(document.querySelector("#secret-log .log-row"))', "Secrets on a phone");
    check("and nothing under Secrets reaches past the screen", (await run(past)).length === 0, JSON.stringify(await run(past)));
    await shot("decisions-phone-secrets");
  } finally {
    await run("appearance.set('light'); true").catch(() => {});
    for (const identifier of scripts) await cdp("Page.removeScriptToEvaluateOnNewDocument", { identifier });
    await cdp("Emulation.setTouchEmulationEnabled", { enabled: false });
    await cdp("Emulation.clearDeviceMetricsOverride", {});
  }
};

/**
 * What is left of each agent program's plan: a ring per program beside the settings gear, at the side menu's foot on a
 * desktop and in the top bar of a phone's own screens, each with every limit in its tooltip, and the Usage sheet a press
 * on any of them opens. The rings show the tightest account, are pale when out of date, and leave the mute button and the
 * gear their places.
 */
checks.usage = async () => {
  const fixture = await cdp("Page.addScriptToEvaluateOnNewDocument", { source: FIXTURE });
  const now = () => Math.floor(Date.now() / 1000);
  const later = now() + 3 * 86400;
  const week = (left, resets_at = later) => ({ name: null, minutes: 10080, whole: true, left, resets_at });
  const fable = (left) => ({ name: "Fable", minutes: 10080, whole: false, left, resets_at: later });
  const row = (harness, windows, more = {}) => ({ harness, machine_id: "machine-studio", machine_name: "STUDIO-PC", account: "aaaaaaaaaaaaaaaa", read_at: now(), failed: false, refreshing: false, windows, ...more });
  const onLaptop = { machine_id: "machine-macbook", machine_name: "MACBOOK" };
  const give = (rows) => run(`window.fixture = { usage: () => ${JSON.stringify(rows)} }; loadUsage().then(() => true)`);
  const rings = () => run(`[...document.querySelectorAll('.usage .usage-ring')].map((ring) => ({
    harness: ring.dataset.harness, left: Number(ring.dataset.left), level: ring.dataset.level, stale: 'stale' in ring.dataset, label: ring.getAttribute('aria-label'), tip: ring.dataset.tip.split('\\n'),
    opacity: getComputedStyle(ring).opacity, arc: ring.querySelector('.arc') ? getComputedStyle(ring.querySelector('.arc')).stroke : null, whole: ring.querySelector('.arc')?.hasAttribute('stroke-dasharray') === false,
    track: getComputedStyle(ring.querySelector('.track')).stroke,
    mark: [...ring.querySelector('.harness-mark').attributes].map((one) => one.name).sort().join(),
  }))`);
  const openSheetOf = async (harness) => {
    await run(`document.querySelector('.usage-ring[data-harness=${harness}]').click(); true`);
    await until("Boolean(document.getElementById('usage-sheet'))", "the Usage sheet");
  };
  const sheet = () => run(`[...document.querySelectorAll('#usage-sheet .usage-program')].map((program) => ({
    harness: program.dataset.harness, name: program.querySelector('h3').textContent, note: program.querySelector('.usage-name .usage-note')?.textContent ?? null,
    accounts: [...program.querySelectorAll('.usage-account')].map((account) => ({
      machines: account.querySelector('.usage-machines > span')?.textContent ?? null, note: account.querySelector('.usage-note')?.textContent ?? null,
      limits: [...account.querySelectorAll('.usage-limit')].map((limit) => [...limit.children].map((cell) => cell.textContent)),
    })),
  }))`);
  const close = () => run("closeSheet(); true");
  try {
    await cdp("Emulation.setDeviceMetricsOverride", { width: 1400, height: 820, deviceScaleFactor: 1, mobile: false });
    await openDemo();
    await until("document.querySelectorAll('.account .usage-ring').length === 3", "the rings");
    const demo = await rings();
    check("a ring for Claude Code, Codex and Gemini, in that order, shows the tightest limit of the whole program",
      JSON.stringify(demo.map(({ harness, left, level, stale }) => [harness, left, level, stale])) === JSON.stringify([["claude", 68, "ok", false], ["codex", 22, "low", false], ["agy", 45, "ok", false]]), JSON.stringify(demo));
    check("each says its program and what is left, and its mark says nothing itself",
      demo.map(({ label }) => label).join() === "Claude Code, 68% left,Codex, 22% left,Gemini, 45% left" && demo.every(({ mark }) => mark === "class,data-harness"), JSON.stringify(demo));
    check("near black, and amber where little is left", demo.map(({ arc }) => arc).join(" ") === "rgb(29, 29, 31) rgb(194, 106, 0) rgb(29, 29, 31)", JSON.stringify(demo.map(({ arc }) => arc)));

    // One tooltip with a line per limit, whether the pointer is on the ring or on the mark in it.
    const time = "\\S.* \\d\\d:\\d\\d";
    const expected = {
      claude: ["Claude Code", `Week: 68% left, resets ${time}`, `Fable, week: 54% left, resets ${time}`],
      codex: ["Codex", `5 hours: 82% left, resets ${time}`, `Week: 22% left, resets ${time}`],
      agy: ["Gemini", `Week: 45% left, resets ${time}`, `5 hours: 70% left, resets ${time}`, "Claude and GPT models: 100% left"],
    };
    for (const [harness, lines] of Object.entries(expected)) {
      const box = await run(`(() => { const box = document.querySelector('.usage-ring[data-harness=${harness}]').getBoundingClientRect(); return { x: box.left, y: box.top + box.height / 2 }; })()`);
      for (const [where, x] of [["its mark", box.x + 18], ["its edge", box.x + 4]]) {
        await cdp("Input.dispatchMouseEvent", { type: "mouseMoved", x: 700, y: 300 });
        await run("hideTip(); true");
        await cdp("Input.dispatchMouseEvent", { type: "mouseMoved", x, y: box.y });
        await until("Boolean(document.querySelector('.tip:not([hidden])'))", `the tooltip over ${harness}`);
        const tip = await run(`(() => {
          const tips = [...document.querySelectorAll('.tip:not([hidden])')];
          const style = getComputedStyle(tips[0]);
          return { count: tips.length, lines: tips[0].textContent.split('\\n'), drawn: Math.round((tips[0].clientHeight - parseFloat(style.paddingTop) - parseFloat(style.paddingBottom)) / parseFloat(style.lineHeight)) };
        })()`);
        check(`with the pointer on ${where}, ${harness} has one tooltip with a line for each limit`,
          tip.count === 1 && tip.lines.length === lines.length && tip.drawn === lines.length && lines.every((line, index) => new RegExp(`^${line}$`).test(tip.lines[index])), JSON.stringify(tip));
      }
    }
    await shot("usage-tip");
    await cdp("Input.dispatchMouseEvent", { type: "mouseMoved", x: 700, y: 300 });
    await run("hideTip(); true");
    await shot("usage-desktop");
    // A tooltip of one line is as before.
    await run("document.getElementById('open-settings').dispatchEvent(new MouseEvent('mouseover', { bubbles: true })); true");
    await until("document.querySelector('.tip:not([hidden])')?.textContent === 'Settings'", "the gear's tooltip");
    check("another control's tooltip is not one of lines", (await run("!document.querySelector('.tip').classList.contains('lines')")) === true);
    await run("hideTip(); true");

    // A press opens the sheet with every limit, and Refresh is grey until no program is being read.
    await openSheetOf("codex");
    await sleep(400);
    const all = await sheet();
    const cells = all.flatMap(({ harness, accounts }) => accounts.flatMap(({ limits }) => limits.map(([limit, left]) => `${harness} ${limit} ${left}`)));
    check("the sheet has every limit of every program", cells.join("; ") === ["claude Week 68% left", "claude Fable, week 54% left", "codex 5 hours 82% left", "codex Week 22% left", "agy Week 45% left", "agy 5 hours 70% left",
      "agy Claude and GPT models, week 100% left", "agy Claude and GPT models, 5 hours 100% left"].join("; "), JSON.stringify(all));
    const resets = all.flatMap(({ accounts }) => accounts.flatMap(({ limits }) => limits.map(([, , when]) => when)));
    check("each with when it resets, where it does", resets.slice(0, 6).every((when) => new RegExp(`^${time}$`).test(when)) && resets.slice(6).every((when) => when === ""), JSON.stringify(resets));
    const columns = await run("[1, 2].map((column) => new Set([...document.querySelectorAll('#usage-sheet .usage-limit')].map((limit) => Math.round(limit.children[column].getBoundingClientRect().right))).size)");
    check("in columns that line up from one program to the next", columns.join() === "1,1", JSON.stringify(columns));
    check("one account and all of it up to date, so no machine and no note is named", all.every(({ note, accounts }) => note === null && accounts.length === 1 && accounts[0].machines === null), JSON.stringify(all));
    await shot("usage-sheet");
    await run(`(() => {
      let reading = 0;
      window.asked = [];
      window.fixture = { usage: (rows, path) => {
        asked.push(path);
        if (path.endsWith("refresh=1")) { reading = 2; return rows; }
        return reading-- > 0 ? rows.map((one) => ({ ...one, refreshing: true })) : rows;
      } };
      return true;
    })()`);
    const look = "(() => { const button = document.getElementById('refresh-usage'); return { disabled: button.disabled, busy: button.getAttribute('aria-busy') }; })()";
    await run("document.getElementById('refresh-usage').click(); true");
    const pressed = await run(look);
    await until("asked.length >= 2", "the figures asked for after Refresh");
    await sleep(600);
    const reading = await run(look);
    check("Refresh turns grey at once and stays so while the programs are read", [pressed, reading].every(({ disabled, busy }) => disabled && busy === "true"), JSON.stringify({ pressed, reading }));
    await until("!document.getElementById('refresh-usage').disabled", "Refresh again", 10000);
    const asked = await run("asked");
    check("it has them read again, then looks until they were", asked[0] === "/v1/usage?refresh=1" && asked.length >= 4 && asked.slice(1).every((path) => path === "/v1/usage"), JSON.stringify(asked));
    await press("Escape");
    check("Escape puts the sheet away", (await run("!document.querySelector('.scrim')")) === true);
    await run("document.getElementById('open-settings').click(); true");
    await until("state.view === 'settings' && document.getElementById('open-settings').classList.contains('active')", "Settings from the gear");
    check("the gear still opens Settings, with the rings beside it", (await rings()).length === 3);
    await run("navigate('home'); true");

    // The side menu at its narrowest: all of it fits on one line, apart.
    await run("sizeSidebar(188); true");
    await sleep(300);
    const narrow = await run(`(() => {
      const edges = (node) => { const box = node.getBoundingClientRect(); return [Math.round(box.left), Math.round(box.right), Math.round(box.top), Math.round(box.bottom)]; };
      const account = document.querySelector('.account');
      return { side: document.querySelector('.sidebar').getBoundingClientRect().width, account: edges(account), spills: account.scrollWidth > account.clientWidth,
        parts: [...account.querySelectorAll('.usage-ring, #mute-all, #open-settings')].map(edges) };
    })()`);
    check("at 188 px the rings, the mute button and the gear fit in the side menu without touching", narrow.side === 188 && !narrow.spills && narrow.parts.length === 5
      && narrow.parts.every(([left, right, top, bottom], index) => left >= narrow.account[0] && right <= narrow.account[1] && top >= narrow.account[2] && bottom <= narrow.account[3] && (!index || left > narrow.parts[index - 1][1])), JSON.stringify(narrow));
    await shotOf("usage-188", ".account", { pad: 6, scale: 4 });
    await run("sizeSidebar(null); true");

    // What is left gives the ring its level, and a limit on some models only never does.
    for (const [left, level, stroke] of [[100, "ok", "rgb(29, 29, 31)"], [26, "ok", "rgb(29, 29, 31)"], [25, "low", "rgb(194, 106, 0)"], [11, "low", "rgb(194, 106, 0)"], [10, "critical", "rgb(217, 45, 63)"], [0, "critical", null]]) {
      await give([row("claude", [week(left), fable(3)])]);
      const [ring, ...more] = await rings();
      check(`${left}% left is ${level}`, ring?.left === left && ring.level === level && ring.arc === stroke && ring.whole === (left === 100) && !more.length, JSON.stringify(ring));
    }
    check("with nothing left the ring is empty, on a red track", (await rings())[0].track === "rgba(217, 45, 63, 0.15)", JSON.stringify(await rings()));

    // Two accounts: the one with less left has the ring, and the sheet has both. Two machines on one account are one.
    await give([row("claude", [week(60), fable(80)]), row("claude", [week(30)], { ...onLaptop, account: "bbbbbbbbbbbbbbbb" }), row("codex", [week(50)])]);
    const [tighter] = await rings();
    check("of two accounts the ring shows the one with less left, and names its machine", tighter.left === 30 && tighter.tip[0] === "Claude Code on MACBOOK" && tighter.tip.length === 2, JSON.stringify(tighter));
    await openSheetOf("claude");
    await sleep(400);
    const both = (await sheet())[0];
    check("the sheet has both, each under its machine", JSON.stringify(both.accounts.map(({ machines, limits }) => [machines, limits.map(([limit, left]) => `${limit} ${left}`)])) === JSON.stringify([["MACBOOK", ["Week 30% left"]], ["STUDIO-PC", ["Week 60% left", "Fable, week 80% left"]]]), JSON.stringify(both));
    await shot("usage-two-accounts");
    await close();
    await give([row("claude", [week(60)], { read_at: now() - 200 }), row("claude", [week(55)], onLaptop), row("agy", [week(40)], { account: null }), row("agy", [week(38)], { ...onLaptop, account: null, read_at: now() - 200 })]);
    const shared = await rings();
    check("one account on two machines is one ring, with what was read last, also when the program names no account",
      shared.length === 2 && shared[0].left === 55 && shared[0].tip[0] === "Claude Code" && shared[1].left === 40 && shared[1].tip[0] === "Gemini", JSON.stringify(shared));
    await openSheetOf("claude");
    const one = await sheet();
    check("and one in the sheet", one.length === 2 && one.every(({ accounts }) => accounts.length === 1 && accounts[0].machines === null), JSON.stringify(one));
    await close();

    // Figures out of date stay, pale, and say how old they are. An account up to date goes before them.
    for (const [why, stale, ago] of [["a read that failed", row("claude", [week(40)], { read_at: now() - 2400, failed: true }), "40 min"], ["figures read long ago", row("claude", [week(40)], { read_at: now() - 1200 }), "20 min"],
      ["a limit that began again since", row("claude", [week(40, now() - 10)], { read_at: now() - 300 }), "5 min"]]) {
      await give([stale]);
      const [ring] = await rings();
      check(`${why}: the ring is pale and says when it was read`, ring.stale && ring.opacity === "0.45" && ring.left === 40 && ring.tip.at(-1) === `Read ${ago} ago`, JSON.stringify(ring));
      await openSheetOf("claude");
      const [said] = await sheet();
      check(`${why}: the sheet says since when, beside the name`, /^Not read since .*\d/.test(said.note ?? "") && said.accounts[0].limits.length === 1, JSON.stringify(said));
      await close();
    }
    await give([row("claude", [week(5)], { read_at: now() - 2400, failed: true }), row("claude", [week(70)], { ...onLaptop, account: "bbbbbbbbbbbbbbbb" })]);
    const [fresh] = await rings();
    check("an account up to date goes before one that is not", fresh.left === 70 && !fresh.stale, JSON.stringify(fresh));

    // A program that could not be read has no ring, and the sheet says so. One not on any machine is not mentioned.
    await give([row("claude", [week(70)]), row("codex", [], { account: null, read_at: null, failed: true })]);
    check("a program never read has no ring, nor has one that is not there", (await rings()).map(({ harness }) => harness).join() === "claude", JSON.stringify(await rings()));
    await openSheetOf("claude");
    const never = await sheet();
    check("the sheet says which couldn't be read", never.map(({ harness, note }) => `${harness}: ${note}`).join() === "claude: null,codex: Couldn't be read", JSON.stringify(never));
    await close();
    await run("window.fixture = { usage: () => { throw 'No machine is answering.'; } }; loadUsage().then(() => true)");
    check("an error changes nothing on screen", (await rings()).map(({ harness }) => harness).join() === "claude" && (await run("!document.querySelector('.toast')")) === true);
    await give([]);
    const gear = await run("(() => { const gear = document.getElementById('open-settings').getBoundingClientRect(), account = document.querySelector('.account').getBoundingClientRect(); return { rings: document.querySelectorAll('.usage-ring').length, room: Math.round(document.querySelector('.usage').getBoundingClientRect().width), gap: Math.round(account.right - gear.right) }; })()");
    check("with nothing to show the rings take no room, and the gear is where it was", gear.rings === 0 && gear.room === 0 && gear.gap === 0, JSON.stringify(gear));

    // On a phone: beside the gear in the bar of each screen that has one, clear of the screen's name at its left.
    await cdp("Emulation.setDeviceMetricsOverride", { width: 360, height: 780, deviceScaleFactor: 3, mobile: true });
    await cdp("Emulation.setTouchEmulationEnabled", { enabled: true, maxTouchPoints: 5 });
    await openDemo();
    await until("state.phone === true && document.querySelectorAll('.phone-bar .usage-ring').length === 3", "the rings on a phone");
    const bar = () => run(`(() => {
      const bar = document.querySelector('.main .phone-bar');
      const words = document.createRange();
      words.selectNodeContents(bar.querySelector('.phone-bar-title'));
      const edges = (node) => { const box = node.getBoundingClientRect(); return [Math.round(box.left), Math.round(box.right), Math.round(box.height)]; };
      return { title: bar.querySelector('.phone-bar-title').textContent, name: edges(words).slice(0, 2), parts: [...bar.querySelectorAll('.usage-ring, #mute-all, #open-settings')].map(edges),
        past: [...bar.querySelectorAll('*')].filter((node) => { const box = node.getBoundingClientRect(); return box.right > innerWidth || box.left < 0; }).length };
    })()`);
    for (const view of ["home", "decisions", "board", "whiteboard", "scheduled", "spoken", "history", "files"]) {
      await run(`navigate('${view}'); true`);
      await until(`state.view === '${view}' && document.querySelectorAll('.main .phone-bar .usage-ring').length === 3`, `the rings on ${view}`);
      await sleep(400);
      const seen = await bar();
      check(`at 360 wide ${view} has its name at the left and the rings, the mute button and the gear at the right, well apart`,
        seen.parts.length === 5 && seen.parts.every(([left, end, high], index) => high === 44 && (!index || left >= seen.parts[index - 1][1])) && seen.past === 0
        && Math.abs(seen.name[0] - 18) <= 1 && seen.parts[0][0] - seen.name[1] >= 60 && Math.abs(seen.parts[0][0] - 176) <= 1 && Math.abs(seen.parts[4][1] - 352) <= 1, JSON.stringify(seen));
      if (view === "home") await shot("usage-phone-360");
      if (view === "whiteboard") await shot("usage-phone-whiteboard-360");
    }
    await cdp("Emulation.setDeviceMetricsOverride", { width: 320, height: 640, deviceScaleFactor: 2, mobile: true });
    await run("navigate('whiteboard'); true");
    await sleep(500);
    const least = await bar();
    check("at 320 wide the longest name is still clear of the rings", least.parts.length === 5 && least.parts[0][0] - least.name[1] >= 16 && least.past === 0, JSON.stringify(least));
    await cdp("Emulation.setDeviceMetricsOverride", { width: 360, height: 780, deviceScaleFactor: 3, mobile: true });

    // Rooms has New there, and a screen with Back keeps its name in the middle: none of them has rings.
    await run("navigate('rooms'); true");
    await until("Boolean(document.getElementById('new-room-bar'))", "Rooms on a phone");
    check("Rooms has New and no rings", (await run("!document.querySelector('.usage-ring')")) === true);
    await run("navigate('home'); true");
    await until("Boolean(document.querySelector('.phone-bar #open-settings'))", "Home on a phone");
    const [gearX, gearY] = await middleOf(".phone-bar #open-settings");
    const tap = async (x, y) => {
      await cdp("Input.dispatchTouchEvent", { type: "touchStart", touchPoints: [{ x, y }] });
      await cdp("Input.dispatchTouchEvent", { type: "touchEnd", touchPoints: [] });
    };
    await tap(gearX, gearY);
    await until("state.view === 'settings' && Boolean(document.getElementById('back'))", "Settings from the gear on a phone");
    await sleep(400);
    const middle = "(() => { const words = document.createRange(); words.selectNodeContents(document.querySelector('.main .phone-bar-title')); const box = words.getBoundingClientRect(); return Math.round(box.left + box.width / 2); })()";
    check("Settings has Back, its name in the middle and no rings", (await run("!document.querySelector('.usage-ring')")) === true && Math.abs((await run(middle)) - 180) <= 2, String(await run(middle)));
    await run("document.getElementById('back').click(); true");
    await until("state.view === 'home' && document.querySelectorAll('.phone-bar .usage-ring').length === 3", "Home again from Back");
    const talk = await run("state.cards.find((card) => card.title === 'Faster home page').id");
    await run(`openCard(${JSON.stringify(talk)}); true`);
    await until("Boolean(state.openCard) && Boolean(document.getElementById('back')) && Boolean(document.getElementById('message'))", "a conversation on a phone");
    check("a conversation has none", (await run("!document.querySelector('.usage-ring')")) === true);
    await run("document.getElementById('back').click(); true");
    await until("!state.openCard && document.querySelectorAll('.phone-bar .usage-ring').length === 3", "Home after the conversation");
    await sleep(400);

    // A tap on any ring opens the sheet, whole on the screen.
    const [ringX, ringY] = await middleOf(".phone-bar .usage-ring[data-harness=agy]");
    await tap(ringX, ringY);
    await until("Boolean(document.getElementById('usage-sheet'))", "the sheet from a tap");
    await sleep(700);
    const fits = await run(`(() => {
      const box = document.querySelector('.sheet').getBoundingClientRect();
      return { left: box.left, right: Math.round(box.right), top: Math.round(box.top), limits: document.querySelectorAll('#usage-sheet .usage-limit').length,
        cut: [...document.querySelectorAll('#usage-sheet .usage-limit > *')].filter((cell) => cell.scrollWidth > cell.clientWidth + 1 && getComputedStyle(cell).display !== 'inline').length,
        past: [...document.querySelectorAll('.sheet *')].filter((node) => node.offsetParent !== null && (node.getBoundingClientRect().right > innerWidth + 1 || node.getBoundingClientRect().left < 0)).map((node) => node.className).slice(0, 4) };
    })()`);
    check("a tap on a ring opens the sheet with every limit, which fits the screen", fits.left === 0 && fits.right === 360 && fits.top >= 0 && fits.limits === 8 && fits.cut === 0 && fits.past.length === 0, JSON.stringify(fits));
    await shot("usage-phone-sheet-360");
    await close();
  } finally {
    await run("window.fixture = null; true").catch(() => {});
    await cdp("Page.removeScriptToEvaluateOnNewDocument", { identifier: fixture.result.identifier });
    await cdp("Emulation.setTouchEmulationEnabled", { enabled: false });
    await cdp("Emulation.clearDeviceMetricsOverride");
  }
};

// Runs in the page. Composite transparent fills over the actual ancestors before
// comparing text or an SVG control with the surface behind it.
function appearanceSample(selector, property) {
  const node = document.querySelector(selector);
  if (!node) return null;
  const rgba = (value) => {
    const context = document.createElement("canvas").getContext("2d");
    context.fillStyle = value;
    context.fillRect(0, 0, 1, 1);
    return [...context.getImageData(0, 0, 1, 1).data];
  };
  const over = ([r, g, b, a], base) => [r, g, b].map((c, i) => base[i] + (c - base[i]) * a / 255);
  const luminance = (channels) => channels.reduce((sum, byte, i) => {
    const c = byte / 255;
    return sum + [0.2126, 0.7152, 0.0722][i] * (c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4);
  }, 0);
  const layers = [];
  for (let el = node; el; el = el.parentElement) layers.unshift(rgba(getComputedStyle(el).backgroundColor));
  const bg = layers.reduce((base, layer) => over(layer, base), [255, 255, 255]);
  const style = getComputedStyle(node);
  const ink = style[property];
  const a = luminance(bg), b = luminance(over(rgba(ink), bg));
  return { ink, background: style.backgroundColor, contrast: (Math.max(a, b) + 0.05) / (Math.min(a, b) + 0.05) };
}

checks.appearance = async () => {
  const key = "unimatrix.appearance";
  const ink = "rgb(236, 243, 250)", mint = "rgb(120, 239, 211)", onMint = "rgb(8, 40, 37)";
  const canvas = "rgb(10, 17, 26)", raised = "rgb(22, 34, 49)", surface = "rgb(16, 24, 34)";
  const saved = () => run(`localStorage.getItem('${key}')`);
  const click = (selector) => run(`document.querySelector('${selector}').click(); true`);
  const shown = (selector) => until(`Boolean(document.querySelector('${selector}'))`, selector);
  const screen = async (name) => {
    await run("document.fonts.ready.then(() => true)");
    await sleep(500);
    await shot("dark-" + name);
  };
  const sample = async (selector, background, color, minimum = 4.5, property = "color") => {
    const actual = await run(`(${appearanceSample})(${JSON.stringify(selector)}, '${property}')`);
    check(selector + " appearance", actual && (!background || actual.background === background)
      && (!color || actual.ink === color) && actual.contrast >= minimum, JSON.stringify(actual));
  };
  const theme = async (value, label) => {
    const dark = value === "dark";
    const bg = dark ? canvas : "rgb(245, 245, 247)";
    const actual = await run(`[document.documentElement.dataset.theme, getComputedStyle(document.documentElement).colorScheme,
      getComputedStyle(document.documentElement).backgroundColor, document.querySelector('meta[name=theme-color]').content,
      getComputedStyle(document.body).backgroundColor, getComputedStyle(document.body).color]`);
    check(label, actual.join() === [value, value, bg, dark ? "#0a111a" : "#f5f5f7", bg, dark ? ink : "rgb(29, 29, 31)"].join(), JSON.stringify(actual));
  };
  const settings = async () => {
    await shown("#open-settings");
    await click("#open-settings");
    await shown("#settings-tabs");
    await click("#settings-tabs [data-value=general]");
    await shown("#appearance-settings");
  };
  const conversation = async (title, selector) => {
    await run(`openCard(state.cards.find(c => c.title === ${JSON.stringify(title)}).id)`);
    await shown(selector);
  };
  const scripts = new Set();
  const add = async (source) => {
    const { result: { identifier } } = await cdp("Page.addScriptToEvaluateOnNewDocument", { source });
    scripts.add(identifier);
    return identifier;
  };
  const remove = async (identifier) => {
    await cdp("Page.removeScriptToEvaluateOnNewDocument", { identifier });
    scripts.delete(identifier);
  };
  const desktop = () => cdp("Emulation.setDeviceMetricsOverride", { width: 1440, height: 900, deviceScaleFactor: 1, mobile: false });
  const control = "#appearance-settings [role=radio][aria-checked=true]";
  const coupon = "Clearer message when a coupon has expired";
  try {
    await desktop();
    await cdp("Emulation.setEmulatedMedia", { features: [{ name: "prefers-color-scheme", value: "dark" }] });
    await openDemo();
    await theme("light", "dark OS still starts light");
    check("startup leaves storage empty", (await saved()) === null);
    await run(`localStorage.setItem('${key}', 'invalid')`);
    await reloadDemo();
    await theme("light", "invalid setting");
    check("startup leaves an invalid setting alone", (await saved()) === "invalid");
    await run(`localStorage.setItem('${key}', 'dark')`);
    const blocked = await add(`(() => {
      const read = Storage.prototype.getItem;
      Storage.prototype.getItem = function(name) {
        if (name === '${key}') throw new Error("blocked");
        return read.call(this, name);
      };
      window.restoreRead = () => { Storage.prototype.getItem = read; };
    })()`);
    await reloadDemo();
    await theme("light", "blocked preference read");
    await remove(blocked);
    await run(`window.restoreRead(); localStorage.removeItem('${key}')`);
    await settings();
    // An ordinary repaint, such as the one that brings the Task Hub's version, leaves the page alone only while a field
    // in it has the focus. A press on Dark takes that along, so the field gets it back in the same step.
    await run(`(() => {
      const field = window.appearanceNameInput = document.querySelector('#name-settings input');
      field.focus();
      field.value = 'Robin';
      document.querySelector('#appearance-settings [data-value=dark]').click();
      field.focus();
      return true;
    })()`);
    await theme("dark", "explicit Dark");
    check("Dark selected and saved without replacing the name field", (await saved()) === "dark" &&
      await run(`document.querySelector('${control}').dataset.value === 'dark' && appearanceNameInput.isConnected && appearanceNameInput.value === 'Robin'`));
    const probe = await add(`requestAnimationFrame(function first() {
      if (!document.body) return requestAnimationFrame(first);
      window.firstTheme = [document.documentElement.dataset.theme, getComputedStyle(document.documentElement).colorScheme,
        document.querySelector('meta[name=theme-color]').content, getComputedStyle(document.body).backgroundColor];
    })`);
    await reloadDemo();
    await until("Boolean(window.firstTheme)", "first frame");
    check("first paintable frame uses Dark", await run(`firstTheme.join() === ['dark','dark','#0a111a','${canvas}'].join()`));
    await remove(probe);
    await theme("dark", "loaded demo stays dark");
    await shown(".hub .project-card:not(.picked)");
    await screen("home");
    await sample(".sidebar", "rgb(13, 20, 30)", ink);
    await sample(".hub .project-card:not(.picked)", raised, ink);
    await run("selectProject(FRESH + document.querySelector('.nav-item.project').dataset.projectId); true");
    await sleep(250);
    await sample(".nav-item.project.picked", mint, onMint);
    await run("openMenu(document.querySelector('#open-settings'), [{ label: 'General', selected: true, onSelect() {} }]); true");
    await sample(".menu", raised, ink);
    await press("ArrowDown");
    await sleep(200);
    await sample(".menu-item.selected", mint, onMint);
    await press("Escape");
    await shown(".account .usage-ring");
    await click(".account .usage-ring");
    await shown("#usage-sheet .usage-limit");
    await sample(".sheet:has(#usage-sheet)", raised, ink);
    await sample("#usage-sheet .usage-resets", null, "rgb(148, 163, 182)");
    await run("closeSheet(); true");

    await conversation(coupon, "#plan-panel");
    await screen("conversation");
    await sample(".message.you .body", mint, onMint);
    await sample(".message.project_agent .body", raised, ink);
    await sample(".message.project_agent code", null, ink);
    await sample(".message.project_agent .who", null, "rgb(148, 163, 182)");
    await sample(".message .message-at", null, "rgb(144, 160, 180)");
    // The demo sends plain text from the owner. Exercise rich content on that same bubble.
    await run(`document.querySelector('.message.you .body').append(
      h('a', { href: '#' }, 'Details'), h('code', {}, 'value'), h('pre', {}, 'Example')); true`);
    await sample(".message.you .body a", null, onMint);
    await sample(".message.you .body code", null, onMint);
    await sample(".message.you .body pre", canvas, ink);
    await sample("#plan-panel", raised, ink);
    await sample("#plan-panel .pill.plan", mint, onMint);
    await conversation("Dark mode for the settings screen", "#question-panel");
    await sample("#question-panel", raised, ink);
    await sample("#question-panel .question-option:not(.selected)", null, ink);
    // Render a real permission request without waiting for the demo's timer.
    await run(`document.querySelector('#question-panel').replaceWith(permissionPanel(state.detail.card,
      { id: 'preview', kind: 'permission', action: 'Read order details', secret: 'ORDERS_API_TOKEN' })); true`);
    await sample("#permission-panel", raised, ink);
    await sample("#permission-action", null, ink);
    await sample("#allow", mint, onMint);

    await run("closeCard(); chooseBoardProjectQuietly(state.projects.find(p => p.name === 'Storefront').id); navigate('board'); true");
    await shown(".task");
    await screen("board");
    await sample(".task", raised, ink);
    await run("chooseBoardProject(state.projects.find(p => p.director).id); true");
    await shown(".task-check");
    await run("document.querySelector('.task-check:not(.on)')?.click(); true");
    await shown(".task-check.on:not([aria-busy=true]) svg path");
    await sleep(200);
    await sample(".task-check.on svg circle", null, mint, 3, "fill");
    check("checked path uses contrasting ink", await run(`getComputedStyle(document.querySelector('.task-check.on svg path')).stroke === '${onMint}'`));
    await run("navigate('decisions'); true");
    await shown(".decision-entry[data-kind=question]");
    await screen("decisions");
    await sample(".decision-group .group", surface, ink);
    await sample(".decision-entry .question-option:not(.selected)", null, ink);
    await sample(".decision-entry .plan-gist", null, ink);
    await sample(".decision-entry [data-action=proceed]", mint, onMint);
    await run("navigate('rooms'); true");
    await shown("#room-list .room-item");
    await sample("#room-list .room-item", null, ink);
    await run("navigate('history'); true");
    await shown(".main .group .list-row");
    await screen("history");
    await sample(".main .group", surface, ink);
    await sample(".history-controls .segmented .active", raised, ink);
    await run("navigate('whiteboard'); true");
    await shown(".wb-tools");
    await sample(".wb-tools", raised, ink);
    check("whiteboard paper stays white", await run("getComputedStyle(document.querySelector('.wb-stage')).backgroundColor === 'rgb(255, 255, 255)'"));

    await sizePhone(390, 844);
    await reloadDemo();
    await shown(".phone-bar #open-settings");
    await screen("phone-home");
    await conversation(coupon, "#plan-panel");
    await screen("phone-conversation");
    await run("closeCard(); navigate('home'); true");
    await settings();
    await screen("phone-settings");
    await sizePhone(320, 740);
    await sleep(300);
    const fit = await misfits("#appearance-settings .setting-row");
    check("Appearance fits at 320", allFit(fit) && await run(`document.documentElement.scrollWidth <= innerWidth &&
      [...document.querySelectorAll('#appearance-settings .setting-label, #appearance-settings .setting-control')].every(el => el.scrollWidth <= el.clientWidth + 1)`), JSON.stringify(fit));
    await run(`document.querySelector('${control}').focus(); true`);
    await press("ArrowLeft");
    await until(`document.activeElement.matches('${control}[data-value=light]')`, "keyboard focus on Light");
    check("Light focus ring and preference", (await saved()) === "light" && await run("getComputedStyle(document.activeElement).outlineStyle !== 'none'"));
    await desktop();
    await reloadDemo();
    await theme("light", "Light survives reload");
    await sample(".sidebar", "rgb(255, 255, 255)", "rgb(29, 29, 31)");
    await sample(".hub .project-card:not(.picked)", "rgb(255, 255, 255)", "rgb(29, 29, 31)");
    await settings();
    await run(`(() => {
      const write = Storage.prototype.setItem;
      try {
        Storage.prototype.setItem = function(name, value) {
          if (name === '${key}') throw new Error('blocked');
          return write.call(this, name, value);
        };
        document.querySelector('#appearance-settings [data-value=dark]').click();
      } finally { Storage.prototype.setItem = write; }
    })()`);
    await theme("dark", "failed write keeps Dark in memory");
    check("failed write leaves Light on disk", (await saved()) === "light");
    await run(`localStorage.setItem('${key}', 'dark')`);
    await add(BRIDGE_DEMO);
    await cdp("Page.navigate", { url: new URL("bridge/index.html", page).href });
    await shown("#project-list");
    check("Bridge ignores App theme and OS", await run(`!document.documentElement.hasAttribute('data-theme') &&
      getComputedStyle(document.documentElement).colorScheme === 'light' && getComputedStyle(document.body).backgroundColor === 'rgb(245, 245, 247)'`));
  } finally {
    for (const id of scripts) await remove(id);
    await cdp("Emulation.setEmulatedMedia", { features: [] });
    await cdp("Emulation.clearDeviceMetricsOverride");
    await run(`window.restoreRead?.(); delete window.restoreRead; delete window.firstTheme; delete window.appearanceNameInput; localStorage.removeItem('${key}')`);
  }
};

/**
 * Pictures pasted into a message: they wait in the box they were pasted in, go with the message, and show under its words.
 * A paste with words among it stays the browser's own, and with the whiteboard in focus a picture goes on the board.
 */
checks.pictures = async () => {
  await openDemo();
  await run(`(() => {
    const standIn = window.invokeStandIn;
    window.sentWith = null;
    window.invokeStandIn = (command, args) => { if (command === 'send_instruction') window.sentWith = args; return standIn(command, args); };
    /** A paste into what is in focus, or the page, of a picture this wide, with words beside it if there are any. */
    window.pasteInto = async (id, width, words = null) => {
      const canvas = document.createElement('canvas'); canvas.width = width; canvas.height = 300;
      const g = canvas.getContext('2d'); g.fillStyle = '#0a6de6'; g.fillRect(0, 0, width, 300);
      const blob = await new Promise((done) => canvas.toBlob(done, 'image/png'));
      const data = new DataTransfer(); data.items.add(new File([blob], 'shot.png', { type: 'image/png' }));
      if (words) data.setData('text/plain', words);
      if (id) document.getElementById(id).focus(); else document.activeElement?.blur();
      const event = new ClipboardEvent('paste', { clipboardData: data, bubbles: true, cancelable: true });
      (document.activeElement ?? document.body).dispatchEvent(event);
      return event.defaultPrevented;
    };
    return true;
  })()`);
  const waiting = () => run("document.querySelectorAll('#message-bar .box-picture').length");
  const read = (count) => until(`document.querySelectorAll('#message-bar .box-picture img').length === ${count}`, `${count} pictures in the box`);
  const open = async (id) => {
    await run(`openCard(${JSON.stringify(id)}); true`);
    await until(`state.detail?.card.id === ${JSON.stringify(id)} && document.querySelector('#message[data-card]')?.dataset.card === ${JSON.stringify(id)}`, "the conversation");
  };
  const ready = () => run("document.getElementById('message-bar').classList.contains('ready')");
  const card = await run("state.cards.find((c) => c.title === 'Show delivery dates at checkout').id");
  const other = await run(`state.cards.find((c) => c.id !== ${JSON.stringify(card)} && c.stage === 'your_turn' && !c.room_id && !c.role && !c.terminal).id`);

  // In a conversation: shown in the box with a way to take it off, and Send is ready without words.
  await open(card);
  check("a pasted picture is the box's, not the browser's", (await run("pasteInto('message', 400)")) === true);
  await read(1);
  check("it shows in the box, with Send ready", (await waiting()) === 1 && (await ready()));
  await shot("pictures-box");
  await run("document.querySelector('.box-picture [aria-label=\"Remove picture\"]').click(); true");
  check("the cross takes it off, and Send has nothing to send", (await waiting()) === 0 && !(await ready()) && (await run("document.querySelector('.box-pictures').hidden")) === true);

  // Words with a picture beside them are words.
  check("a paste with words among it stays the browser's own", (await run("pasteInto('message', 400, 'Price list')")) === false && (await waiting()) === 0);

  // It waits with its conversation, as typed words do.
  await run("pasteInto('message', 400)");
  await read(1);
  await open(other);
  check("another conversation's box is without it", (await waiting()) === 0);
  await open(card);
  await read(1);
  check("and it is still there after coming back", (await waiting()) === 1);

  // Alone, it goes with words of its own, signed by its hash, and shows on the user's side.
  await run("document.getElementById('send').click(); true");
  await until("window.sentWith !== null", "the message sent");
  const sent = await run("window.sentWith");
  check("a picture alone is sent with words for it, signed by one hash", sent.text.startsWith("Look at this picture.") && sent.attachments?.length === 1 && /^[0-9a-f]{64}$/.test(sent.attachments[0]), JSON.stringify(sent));
  await until("Boolean(document.querySelector('.message.image.you.pasted:not(.sending) .image-thumb img'))", "the picture in the conversation");
  const shown = await run(`(() => {
    const thumb = document.querySelector('.message.image.pasted .image-thumb').getBoundingClientRect(), list = document.getElementById('messages').getBoundingClientRect();
    return { size: [Math.round(thumb.width), Math.round(thumb.height)].join(), right: thumb.left > list.left + list.width / 2, strip: document.getElementById('image-strip').hidden };
  })()`);
  check("it is a thumbnail on the user's side, and the box is empty again", shown.size === "160,110" && shown.right && shown.strip && (await waiting()) === 0, JSON.stringify(shown));
  await shot("pictures-conversation");
  await run("document.querySelector('.message.image.pasted .image-thumb').click(); true");
  await until(VIEWED, "the picture opened");
  check("a press on it opens it", true);
  await run("closeSheet(); true");

  // With the whiteboard in focus a picture goes on the board, and with the box in focus into the box.
  await run(`closeCard(); selectProject(${JSON.stringify(card)}); navigate('whiteboard'); true`);
  await until(`state.view === 'whiteboard' && !state.openCard && wb.loaded === ${JSON.stringify(card)} && !wb.starting`, "the whiteboard");
  await run("pasteInto(null, 300)");
  await until("wb.pieces.some((piece) => piece.kind === 'picture' && piece.by === 'you' && piece.image && !piece.local) && !wb.queue.length && !wb.flushing", "the picture on the board");
  check("with the whiteboard in focus it goes on the board, not into the box", (await waiting()) === 0);
  const pieces = await run("wb.pieces.length");
  await run("pasteInto('message', 300)");
  await read(1);
  check("with the box in focus it goes into the box, not on the board", (await run("wb.pieces.length")) === pieces);
};

/** Files with 24 pictures before the demo's, wide and tall ones, whose copies are here. `window.extraFile` has to reach its list. */
async function fillFiles() {
  await run(`(() => {
    const drawn = [[1600, 500, '#0a6de6'], [500, 1600, '#1b9a4b']].map(([width, height, colour]) => {
      const canvas = document.createElement('canvas'); canvas.width = width; canvas.height = height;
      const g = canvas.getContext('2d'); g.fillStyle = colour; g.fillRect(0, 0, width, height);
      return canvas.toDataURL('image/png');
    });
    const [demo] = state.files;
    window.extraFile = Array.from({ length: 24 }, (_, index) => ({ ...demo, id: 'extra-' + (index + 1), name: 'shot-' + (index + 1) + '.png', caption: '' }));
    window.extraFile.forEach(({ id }, index) => { for (const which of ['thumb', 'display', 'original']) imagesSeen.set(id + ':' + which, { source: drawn[index % 2], original: true }); });
    navigate('files');
    return true;
  })()`);
  await until("document.querySelectorAll('#files .file-row').length === 25", "25 pictures in Files");
  await sleep(300);
}

/**
 * The one viewer of every picture: over the whole page, on a desktop and a phone, with the whole picture in it and its
 * controls fading. The arrow keys and a swipe turn it through the pictures of the place it was opened from, and that place
 * is as it was once it is left.
 */
checks.viewer = async () => {
  const extra = await cdp("Page.addScriptToEvaluateOnNewDocument", { source: EXTRA_FILE });
  const closed = "!document.querySelector('.scrim')";
  const still = "document.getElementById('image-viewer').classList.contains('still')";
  /** Whether the viewer covers the page, and its picture lies wholly in it, as large as it can, with nothing to turn to. */
  const lies = () => run(`(() => {
    const root = document.getElementById('image-viewer').getBoundingClientRect(), picture = document.querySelector('#image-view img').getBoundingClientRect();
    return {
      covers: root.left <= 0 && root.top <= 0 && root.right >= innerWidth && root.bottom >= innerHeight,
      inside: picture.left > -1 && picture.top > -1 && picture.right < innerWidth + 1 && picture.bottom < innerHeight + 1,
      fills: Math.abs(picture.width - innerWidth) < 1 || Math.abs(picture.height - innerHeight) < 1,
      alone: !document.querySelector('#image-previous, #image-place, #image-next'),
    };
  })()`);
  const whole = (look) => look.covers && look.inside && look.fills && look.alone;
  /** Whether Close is to be seen, whether a press there would reach it, and whether the window's own controls are there. */
  const controls = () => run(`(() => {
    const close = document.getElementById('image-close'), box = close.getBoundingClientRect(), strip = document.querySelector('#root .titlestrip');
    return { seen: getComputedStyle(close).visibility === 'visible', pressed: close.contains(document.elementFromPoint(box.left + box.width / 2, box.top + box.height / 2)), strip: !strip || getComputedStyle(strip).visibility === 'visible' };
  })()`);
  const there = (look) => look.seen && look.pressed && look.strip;
  const gone = (look) => !look.seen && !look.pressed;
  /** Which of how many is open, and which of the two controls is off. */
  const place = () => run(`(() => {
    const { at, count } = document.getElementById('image-viewer').dataset;
    return [at + '/' + count, document.getElementById('image-previous').disabled ? 'first' : '', document.getElementById('image-next').disabled ? 'last' : ''].filter(Boolean).join(' ');
  })()`);
  const list = () => run("({ view: state.view, top: shell.main.querySelector('.page').scrollTop, focus: document.activeElement?.dataset?.file ?? null, entries: back.entries })");
  const row = (index) => `#files .file-row:nth-child(${index})`;

  /** Opens a picture from Files, then one that waits in a message box: each is the only one there. */
  const covers = async (where) => {
    await until("state.files?.length === 1", "the demo's image in Files");
    await run("navigate('files'); true");
    await until(`Boolean(document.querySelector('${row(1)}'))`, "the row");
    await run(`document.querySelector('${row(1)}').click(); true`);
    await until(VIEWED, "the picture from Files");
    const file = await lies();
    check(`on a ${where} a picture from Files covers the whole page and lies wholly in it, with nothing to turn to`, whole(file), JSON.stringify(file));
    await shot(`viewer-${where}`);
    await run("closeSheet(); true");
    await sleep(400);
    const card = await run("state.cards.find((c) => c.title === 'Show delivery dates at checkout').id");
    await run(`openCard(${JSON.stringify(card)}); true`);
    await until(`state.detail?.card.id === ${JSON.stringify(card)} && document.querySelector('#message[data-card]')?.dataset.card === ${JSON.stringify(card)}`, "the conversation");
    await run(`(async () => {
      const canvas = document.createElement('canvas'); canvas.width = 300; canvas.height = 1500;
      const g = canvas.getContext('2d'); g.fillStyle = '#ffffff'; g.fillRect(0, 0, 300, 1500);
      attach(${JSON.stringify(card)}, [new File([await new Promise((done) => canvas.toBlob(done, 'image/png'))], 'tall.png', { type: 'image/png' })], () => []);
      return true;
    })()`);
    await until("Boolean(document.querySelector('#message-bar [data-action=\"open-waiting\"] img'))", "the picture waiting in the box");
    await sleep(400);
    await run("document.querySelector('#message-bar [data-action=\"open-waiting\"]').click(); true");
    await until(VIEWED, "the waiting picture");
    const waits = await lies();
    check(`on a ${where} a picture waiting in a message box does too`, whole(waits), JSON.stringify(waits));
    await run("closeSheet(); true");
    await sleep(400);
    check(`and on a ${where} it still waits there afterwards`, (await run("document.querySelectorAll('#message-bar .box-picture').length")) === 1);
    await run("closeCard(); true");
    await sleep(400);
  };

  const toRow = async (index) => {
    await run(`document.querySelector('${row(index)}').scrollIntoView({ block: 'center' }); true`);
    await sleep(150);
    return list();
  };

  try {
    await openDemo();
    await covers("desktop");
    await fillFiles();
    let before = await toRow(12);
    await clickAt(await middleOf(row(12)));
    await until(VIEWED, "the twelfth picture");
    const [width, height] = await run("[innerWidth, innerHeight]");
    await cdp("Input.dispatchMouseEvent", { type: "mouseMoved", x: width / 2, y: height / 2 });
    await cdp("Input.dispatchMouseEvent", { type: "mouseMoved", x: width / 2 + 5, y: height / 2 });
    const moved = Date.now();
    const first = await controls();
    await until(still, "the controls fading");
    const after = Date.now() - moved;
    await sleep(500);
    const hidden = await controls();
    check("on a desktop the controls, the window's own too, are gone 3 seconds after the mouse last moved, and take no press", there(first) && gone(hidden) && !hidden.strip && after > 2500, JSON.stringify({ first, hidden, after }));
    await cdp("Input.dispatchMouseEvent", { type: "mouseMoved", x: width / 2 + 40, y: height / 2 + 20 });
    await until(`!${still}`, "the controls back");
    await sleep(300);
    const again = await controls();
    check("and a movement of the mouse brings them back", there(again), JSON.stringify(again));
    await shot("viewer-desktop-turns");

    const places = [await place()];
    for (const key of ["ArrowRight", "ArrowLeft", "ArrowLeft"]) { await press(key); places.push(await place()); }
    check("the arrow keys turn it through the pictures of Files", places.join() === "12/25,13/25,12/25,11/25", places.join());
    await press("Escape");
    await until(closed, "the viewer left with Escape");
    let left = await list();
    check("Escape leaves it, with the list where it was and the focus on the picture pressed", before.top > 0 && left.view === "files" && left.top === before.top && left.focus === "extra-12", JSON.stringify({ before, left }));
    const ends = [];
    for (const [index, key] of [[1, "ArrowLeft"], [24, "ArrowRight"]]) {
      await toRow(index);
      await run(`document.querySelector('${row(index)}').click(); true`);
      await until(VIEWED, "a picture at the end of the list");
      for (let times = 0; times < 2; times++) { await press(key); ends.push(await place()); }
      await press("Escape");
      await until(closed, "the viewer left again");
    }
    check("and they stop at the ends", ends.join() === "1/25 first,1/25 first,25/25 last,25/25 last", ends.join());

    await sizePhone(390, 844);
    await cdp("Emulation.setTouchEmulationEnabled", { enabled: true, maxTouchPoints: 5 });
    await openDemo();
    await until("state.phone === true", "the phone layout");
    await covers("phone");
    await fillFiles();
    const finger = (x) => [{ x, y: 420, id: 1 }];
    const swipe = async (from, to) => {
      await cdp("Input.dispatchTouchEvent", { type: "touchStart", touchPoints: finger(from) });
      for (let step = 1; step <= 10; step++) {
        await cdp("Input.dispatchTouchEvent", { type: "touchMove", touchPoints: finger(from + ((to - from) * step) / 10) });
        await sleep(16);
      }
      await cdp("Input.dispatchTouchEvent", { type: "touchEnd", touchPoints: [] });
      await sleep(500);
      return place();
    };
    const openRow = async (index) => {
      const at = await toRow(index);
      await run(`document.querySelector('${row(index)}').click(); true`);
      await until(VIEWED, "a picture on a phone");
      return at;
    };
    const leave = async () => {
      await run("pressBack(); true");
      await until(closed, "the viewer left with Back");
      await sleep(300);
    };
    before = await openRow(12);
    await until(still, "the controls fading on a phone");
    await sleep(500);
    const away = await controls();
    await cdp("Input.dispatchTouchEvent", { type: "touchStart", touchPoints: finger(195) });
    await cdp("Input.dispatchTouchEvent", { type: "touchEnd", touchPoints: [] });
    await until(`!${still}`, "the controls after a tap");
    await sleep(300);
    const tapped = await controls();
    check("on a phone the controls go by themselves and take no press, and a tap brings them back", gone(away) && there(tapped), JSON.stringify({ away, tapped }));
    await shot("viewer-phone-turns");
    const swiped = [await swipe(330, 60), await swipe(60, 330), await swipe(60, 330)];
    check("a swipe turns it, either way", swiped.join() === "13/25,12/25,11/25", swiped.join());
    await leave();
    left = await list();
    check("one Back leaves it, with the list where it was", before.top > 0 && left.view === "files" && left.top === before.top && left.entries === before.entries, JSON.stringify({ before, left }));
    await openRow(1);
    const start = await swipe(60, 330);
    await leave();
    await openRow(25);
    const end = await swipe(330, 60);
    await leave();
    check("and a swipe stops at the ends", start === "1/25 first" && end === "25/25 last", `${start}, ${end}`);
  } finally {
    await cdp("Emulation.setTouchEmulationEnabled", { enabled: false });
    await cdp("Emulation.clearDeviceMetricsOverride", {});
    await cdp("Page.removeScriptToEvaluateOnNewDocument", { identifier: extra.result.identifier });
  }
};

/**
 * On a phone the system bars go while a picture is open: not behind the App's lock, and no longer than the picture is
 * there, however quickly it is left. The window grows by their room, and the list behind the picture stands where it stood.
 */
checks.viewer_whole_screen = async () => {
  const last = "document.querySelector('#files .file-row:nth-child(25)').click(); true";
  await sizePhone(390, 844);
  try {
    await openDemo();
    await until("state.phone === true && state.files?.length === 1", "the demo's image on a phone");
    // A phone's App, whose native side is counted instead of reached. It answers after `barsTake` ms.
    await run(`(() => {
      state.session.mobile = true;
      render();
      Object.assign(window, { barCalls: [], barsTake: 0, barsAsked: 0, barsCrossed: false });
      const standIn = window.invokeStandIn;
      window.invokeStandIn = async (command, args) => {
        if (command === "full_screen") {
          barCalls.push(args.on);
          barsAsked++;
          if (barsAsked > 1) barsCrossed = true;
          await new Promise((done) => setTimeout(done, barsTake));
          barsAsked--;
          return null;
        }
        const answer = await standIn(command, args);
        return command === "files_list" && window.extraFile ? [...window.extraFile, ...answer] : answer;
      };
      return true;
    })()`);
    await fillFiles();

    const calls = async (wait = 300) => { await sleep(wait); return (await run("barCalls.splice(0)")).join(); };
    const seen = {};
    await run(last);
    await until(VIEWED, "the picture");
    seen.open = await calls();
    await run("savePin('2580').then(() => { lockNow(); return true; })");
    seen.locked = await calls();
    await run("unlock(); true");
    seen.unlocked = await calls();
    await run("pressBack(); true");
    await until("!document.querySelector('.scrim')", "the picture left with Back");
    seen.left = await calls();
    check("the bars go with an open picture, are back behind the lock, go again once it is unlocked, and are back after Back", Object.values(seen).join("; ") === "true; false; true; false", JSON.stringify(seen));
    await run("forgetPin(); barsTake = 300; true");
    await run(last);
    await run("closeSheet(); true");
    const quick = await calls(1500);
    check("opened and closed at once, the last call is off, and it waits for the first one's answer", quick === "true,false" && !(await run("barsCrossed")), quick);

    await run("barsTake = 0; (() => { const page = shell.main.querySelector('.page'); page.scrollTop = page.scrollHeight; })(); true");
    await sleep(150);
    const stands = () => run(`(() => {
      const page = shell.main.querySelector('.page');
      return { top: page.scrollTop, below: Math.round(page.scrollHeight - page.clientHeight - page.scrollTop), page: root.offsetHeight, window: innerHeight, held: Boolean(root.style.width || root.style.height) };
    })()`);
    const before = await stands();
    await run(last);
    await until(VIEWED, "the last picture");
    await sizePhone(390, 916);
    await until("innerHeight === 916", "the window without bars");
    await sleep(300);
    const under = await stands();
    await shot("viewer-whole-screen");
    // The bars are back at once, well before the page would be let go of without them.
    await run("closeSheet(); true");
    await sizePhone(390, 844);
    await until("innerHeight === 844", "the window with its bars");
    await sleep(700);
    const after = await stands();
    check("the page behind keeps its size while the window has the bars' room", under.held && under.page === 844 && under.top === before.top, JSON.stringify({ before, under }));
    check("and Files, scrolled to its end, stands where it stood once they are back", before.top > 0 && before.below <= 1 && after.top === before.top && after.page === 844 && !after.held, JSON.stringify({ before, after }));
  } finally {
    await cdp("Emulation.clearDeviceMetricsOverride", {});
  }
};

/**
 * Drawing on a picture of the whiteboard while it is open full screen, with a finger on a phone. An arrow lies on the same
 * spot of the picture on the board, and the page goes with the next message. A sideways drag draws, two fingers zoom and
 * leave no stroke, and Undo there takes back nothing from before.
 */
checks.viewer_drawing = async () => {
  const click = (id) => run(`document.getElementById(${JSON.stringify(id)}).click(); true`);
  const settled = () => until("!wb.queue.length && !wb.flushing", "what was drawn taken");
  const touch = (type, ...points) => cdp("Input.dispatchTouchEvent", { type, touchPoints: points.map(([x, y], id) => ({ x, y, id })) });
  /** Where on screen a part of the open picture is: from 0, its left or top, to 1. */
  const onPicture = (fx, fy) => run(`(() => { const box = document.querySelector('#image-view .image-frame').getBoundingClientRect(); return [box.left + box.width * ${fx}, box.top + box.height * ${fy}]; })()`);
  /** One finger from one part of the picture to another. */
  const drag = async (from, to) => {
    const [[x, y], [toX, toY]] = [await onPicture(...from), await onPicture(...to)];
    await touch("touchStart", [x, y]);
    for (let step = 1; step <= 10; step++) {
      await touch("touchMove", [x + ((toX - x) * step) / 10, y + ((toY - y) * step) / 10]);
      await sleep(16);
    }
    await touch("touchEnd");
    await sleep(100);
    await settled();
  };
  /** Opens the board's first picture and presses Draw. */
  const open = async () => {
    await run("openWbPicture(wb.pieces.find((piece) => piece.number === 1)); true");
    await until(`${VIEWED} && !document.getElementById('image-draw').hidden && !document.getElementById('image-draw').disabled`, "the picture with Draw");
    await click("image-draw");
    await until("document.getElementById('image-draw').textContent === 'Done' && Boolean(document.getElementById('image-pen').offsetParent)", "the tools");
  };
  const leave = async () => {
    await click("image-close");
    await until("!document.querySelector('.scrim') && !viewer", "the picture closed");
  };
  /** What the user drew on the page, each as its kind and id, in the board's order. */
  const drawn = () => run("wb.pieces.filter((piece) => piece.by === 'you' && piece.kind !== 'picture').map((piece) => [piece.kind, piece.id])");
  const kinds = (pieces) => pieces.map(([kind]) => kind).join();

  await sizePhone(360, 780);
  await cdp("Emulation.setTouchEmulationEnabled", { enabled: true, maxTouchPoints: 5 });
  try {
    await openDemo();
    await until("state.phone === true", "the phone layout");
    const card = await run("state.cards.find((c) => c.title === 'Show delivery dates at checkout').id");
    await run(`selectProject(${JSON.stringify(card)}); navigate('whiteboard'); true`);
    await until(`state.view === 'whiteboard' && wb.loaded === ${JSON.stringify(card)} && Boolean(document.getElementById('wb-canvas'))`, "the whiteboard");
    // A second picture to turn to, the same one again, put there by another App: the page isn't changed here by it.
    await run(`(() => {
      const { image } = wb.pieces.find((piece) => piece.number === 1);
      const piece = { id: 'second', kind: 'picture', by: 'you', image, x: 360, y: 0, w: 320, h: 200 };
      return invoke('api', { method: 'POST', path: '/v1/cards/' + wb.cardId + '/whiteboard', body: { ops: [{ op: 'put', piece }] } }).then(() => true);
    })()`);
    await until("wb.pieces.some((piece) => piece.id === 'second')", "the second picture");

    const [from, to] = [[0.2, 0.3], [0.7, 0.6]];
    const unchanged = !(await run("whiteboardGoesWith(wb.cardId)"));
    await open();
    await click("image-arrow");
    await drag(from, to);
    const lies = await run(`(() => {
      const picture = wb.pieces.find((piece) => piece.number === 1), arrow = wb.pieces.find((piece) => piece.kind === 'arrow' && piece.by === 'you');
      return arrow ? arrow.points.map(([x, y]) => [(x - picture.x) / picture.w, (y - picture.y) / picture.h]) : null;
    })()`);
    await shot("viewer-drawing-phone");
    check("an arrow drawn with a finger on the open picture lies on the same spot of it on the board",
      Boolean(lies) && [from, to].every((spot, index) => spot.every((part, axis) => Math.abs(part - lies[index][axis]) < 0.01)), JSON.stringify(lies));
    await leave();
    await run(`(() => { const standIn = window.invokeStandIn; window.sentWith = null; window.invokeStandIn = (command, args) => { if (command === 'send_instruction') window.sentWith = args; return standIn(command, args); }; return true; })()`);
    await click("wb-send");
    await until("window.sentWith !== null", "the message sent");
    const sent = await run("window.sentWith");
    check("and the page goes with the next message", unchanged && sent.attachments?.length === 1, JSON.stringify({ unchanged, sent }));

    await open();
    await click("image-pen");
    let before = await drawn();
    await drag([0.9, 0.5], [0.1, 0.5]);
    let after = await drawn();
    const place = await run("(({ at, count }) => at + '/' + count)(document.getElementById('image-viewer').dataset)");
    check("while drawing, a sideways drag draws instead of turning", kinds(after.slice(before.length)) === "ink" && place === "1/2", JSON.stringify({ before, after, place }));
    before = after;
    const [[ax, ay], [bx, by]] = [await onPicture(0.4, 0.5), await onPicture(0.6, 0.5)];
    await touch("touchStart", [ax, ay]);
    await touch("touchMove", [ax - 20, ay]);
    const begun = await run("Boolean(viewer.stroke)");
    await touch("touchStart", [ax - 20, ay], [bx, by]);
    for (let step = 1; step <= 10; step++) {
      await touch("touchMove", [ax - 20 - step * 4, ay], [bx + step * 4, by]);
      await sleep(16);
    }
    await touch("touchEnd");
    await sleep(100);
    await settled();
    after = await drawn();
    const pinched = await run("({ scale: viewer.zoom.scale, stroke: Boolean(viewer.stroke) })");
    check("and two fingers zoom and leave no stroke", begun && pinched.scale > 1.3 && !pinched.stroke && JSON.stringify(after) === JSON.stringify(before), JSON.stringify({ begun, pinched, before, after }));
    await leave();

    before = await drawn();
    await open();
    const off = () => run("document.getElementById('image-undo').disabled");
    const undo = [await off()];
    await click("image-box");
    await drag([0.2, 0.2], [0.5, 0.7]);
    await click("image-pen");
    await drag([0.6, 0.3], [0.9, 0.6]);
    const added = kinds((await drawn()).slice(before.length));
    undo.push(await off());
    await click("image-undo");
    await settled();
    const left = kinds((await drawn()).slice(before.length));
    // The second one finds nothing that was drawn here any more.
    for (let times = 0; times < 2; times++) {
      for (const type of ["keyDown", "keyUp"]) await cdp("Input.dispatchKeyEvent", { type, key: "z", code: "KeyZ", windowsVirtualKeyCode: 90, modifiers: 2 });
      await settled();
    }
    after = await drawn();
    undo.push(await off());
    check("Undo there, and Ctrl+Z, take back what was drawn there and nothing from before", before.length === 2 && added === "box,ink" && left === "box"
      && JSON.stringify(after) === JSON.stringify(before) && undo.join() === "true,false,true", JSON.stringify({ before, added, left, after, undo }));
    await leave();
  } finally {
    await cdp("Emulation.setTouchEmulationEnabled", { enabled: false });
    await cdp("Emulation.clearDeviceMetricsOverride", {});
  }
};

/**
 * The + in a message box puts what the system's picker gives into it: pictures and text files, up to four together. A
 * file waits with its conversation, goes alone or with words, and shows as its name, which opens its text. What is no
 * text is refused with words.
 */
checks.attached = async () => {
  await openDemo();
  await run(`(() => {
    const standIn = window.invokeStandIn;
    window.sentWith = null;
    window.invokeStandIn = (command, args) => { if (command === 'send_instruction') window.sentWith = args; return standIn(command, args); };
    // A headless browser opens no picker, so what one would give is put into the input that a press on the + opens.
    const input = document.getElementById('attach-input');
    window.pickers = 0;
    input.click = () => { window.pickers++; };
    /** Presses the + of a bar and picks these: a picture \`width\` px wide, a file with \`text\`, or one with \`bytes\`. */
    window.pick = async (bar, files) => {
      const data = new DataTransfer();
      for (const { name, width, text, bytes } of files) {
        if (width) {
          const canvas = document.createElement('canvas'); canvas.width = width; canvas.height = 300;
          const g = canvas.getContext('2d'); g.fillStyle = '#0a6de6'; g.fillRect(0, 0, width, 300);
          data.items.add(new File([await new Promise((done) => canvas.toBlob(done, 'image/png'))], name, { type: 'image/png' }));
        } else data.items.add(new File([text ?? new Uint8Array(bytes)], name));
      }
      document.querySelector('#' + bar + ' [data-action="attach"]').click();
      input.files = data.files;
      input.dispatchEvent(new Event('change', { bubbles: true }));
      return true;
    };
    return true;
  })()`);
  const pick = (bar, ...files) => run(`pick('${bar}', ${JSON.stringify(files)})`);
  const waiting = (bar) => run(`({ pictures: document.querySelectorAll('#${bar} .box-picture').length, files: [...document.querySelectorAll('#${bar} .box-file')].map((chip) => chip.textContent) })`);
  const read = (bar, pictures, files) => until(`document.querySelectorAll('#${bar} .box-picture img').length === ${pictures} && document.querySelectorAll('#${bar} .box-file:not(.loading)').length === ${files}`, `${pictures} pictures and ${files} files in the box`);
  const open = async (id) => {
    await run(`openCard(${JSON.stringify(id)}); true`);
    await until(`state.detail?.card.id === ${JSON.stringify(id)} && document.querySelector('#message[data-card]')?.dataset.card === ${JSON.stringify(id)}`, "the conversation");
  };
  /** Where the + is: on the line of the words, left of them, with what waits above both. */
  const inLine = () => run(`(() => {
    const box = (selector) => document.querySelector('#message-bar ' + selector).getBoundingClientRect();
    const plus = box('.attach'), words = box('textarea'), row = box('.box-pictures'), send = box('.send');
    return { line: plus.top >= words.top - 2 && plus.bottom <= words.bottom + 2 && Math.abs(send.bottom - plus.bottom) < 3, left: plus.right <= words.left + 1, above: row.bottom <= plus.top + 1 };
  })()`);
  const NOTES = "Delivery dates\nMonday: the wool scarf <b>39</b>";
  const card = await run("state.cards.find((c) => c.title === 'Show delivery dates at checkout').id");
  const other = await run(`state.cards.find((c) => c.id !== ${JSON.stringify(card)} && c.stage === 'your_turn' && !c.room_id && !c.role && !c.terminal).id`);

  await open(card);
  await pick("message-bar", { name: "shot.png", width: 400 }, { name: "notes.txt", text: NOTES });
  await read("message-bar", 1, 1);
  const both = await waiting("message-bar");
  check("a press on the + opens the picker, and a picture and a text file go into the box", (await run("window.pickers")) === 1 && both.pictures === 1 && both.files.join() === "notes.txt", JSON.stringify(both));
  const desktop = await inLine();
  check("the + is on the line of the words, left of them, under what waits", desktop.line && desktop.left && desktop.above, JSON.stringify(desktop));
  await shot("attached-box");
  await sizePhone(390, 844);
  try {
    await until("state.phone === true && Boolean(document.querySelector('#message-bar .box-file'))", "the box on a phone");
    await sleep(300);
    const phone = await inLine();
    check("on a phone too", phone.line && phone.left && phone.above, JSON.stringify(phone));
    await shot("attached-box-phone");
  } finally {
    await cdp("Emulation.clearDeviceMetricsOverride", {});
    await until("state.phone === false && Boolean(document.querySelector('#message-bar .box-file'))", "the desktop layout");
  }
  await run("document.querySelector('#message-bar [aria-label=\"Remove notes.txt\"]').click(); true");
  const left = await waiting("message-bar");
  check("the cross takes the file off and leaves the picture", left.pictures === 1 && !left.files.length, JSON.stringify(left));
  await run("document.querySelector('#message-bar [aria-label=\"Remove picture\"]').click(); true");

  // It waits with its conversation, as typed words do.
  await pick("message-bar", { name: "notes.txt", text: NOTES });
  await read("message-bar", 0, 1);
  await open(other);
  check("another conversation's box is without the file", !(await waiting("message-bar")).files.length);
  await open(card);
  await read("message-bar", 0, 1);
  check("and it is still there after coming back", (await waiting("message-bar")).files.join() === "notes.txt");

  // Alone, it goes with words of its own, signed by one hash, and shows as its name on the user's side.
  await run("document.getElementById('send').click(); true");
  await until("window.sentWith !== null", "the message sent");
  const sent = await run("window.sentWith");
  check("a file alone is sent with words for it, signed by one hash", sent.text.startsWith("Read this file.") && sent.attachments?.length === 1 && /^[0-9a-f]{64}$/.test(sent.attachments[0]), JSON.stringify(sent));
  await until("Boolean(document.querySelector('#messages .message.image.you:not(.sending) [data-action=\"open-file\"]'))", "the file in the conversation");
  const tag = await run(`(() => {
    const tag = document.querySelector('#messages [data-action="open-file"]'), at = tag.getBoundingClientRect(), list = document.getElementById('messages').getBoundingClientRect();
    return { text: tag.textContent, right: at.left > list.left + list.width / 2 };
  })()`);
  check("it is a tag with its name on the user's side, and the box is empty again", tag.text === "notes.txt" && tag.right && !(await waiting("message-bar")).files.length, JSON.stringify(tag));
  await shot("attached-conversation");
  await run("document.querySelector('#messages [data-action=\"open-file\"]').click(); true");
  await until("Boolean(document.getElementById('file-view'))", "the file opened");
  const opened = await run("({ title: document.getElementById('sheet-title').textContent, text: document.getElementById('file-view').textContent, tags: document.getElementById('file-view').childElementCount })");
  check("a press on it opens its text, as text", opened.title === "notes.txt" && opened.text === NOTES && opened.tags === 0, JSON.stringify(opened));
  await run("closeSheet(); true");

  // What is no text is refused with words, and so is a fifth.
  await pick("message-bar", { name: "cart.zip", bytes: [80, 75, 0, 0] });
  const said = (words) => until(`document.getElementById('card-error').hidden === false && document.getElementById('card-error').textContent === ${JSON.stringify(words)}`, words);
  await said("cart.zip can't be sent. Pictures and text files can.");
  check("a file that is no text is refused, with words", !(await waiting("message-bar")).files.length);
  await pick("message-bar", ...["a.txt", "b.txt", "c.txt", "d.txt", "e.txt"].map((name) => ({ name, text: name })));
  await said("At most 4 pictures and files go with a message.");
  check("a fifth is refused, with words", (await waiting("message-bar")).files.join() === "a.txt,b.txt,c.txt,d.txt");

  // In a room both go together, and show under the post.
  await run("closeCard(); navigate('rooms'); true");
  await until("(rooms.list ?? []).some((room) => room.name === 'Launch')", "the rooms");
  await run("openRoomPage(rooms.list.find((room) => room.name === 'Launch').id); true");
  await until("Boolean(document.querySelector('#room-bar .attach'))", "the room's box");
  await pick("room-bar", { name: "notes.txt", text: NOTES }, { name: "shot.png", width: 400 });
  await read("room-bar", 1, 1);
  check("a room's box takes a picture and a text file together", (await waiting("room-bar")).files.join() === "notes.txt");
  await shot("attached-room-box");
  await run("document.getElementById('room-send').click(); true");
  const post = ".room-post:not(.sending) .room-pictures";
  await until(`Boolean(document.querySelector('${post} [data-action="open-file"]')) && Boolean(document.querySelector('${post} .image-thumb img'))`, "the picture and the file under the post");
  const under = await run(`({ pictures: document.querySelectorAll('${post} .image-thumb').length, files: [...document.querySelectorAll('${post} [data-action="open-file"]')].map((tag) => tag.textContent) })`);
  const leftOver = await waiting("room-bar");
  check("both show under the post once it is sent, and the box is empty again", under.pictures === 1 && under.files.join() === "notes.txt" && !leftOver.pictures && !leftOver.files.length, JSON.stringify({ under, leftOver }));
  await shot("attached-room");
  await run(`document.querySelector('${post} [data-action="open-file"]').click(); true`);
  await until("Boolean(document.getElementById('file-view'))", "the post's file opened");
  check("a press on the file's tag opens its text", (await run("document.getElementById('file-view').textContent")) === NOTES);
  await run("closeSheet(); true");
};

const wanted = process.argv.slice(2).length ? process.argv.slice(2) : Object.keys(checks);
try {
  for (const name of wanted) {
    if (!checks[name]) throw new Error(`there is no check called ${name}`);
    console.log(`-- ${name}`);
    await checks[name]();
  }
} catch (error) {
  failures++;
  console.log(`FAIL ${error.message}`);
}
for (const problem of problems) { failures++; console.log(`FAIL the page threw: ${problem}`); }
console.log(failures ? `${failures} failed` : "all passed");
finish(failures ? 1 : 0);
