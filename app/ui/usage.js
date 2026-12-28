// Usage: how much of each agent program's plan is left. A ring per program beside the settings gear, with its maker's
// mark in the middle, shows the tightest limit that covers the whole program; hover says every limit, and a press opens
// the Usage sheet with all of them. Each machine reads its programs through their own sign-ins (`/v1/usage`), and answers
// with what it read last while it reads again behind that answer.

// Asked this often while the App is followed, and while a machine reads its programs this often and this many times.
const USAGE_EVERY = 60000;
const USAGE_LOOK_EVERY = 2000;
const USAGE_LOOKS = 15;
// Figures older than this, in seconds, may have changed since.
const USAGE_OLD = 15 * 60;
// What is left, in percent, from which a limit is low, and from which it is critical.
const USAGE_LOW = 25;
const USAGE_CRITICAL = 10;

// Which look at the machines is the latest, the next one while they read, and whether Refresh is on its way to them.
const usageLook = { turn: 0, timer: null, pressed: false };

/**
 * Asks every machine what is left, and again every 2 s while one of them reads its programs. A later call takes over
 * from one still looking. A machine that does not answer changes nothing on screen but how old its figures are.
 */
async function loadUsage(looks = USAGE_LOOKS) {
  if (!watchesLive()) return;
  const turn = ++usageLook.turn;
  clearTimeout(usageLook.timer);
  const rows = await api("GET", "/v1/usage").catch(() => null);
  if (turn !== usageLook.turn) return;
  if (Array.isArray(rows)) state.usage = rows;
  paintUsage();
  if (looks > 0 && usageBeingRead()) usageLook.timer = setTimeout(() => loadUsage(looks - 1), USAGE_LOOK_EVERY);
}

/** Has every machine read its programs again. What it answers lacks the machines that are off, so all of them are asked after it. */
async function refreshUsage() {
  usageLook.pressed = true;
  paintUsage();
  await api("GET", "/v1/usage?refresh=1").catch(() => null);
  await loadUsage();
  usageLook.pressed = false;
  paintUsage();
}

/** Whether a machine is reading its programs. One that is off said so before it went. */
const usageBeingRead = () => state.usage.some((row) => row.refreshing && machineOnline(row.machine_id));
const refreshingUsage = () => usageLook.pressed || usageBeingRead();

// ---- what the machines said, as one --------------------------------------------------

/** A time to the minute, as a program may give the second before the hour. */
const toMinute = (at) => Math.round(at / 60) * 60;

/**
 * A program's accounts on the paired machines, the one with the least left first, those never read last. Machines
 * signed in to the same account have one plan between them, and whichever read it last speaks for it. A program that
 * names no account is told apart by when its longest limit resets.
 */
function usageAccounts(harness, now = Date.now() / 1000) {
  const accounts = new Map();
  for (const row of state.usage.filter((one) => one.harness === harness)) {
    const longest = row.windows.filter((one) => one.whole).sort((a, b) => (b.minutes ?? 0) - (a.minutes ?? 0))[0];
    const key = row.account ?? (longest?.resets_at ? `resets ${toMinute(longest.resets_at)}` : `on ${row.machine_id}`);
    accounts.set(key, [...(accounts.get(key) ?? []), row]);
  }
  return [...accounts.values()].map((rows) => {
    const said = rows.reduce((newest, row) => ((row.read_at ?? 0) > (newest.read_at ?? 0) ? row : newest));
    const tightest = said.windows.filter((one) => one.whole).sort((a, b) => a.left - b.left)[0] ?? null;
    const over = Boolean(tightest?.resets_at) && tightest.resets_at <= now;
    return {
      machines: joinNames([...new Set(rows.map((row) => row.machine_name))]),
      windows: said.windows, readAt: said.read_at, left: tightest ? tightest.left : null,
      // Read for the first time just now, so there is nothing to say of it yet.
      coming: !said.read_at && !said.failed,
      stale: Boolean(said.read_at) && (said.failed || now - said.read_at > USAGE_OLD || over),
    };
  }).sort((a, b) => (a.left ?? 101) - (b.left ?? 101));
}

/** The account a program's ring shows: the tightest of those up to date, or of all when none is. */
const ringAccount = (accounts) => {
  const read = accounts.filter((account) => account.left !== null);
  return read.find((account) => !account.stale) ?? read[0] ?? null;
};

const usageLevel = (left) => (left <= USAGE_CRITICAL ? "critical" : left <= USAGE_LOW ? "low" : "ok");

/** How long a limit runs: "Week", "5 hours", "1 day". */
function spanWords(minutes) {
  if (minutes === 7 * 1440) return "Week";
  const [count, word] = minutes >= 1440 ? [Math.round(minutes / 1440), "day"] : [Math.max(1, Math.round(minutes / 60)), "hour"];
  return `${count} ${word}${count === 1 ? "" : "s"}`;
}

/** A limit by what it covers and how long it runs: "Week", "Fable, week". */
function limitWords({ name, minutes }) {
  const span = minutes ? spanWords(minutes) : "";
  if (!name) return span || "Limit";
  return span ? `${name}, ${span.toLowerCase()}` : name;
}

/** When a limit resets, in this device's time: "Mon 11:00". */
function resetWords(at) {
  const date = new Date(toMinute(at) * 1000);
  return `${dayWords(date)} ${pad(date.getHours())}:${pad(date.getMinutes())}`;
}

/** A ring's tooltip: the program, then a line per limit, and how old the figures are when they are out of date. */
function usageTip(harness, account, several) {
  const now = Date.now() / 1000;
  const untouched = (one) => one.left === 100 && !one.resets_at;
  const line = (one) => {
    const resets = one.resets_at ? `, ${one.resets_at <= now ? "reset" : "resets"} ${resetWords(one.resets_at).replace(/^To/, "to")}` : "";
    return `${limitWords(one)}: ${one.left}% left${resets}`;
  };
  // Models that nothing was used of, in none of their limits, take one line.
  const unused = (name) => Boolean(name) && account.windows.filter((one) => one.name === name).every(untouched);
  const lines = account.windows.map((one) => (unused(one.name) ? `${one.name}: 100% left` : line(one)));
  return [
    several ? `${HARNESS[harness]} on ${account.machines}` : HARNESS[harness],
    ...new Set(lines),
    account.stale ? `Read ${ago(account.readAt)}` : null,
  ].filter(Boolean).join("\n");
}

// ---- the rings -----------------------------------------------------------------------

/** The programs with a ring, in the order the App names them, and all that each ring says. */
function ringsNow() {
  return Object.keys(HARNESS).map((harness) => {
    const accounts = usageAccounts(harness);
    const account = ringAccount(accounts);
    return account && {
      harness, left: account.left, stale: account.stale,
      tip: usageTip(harness, account, accounts.filter((one) => one.left !== null).length > 1),
    };
  }).filter(Boolean);
}

/** A ring `size` px wide, filled clockwise from the top. Fixed markup, with numbers only. */
function ringMark(left, size) {
  const [middle, radius, share] = [size / 2, (size - 3) / 2, Math.max(0, Math.min(100, Number(left) || 0))];
  const circle = (name, more = "") => `<circle class="${name}" cx="${middle}" cy="${middle}" r="${radius}" ${more}/>`;
  const arc = share <= 0 ? ""
    : share >= 100 ? circle("arc")
      : circle("arc", `pathLength="100" stroke-dasharray="${share} 100" stroke-linecap="round" transform="rotate(-90 ${middle} ${middle})"`);
  const span = h("span", { class: "usage-arc" });
  span.innerHTML = `<svg width="${size}" height="${size}" viewBox="0 0 ${size} ${size}" fill="none" stroke-width="3" aria-hidden="true">${circle("track")}${arc}</svg>`;
  return span;
}

/** A program's mark where its name is said beside it or on what holds it, so the mark itself is only drawn. */
function drawnMark(harness, size) {
  const mark = harnessMark(harness, size);
  for (const name of ["role", "aria-label", "data-tip", "aria-description"]) mark.removeAttribute(name);
  return mark;
}

function usageRing({ harness, left, stale, tip }) {
  return h("button", {
    class: "usage-ring", "data-harness": harness, "data-left": left, "data-level": usageLevel(left), "data-stale": stale ? "" : null,
    "aria-label": `${HARNESS[harness]}, ${left}% left`, "data-tip": tip, "data-lines": "", onClick: () => openUsage(harness),
  }, ringMark(left, state.phone ? 26 : 30), drawnMark(harness, state.phone ? 11 : 13));
}

/** The rings, for the side menu's foot and a phone's top bar. Nothing until a machine has said what is left. */
function usageRings() {
  const host = h("div", { class: "usage" });
  fillUsageRings(host, ringsNow());
  return host;
}

/** Draws the rings again when what they say has changed. The keyboard stays on the ring it was on. */
function fillUsageRings(host, rings) {
  const said = JSON.stringify(rings);
  if (host.said === said) return;
  host.said = said;
  const focused = host.contains(document.activeElement) ? document.activeElement.dataset.harness : null;
  replace(host, rings.map(usageRing));
  if (focused) host.querySelector(`.usage-ring[data-harness="${focused}"]`)?.focus({ preventScroll: true });
}

/** Shows new figures wherever they are on screen. The page around them stays as it is. */
function paintUsage() {
  const rings = ringsNow();
  for (const host of document.querySelectorAll(".usage")) fillUsageRings(host, rings);
  const sheet = document.getElementById("usage-sheet");
  if (!sheet) return;
  fillUsageSheet(sheet);
  const button = document.getElementById("refresh-usage");
  const busy = refreshingUsage();
  button.disabled = busy;
  if (busy) button.setAttribute("aria-busy", "true"); else button.removeAttribute("aria-busy");
}

// ---- the Usage sheet -----------------------------------------------------------------

/** Every limit of every program, for each account, and Refresh. */
function openUsage(harness) {
  openSheet("Usage", h("div", { class: "usage-sheet", id: "usage-sheet" }),
    h("div", { class: "sheet-actions" }, h("button", { class: "btn", id: "refresh-usage", ...pressedLook(refreshingUsage()), onClick: refreshUsage }, "Refresh")));
  // The ring that opened it may have been drawn again since, and the keyboard goes back to the one in its place.
  document.querySelector(".scrim").addEventListener("close", () => {
    if (!state.phone && document.activeElement === document.body) document.querySelector(`.usage-ring[data-harness="${harness}"]`)?.focus({ preventScroll: true });
  });
  paintUsage();
  loadUsage();
}

function fillUsageSheet(sheet) {
  const programs = Object.keys(HARNESS).map((harness) => {
    const accounts = usageAccounts(harness);
    return { harness, accounts: accounts.map((account) => ({ ...account, note: accountNote(account) })) };
  }).filter(({ accounts }) => accounts.length);
  // How today's times read changes at midnight, with nothing read since.
  const said = JSON.stringify([programs, new Date().toDateString()]);
  if (sheet.said === said) return;
  sheet.said = said;
  replace(sheet, programs.map(usageProgram));
}

/** What is said beside an account whose figures are not up to date, or of which there are none. */
function accountNote({ windows, readAt, stale, coming }) {
  if (stale) return `Not read since ${saidAt(readAt)}`;
  return windows.length || coming ? "" : "Couldn't be read";
}

function usageProgram({ harness, accounts }) {
  const several = accounts.length > 1;
  const note = (account) => (account.note ? h("span", { class: "usage-note" }, account.note) : null);
  return h("section", { class: "usage-program", "data-harness": harness },
    h("div", { class: "usage-name" }, drawnMark(harness, 16), h("h3", {}, HARNESS[harness]), several ? null : note(accounts[0])),
    accounts.map((account) => h("div", { class: "usage-account", "data-machines": account.machines, "data-stale": account.stale ? "" : null },
      several ? h("div", { class: "usage-machines" }, h("span", {}, account.machines), note(account)) : null,
      account.windows.map(usageLimit))));
}

/** One limit: what it covers, what is left of it, and when it resets. */
function usageLimit(limit) {
  return h("div", { class: "usage-limit", "data-limit": limitWords(limit), "data-left": limit.left, "data-level": usageLevel(limit.left) },
    h("span", {}, limitWords(limit)),
    h("span", { class: "usage-left" }, `${limit.left}% left`),
    h("span", { class: "usage-resets" }, limit.resets_at ? h("span", { "data-tip": fullTime(toMinute(limit.resets_at)) }, resetWords(limit.resets_at)) : null));
}
