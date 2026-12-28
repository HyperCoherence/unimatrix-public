// ---- the lock ------------------------------------------------------------------------------
// With Lock on, this device's App hides behind a PIN pad whenever it is minimised or sent to the
// background, and when it starts. Only the screen is hidden: voice, alerts and the agents carry on, and
// whatever waits on a Confirm waits until the App is unlocked. The switch and a salted hash of the PIN
// are kept in this device's storage and never sent anywhere, so each device has its own lock, or none.
//
// Checking a PIN (`checkPin`) is apart from unlocking (`unlock`), so another way in, such as a
// fingerprint, can call `unlock` after its own check.

const LOCK = "unimatrix.lock";
const LOCK_TRIES = "unimatrix.lock-tries";
const PIN_MIN = 4;
const PIN_ROUNDS = 100000;
const lockScreen = { node: null, pad: null, shut: new Set(), focus: null };

/** This device's lock: its PIN's salt, hash and length. None while Lock is off. */
function lockRecord() {
  try {
    const record = JSON.parse(localStorage.getItem(LOCK) || "null");
    return record?.hash && record?.salt ? record : null;
  } catch { return null; }
}

const lockOn = () => Boolean(lockRecord());
const isLocked = () => Boolean(lockScreen.node);

const pinBase64 = (bytes) => btoa(String.fromCharCode(...bytes));
const fromPinBase64 = (text) => Uint8Array.from(atob(text), (character) => character.charCodeAt(0));

async function pinHash(pin, salt, rounds) {
  // Only a page the webview counts as secure has these, and without them no PIN is kept at all.
  if (!globalThis.crypto?.subtle) throw "This device cannot keep a PIN safely.";
  const key = await crypto.subtle.importKey("raw", new TextEncoder().encode(pin), "PBKDF2", false, ["deriveBits"]);
  const bits = await crypto.subtle.deriveBits({ name: "PBKDF2", hash: "SHA-256", salt, iterations: rounds }, key, 256);
  return pinBase64(new Uint8Array(bits));
}

/** Keeps a new PIN, as a salted hash, which turns Lock on. */
async function savePin(pin) {
  if (!/^\d+$/.test(pin) || pin.length < PIN_MIN) throw `A PIN has at least ${PIN_MIN} digits.`;
  const salt = crypto.getRandomValues(new Uint8Array(16));
  const hash = await pinHash(pin, salt, PIN_ROUNDS);
  localStorage.setItem(LOCK, JSON.stringify({ salt: pinBase64(salt), hash, length: pin.length, rounds: PIN_ROUNDS }));
  localStorage.removeItem(LOCK_TRIES);
}

function forgetPin() {
  localStorage.removeItem(LOCK);
  localStorage.removeItem(LOCK_TRIES);
}

/** Wrong PINs in a row, and until when the next one waits. Kept, so closing the App does not end a wait. */
function pinTries() {
  try { return { count: 0, until: 0, ...JSON.parse(localStorage.getItem(LOCK_TRIES) || "{}") }; } catch { return { count: 0, until: 0 }; }
}

/** Seconds before another PIN may be tried. */
const pinWait = () => Math.max(0, Math.ceil((pinTries().until - Date.now()) / 1000));

/** Whether `pin` is this device's. From the third wrong one on, each makes the next wait longer; a right one ends that. */
async function checkPin(pin) {
  const record = lockRecord();
  if (!record || pinWait()) return false;
  if (await pinHash(pin, fromPinBase64(record.salt), record.rounds ?? PIN_ROUNDS) === record.hash) {
    localStorage.removeItem(LOCK_TRIES);
    return true;
  }
  const count = pinTries().count + 1;
  // Five seconds after the third, doubling each time, up to five minutes.
  const wait = count < 3 ? 0 : Math.min(300, 5 * 2 ** (count - 3));
  try { localStorage.setItem(LOCK_TRIES, JSON.stringify({ count, until: Date.now() + wait * 1000 })); } catch { /* kept until the App closes */ }
  return false;
}

/** Holds a pad while wrong PINs make it wait, counting down in its notice. */
function waitOut(pad, notice) {
  clearTimeout(pad.waiting);
  const left = pinWait();
  pad.hold(left > 0);
  if (!left) return;
  showNotice(notice, `Try again in ${left} s`);
  pad.waiting = setTimeout(() => {
    if (!pad.node.isConnected) return;
    if (pinWait()) { waitOut(pad, notice); return; }
    pad.hold(false);
    notice.hidden = true;
  }, 1000);
}

/** Checks a PIN typed on a pad against this device's, saying in `notice` what is wrong. */
async function padCheck(pad, notice, pin) {
  if (pinWait()) { waitOut(pad, notice); return false; }
  let right = false;
  try {
    right = await checkPin(pin);
  } catch (error) {
    showNotice(notice, error);
    return false;
  }
  if (right) return true;
  pad.refuse();
  showNotice(notice, "Wrong PIN");
  waitOut(pad, notice);
  return false;
}

// ---- locked ---------------------------------------------------------------------------------

/** Locks the App now, if Lock is on here: nothing but the PIN pad shows until the PIN is right. */
function lockNow() {
  if (isLocked() || !lockOn()) return;
  const notice = h("div", { class: "notice", id: "lock-error", role: "alert", hidden: true });
  const pad = pinPad({
    id: "lock-pad", length: lockRecord().length, tip: "Locked on this device. Lock is in Settings.",
    done: async (pin) => { if (await padCheck(pad, notice, pin)) unlock(); },
  });
  const mobile = /Android|iPhone|iPad|iPod/.test(navigator.userAgent) || document.documentElement.classList.contains("mobile");
  lockScreen.focus = document.activeElement;
  lockScreen.focus?.blur?.();
  // A tooltip floats above everything, the lock included, so one about what is now hidden goes.
  hideTip();
  lockScreen.pad = pad;
  lockScreen.node = h("div", { class: "lock-screen", id: "lock-screen", role: "dialog", "aria-modal": "true", "aria-label": "Locked" },
    // The window can still be moved, minimised and closed.
    mobile ? null : h("div", { class: "titlestrip", "data-tauri-drag-region": "" }, windowControls("Close", "lock-win")),
    h("div", { class: "lock-pad" }, pad.node, notice));
  document.body.append(lockScreen.node);
  document.documentElement.classList.add("locked");
  shutOut();
  // The keyboard reaches the pad without focus on its field, so its tooltip waits for the pointer.
  waitOut(pad, notice);
}

/** Shows the App again. The PIN, or another check, has said it may. */
function unlock() {
  if (!isLocked()) return;
  clearTimeout(lockScreen.pad.waiting);
  lockScreen.node.remove();
  lockScreen.node = lockScreen.pad = null;
  document.documentElement.classList.remove("locked");
  for (const node of lockScreen.shut) node.inert = false;
  lockScreen.shut.clear();
  const back = lockScreen.focus;
  lockScreen.focus = null;
  // A phone would raise its keyboard for a box focused again, so only a desktop gets its focus back.
  if (back?.isConnected && !document.documentElement.classList.contains("phone")) back.focus({ preventScroll: true });
  if (typeof paint === "function") paint();
}

/** Everything but the lock screen is out of reach: no focus, no pointer, nothing read out. */
function shutOut() {
  for (const node of document.body.children) {
    if (node === lockScreen.node || node.inert) continue;
    node.inert = true;
    lockScreen.shut.add(node);
  }
  // A sheet that opened behind the lock may have taken focus as it opened.
  if (!lockScreen.node.contains(document.activeElement)) document.activeElement?.blur?.();
}

// What opens while locked, such as a sheet with an agent's question, is out of reach too.
new MutationObserver(() => { if (isLocked()) shutOut(); }).observe(document.body, { childList: true });

// While locked, the keyboard reaches only the PIN pad. A digit typed must never answer an agent's question,
// and Escape must not close what waits behind the pad.
addEventListener("keydown", (event) => {
  if (!isLocked()) return;
  event.stopImmediatePropagation();
  if (event.key === "Tab") return;
  if (event.ctrlKey || event.metaKey || event.altKey || lockScreen.pad.key(event.key)) event.preventDefault();
}, true);
// The rest of a key press goes nowhere either: Space presses a button as the key comes up.
for (const type of ["keyup", "keypress"]) {
  addEventListener(type, (event) => {
    if (!isLocked() || lockScreen.node.contains(event.target)) return;
    event.stopImmediatePropagation();
    event.preventDefault();
  }, true);
}

// Minimised or sent to the background, on a desktop or a phone. Only losing focus to another window does not lock.
document.addEventListener("visibilitychange", () => { if (document.visibilityState === "hidden") lockNow(); });

// A desktop webview is not always told it is hidden when its window is minimised, so the window is asked too:
// after a change of size, and a moment after it loses focus, which is how minimising starts.
(() => {
  let win = null;
  try { win = window.__TAURI__?.window?.getCurrentWindow?.(); } catch { return; }
  if (!win?.isMinimized) return;
  const look = async () => {
    if (!lockOn() || isLocked()) return;
    try {
      if (await win.isMinimized() || (win.isVisible && !(await win.isVisible()))) lockNow();
    } catch { /* a window that cannot say is not locked by it */ }
  };
  const listen = (subscribe) => { try { Promise.resolve(subscribe()).catch(() => {}); } catch { /* not offered here */ } };
  if (win.onResized) listen(() => win.onResized(look));
  if (win.onFocusChanged) listen(() => win.onFocusChanged(({ payload }) => { if (!payload) setTimeout(look, 400); }));
})();

// ---- Settings ---------------------------------------------------------------------------------

/** Settings: Lock and its PIN, both on this device only. */
function lockGroup() {
  const on = lockOn();
  return h("div", { class: "group", id: "lock-settings" },
    settingRow("Lock", toggle({
      id: "app-lock", on, label: "Lock",
      tip: on ? "Asks for this device's PIN when the App is minimised or in the background" : "Asks for a PIN when the App is minimised or in the background, on this device only",
      change: (next) => (next ? newPin() : currentPin(() => { forgetPin(); lockChanged(); })),
    })),
    on ? settingRow("PIN", h("button", { class: "btn", id: "change-pin", onClick: () => currentPin(() => newPin()) }, "Change")) : null);
}

function lockChanged() {
  if (typeof paintMain === "function" && state.view === "settings" && !state.openCard) paintMain(false);
}

const pinActions = (...buttons) => h("div", { class: "sheet-actions" },
  h("button", { class: "btn", id: "pin-cancel", onClick: closeSheet }, "Cancel"), buttons);

/** Asks for a new PIN, then for it again, and keeps it. `problem` says why it is asked again. */
function newPin(problem = "") {
  const notice = h("div", { class: "notice", id: "pin-error", role: "alert", hidden: true });
  const next = h("button", { class: "btn primary", id: "pin-next", disabled: true, onClick: () => pad.key("Enter") }, "Next");
  const pad = pinPad({
    id: "pin-pad",
    change: (count) => { next.disabled = count < PIN_MIN; notice.hidden = true; },
    done: (pin) => {
      if (pin.length < PIN_MIN) { showNotice(notice, `At least ${PIN_MIN} digits`); return; }
      repeatPin(pin);
    },
  });
  openSheet("New PIN", pad.node, notice, pinActions(next));
  if (problem) showNotice(notice, problem);
}

function repeatPin(first) {
  const notice = h("div", { class: "notice", id: "pin-error", role: "alert", hidden: true });
  const save = h("button", { class: "btn primary", id: "pin-save", disabled: true, onClick: () => pad.key("Enter") }, "Save");
  const pad = pinPad({
    id: "pin-pad", length: first.length,
    change: (count) => { save.disabled = count < PIN_MIN; },
    done: async (pin) => {
      if (pin !== first) { newPin("The PINs differ"); return; }
      try {
        await savePin(pin);
      } catch (error) {
        showNotice(notice, error);
        return;
      }
      closeSheet();
      lockChanged();
    },
  });
  openSheet("Repeat the PIN", pad.node, notice, pinActions(save));
}

/** Asks for this device's PIN, then does `then`. A wrong one counts toward the same wait as on the lock screen. */
function currentPin(then) {
  const record = lockRecord();
  if (!record) { then(); return; }
  const notice = h("div", { class: "notice", id: "pin-error", role: "alert", hidden: true });
  const pad = pinPad({
    id: "pin-pad", length: record.length,
    done: async (pin) => {
      if (!(await padCheck(pad, notice, pin))) return;
      closeSheet();
      then();
    },
  });
  openSheet("Current PIN", pad.node, notice, pinActions());
  waitOut(pad, notice);
}

// The App starts locked, so closing and opening it again is no way around the PIN.
lockNow();
