// Text from agents and from the network is only ever placed with textContent,
// because this page is able to ask the App to sign instructions.
function h(tag, props, ...children) {
  const node = document.createElement(tag);
  for (const [key, value] of Object.entries(props || {})) {
    if (value === undefined || value === null || value === false) continue;
    if (key.startsWith("on")) node.addEventListener(key.slice(2).toLowerCase(), value);
    else if (key === "class") node.className = value;
    else if (key === "value") node.value = value;
    else if (key === "disabled" || key === "hidden" || key === "selected") node[key] = true;
    else node.setAttribute(key, value);
    // A tooltip is also read out, since a screen reader never sees it appear.
    if (key === "data-tip" && !props["aria-description"]) node.setAttribute("aria-description", value);
  }
  for (const child of children.flat()) {
    if (child === null || child === undefined || child === false) continue;
    node.append(child.nodeType ? child : document.createTextNode(String(child)));
  }
  return node;
}

// The Task Hub an App or a machine uses until another address is entered.
const DEFAULT_HUB = "https://unimatrix-eu.identivero.com";

function replace(parent, ...children) {
  parent.replaceChildren(...children.flat().filter(Boolean));
}

// The page's one way to its native side. A stand-in may answer in its place,
// such as the App's demo, which never reaches the native side at all.
const invoke = (command, args) => (window.invokeStandIn ?? window.__TAURI__.core.invoke)(command, args);

/**
 * A message from anywhere, a machine's or the Task Hub's included, as a sentence:
 * a capital first letter and a full stop. They are written in many places, some in lower case. One that
 * begins with a file's name, such as notes.txt, keeps it as it is written.
 */
function sentence(message) {
  const text = String(message ?? "").trim().replace(/^Error:\s*/, "");
  if (!text) return "";
  const capital = /^\S+\.\w/.test(text) ? text : text[0].toUpperCase() + text.slice(1);
  return /[.!?)]$/.test(capital) ? capital : `${capital}.`;
}

/** Puts an error in the notice beside what it is about, where it stays until the next try. */
function showNotice(node, message) {
  if (!node) { toast(message); return; }
  node.textContent = sentence(message);
  node.hidden = !node.textContent;
}

let toastTimer;
function toast(message) {
  document.querySelector(".toast")?.remove();
  const node = h("div", { class: "toast", role: "status" }, sentence(message));
  document.body.append(node);
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => node.remove(), 4500);
}

/**
 * A choice of one value from a few, side by side. `tabs` switches what is shown, such as a
 * page; otherwise it is a setting. The arrow keys move the choice, as in any radio group.
 */
function segmented(options, current, onChange, { tabs = false, label } = {}) {
  const group = options.map(([value]) => value).join("|");
  return h("div", {
    class: "segmented", role: tabs ? "tablist" : "radiogroup", "aria-label": label, "data-choices": group,
    onKeydown: (event) => {
      const step = { ArrowRight: 1, ArrowDown: 1, ArrowLeft: -1, ArrowUp: -1 }[event.key];
      if (!step) return;
      event.preventDefault();
      const at = options.findIndex(([value]) => value === current);
      const next = options[(at + step + options.length) % options.length][0];
      onChange(next);
      // The control is usually drawn again by then, so focus finds the new one.
      const labelMatch = label ? `[aria-label="${CSS.escape(label)}"]` : "";
      requestAnimationFrame(() => document.querySelector(`.segmented[data-choices="${CSS.escape(group)}"]${labelMatch} [data-value="${CSS.escape(next)}"]`)?.focus());
    },
  },
    options.map(([value, text, tip]) =>
      h("button", {
        class: value === current ? "active" : "",
        role: tabs ? "tab" : "radio",
        [tabs ? "aria-selected" : "aria-checked"]: value === current ? "true" : "false",
        tabindex: value === current || (current === undefined && value === options[0][0]) ? "0" : "-1",
        "data-value": value,
        "data-tip": tip,
        onClick: () => { if (value !== current) onChange(value); },
      }, text)));
}

/** One row of Settings, in both programs: what it is about, then its value or control. */
function settingRow(label, ...control) {
  return h("div", { class: "setting-row" }, h("div", { class: "setting-label truncate" }, label), h("div", { class: "setting-control" }, control));
}

/** A row that leads with a name, such as a machine's or an App's, which takes the room it needs. */
function namedRow(name, attributes, ...control) {
  return h("div", { class: "setting-row named", ...attributes }, h("div", { class: "setting-label truncate" }, name), h("div", { class: "setting-control" }, control));
}

/** A switch that saves at once. `change` is given the new setting, and a refusal is shown. */
function toggle({ id, on, label, tip, change }) {
  return h("button", {
    class: `toggle ${on ? "on" : ""}`, role: "switch", id, "data-tip": tip,
    "aria-checked": on ? "true" : "false", "aria-label": label,
    onClick: async () => {
      try {
        await change(!on);
      } catch (error) { toast(error); }
    },
  });
}

/** The release of a version such as `0.2.14 (1a2b3c4)`: `0.2`. Builds of one release work together. */
const releaseOf = (version) => (version || "").split(" ")[0].split(".").slice(0, 2).join(".");

// ---- project access, shared by the Bridge window and its remote in the App ------------

const ROLE_CHOICES = [
  ["plan", "Plan", "Talk, plan and add board cards without approving work."],
  ["proceed", "Proceed", "Also approve plans and start board cards. The work runs as the machine's user."],
  ["allow", "Proceed and Allow", "Also allow commands the agent asks to run. Secrets stay with the owner."],
];
const ROLE_WORD = Object.fromEntries(ROLE_CHOICES.map(([role, word]) => [role, word]));
const CODEX_PRIVATE = "Codex can read outside the project while planning. Switch agents to share this project.";
const personName = (person) => person.name || person.device || "App";
const peopleOn = (people, id) => people.filter((person) => person.owner || person.projects?.[id]);

/** Each pairing grants a device access. Distinguish two devices even when the owner signed both with the same name. */
function personLabel(person, people) {
  const name = personName(person);
  const same = people.filter((other) => other !== person && personName(other) === name);
  if (!same.length) return name;
  const device = person.device && person.device !== name && !same.some((other) => other.device === person.device);
  return `${name} (${device ? person.device : person.app_id.slice(0, 6)})`;
}

/** The Bridge owns the list. An older Bridge or an App with no permission returns no list at all. */
function projectPeople(project, access) {
  const host = h("div", { class: "facts-people", id: "card-people", tabindex: "-1", hidden: !access, "data-project": project.name });
  if (!access) return host;
  const load = async () => {
    replace(host, h("div", { class: "spread" }, h("h3", {}, "People"), h("span", { class: "muted", role: "status" }, "Loading")));
    try {
      const people = await access.list();
      if (!host.isConnected) return;
      if (!Array.isArray(people)) { host.hidden = true; return; }
      const here = peopleOn(people, project.id);
      const others = people.filter((person) => !person.owner && !person.projects?.[project.id]);
      const edit = (person) => openProjectRole(project, access, load, person, personLabel(person, people));
      const invite = (event) => {
        const byCode = () => openProjectRole(project, access, load);
        if (!others.length) return byCode();
        openMenu(event.currentTarget, [
          { label: "App code", id: "invite-by-code", action: true, onSelect: byCode },
          ...others.map((person) => ({ label: personLabel(person, people), attributes: { "data-app": person.app_id }, onSelect: () => edit(person) })),
        ], { listbox: true, label: "Invite" });
      };
      replace(host,
        h("div", { class: "spread" }, h("h3", {}, "People"),
          project.harness === "codex"
            ? h("span", { class: "state muted", id: "codex-owners", "data-tip": CODEX_PRIVATE }, "Owners only")
            : h("button", { class: "link-btn", id: "card-invite", "data-project": project.name,
              "data-tip": `Give access on ${access.machine}`, onClick: invite }, "Invite")),
        here.map((person) => {
          const label = personLabel(person, people);
          const role = person.projects?.[project.id];
          return namedRow(label, { "data-app": person.app_id, "data-tip": person.device || null },
            person.owner ? h("span", { class: "muted", "data-role": "owner", "data-tip": "An owner has access to every project" }, "Owner")
              : h("button", { class: "link-btn", "data-person": person.app_id, "data-role": role,
                "aria-label": `Change ${label}'s role on ${project.name}`, onClick: () => edit(person) }, ROLE_WORD[role] ?? role));
        }),
        !here.length ? h("div", { class: "muted no-people" }, "No one paired") : null);
      if (access.showPeople) host.scrollIntoView({ block: "nearest" });
      access.onList?.(here);
    } catch (error) {
      replace(host, h("div", { class: "spread" }, h("h3", {}, "People"), h("button", { class: "link-btn", onClick: load }, "Try again")),
        h("div", { class: "notice", role: "alert" }, sentence(error)));
    }
  };
  load();
  return host;
}

/** Invite by code, add an existing member, or edit one grant. Never write another project's stale role back. */
function openProjectRole(project, access, reload, person = null, label = "") {
  const before = person?.projects?.[project.id];
  let role = before || "plan";
  const code = person ? null : h("input", { id: "invite-code", placeholder: "App code", "aria-label": "App code",
    "aria-description": "The code in their App's Settings", autocomplete: "off", autocapitalize: "characters", spellcheck: "false", maxlength: "12" });
  const name = person ? null : h("input", { id: "invite-name", placeholder: "Name", "aria-label": "Name", maxlength: "40",
    "data-optional": "", "data-tip": "Leave empty to use the name from their App" });
  const roles = h("div", { class: "invite-role" });
  const draw = () => replace(roles, segmented(ROLE_CHOICES, role, (next) => { role = next; draw(); }, { label: "Role" }));
  draw();
  const error = h("div", { class: "notice", role: "alert", id: person ? "person-error" : "invite-error", hidden: true });
  const form = h("div", { class: "invite-form", id: person ? "person-sheet" : "invite-sheet", "data-project": project.name,
    "data-person": person?.app_id }, code, name, roles);
  const submit = async (remove) => {
    if (save.disabled) return;
    if (code && !code.value.trim()) { showNotice(error, "Type the code their App shows."); return; }
    showNotice(error, "");
    const controls = [...form.querySelectorAll("button, input"), save, removeButton].filter(Boolean);
    for (const control of controls) control.disabled = true;
    save.setAttribute("aria-busy", "true");
    const word = save.textContent;
    try {
      if (person) {
        const current = (await access.list())?.find((other) => other.app_id === person.app_id);
        if (!save.isConnected) return;
        if (!current || current.owner || current.projects?.[project.id] !== before) throw "Access changed. Reopen this project.";
        const projects = { ...current.projects };
        if (remove && Object.keys(projects).length === 1 && Object.keys(person.projects).length > 1) {
          throw "This is now their last project. Reopen this project before unpairing their App.";
        }
        if (remove) delete projects[project.id]; else projects[project.id] = role;
        await access.change(person, projects);
      } else {
        const invite = { code: code.value.trim(), name: name.value.trim(), projects: { [project.id]: role } };
        await access.invite(invite);
        cancel.textContent = "Close";
        save.textContent = "Waiting";
        // An App can answer through the Task Hub or directly, within the code's five minutes.
        const paired = await waitForPairing(access.pairing, save);
        if (!paired) return;
        toast(`${invite.name || paired.app || "Their App"} can work on ${project.name} now.`);
      }
      if (save.isConnected) { closeSheet(); reload(); }
    } catch (failure) {
      showNotice(error, failure);
      save.removeAttribute("aria-busy");
      save.textContent = word;
      cancel.textContent = "Cancel";
      for (const control of controls) control.disabled = false;
    }
  };
  const save = h("button", { class: "btn primary", id: person ? "person-save" : "invite-send", onClick: () => submit(false) }, before ? "Save" : "Invite");
  const removeButton = before ? h("button", {
    class: "link-btn remove", id: "person-remove", "data-tip": `Remove access to ${project.name}. Removing their last project unpairs their App.`,
    onClick: () => {
      const last = Object.keys(person.projects).length === 1;
      openChildSheet(last ? `Remove ${label} from ${project.name} and unpair their App?` : `Remove ${label} from ${project.name}?`,
        h("div", { class: "sheet-actions" }, h("button", { class: "btn", onClick: closeSheet }, "Keep"),
          h("button", { class: "btn danger", id: "confirm-remove-person", onClick: () => { closeSheet(); submit(true); } }, "Remove")));
    },
  }, "Remove") : null;
  const cancel = h("button", { class: "btn", id: person ? "person-cancel" : "invite-cancel", onClick: closeSheet }, "Cancel");
  openChildSheet(person ? `${label} on ${project.name}` : `Invite to ${project.name}`, form, error,
    h("div", { class: "sheet-actions" }, removeButton, cancel, save));
}

async function waitForPairing(read, control) {
  for (let tries = 0; tries < 200; tries++) {
    await new Promise((resolve) => setTimeout(resolve, 1500));
    if (!control.isConnected) return null;
    const pairing = await read().catch(() => null);
    if (!control.isConnected) return null;
    if (pairing?.state === "paired") return pairing;
    if (pairing?.state === "failed") throw pairing.reason;
    if (pairing && pairing.state !== "waiting") break;
  }
  throw "Their App didn't answer. Show a new code there and type that.";
}

// ---- sheets --------------------------------------------------------------------------
// One sheet at a time, over the page. Escape or a press beside it puts it away, and the
// keyboard stays inside it until then.

let sheetReturn = null;

/** Puts a `.scrim` over the page, in place of the one open: a sheet's, or the App's picture viewer. What has the focus gets it back. */
function openLayer(node) {
  document.querySelector(".scrim")?.remove();
  sheetReturn = document.activeElement;
  document.body.append(node);
}

/** Opens a sheet titled `title` and returns the function that closes it. */
function openSheet(title, ...content) {
  const panel = h("div", { class: "sheet", role: "dialog", "aria-modal": "true", "aria-labelledby": "sheet-title" },
    h("h2", { id: "sheet-title" }, title), content,
    // Put away with a press, as well as Escape or a press beside it. Last, so the keyboard reaches the sheet's own answers first.
    h("button", { class: "sheet-close", id: "sheet-close", "aria-label": "Close", "data-tip": "Close", onClick: closeSheet }, icon("close", 18)));
  const scrim = h("div", { class: "scrim", onMousedown: (event) => { if (event.target === scrim) closeSheet(); } }, panel);
  openLayer(scrim);
  // A field to fill in first, else the answer that changes nothing. A field that is one choice among
  // others, such as an answer of one's own under a question's options, is not.
  const field = panel.querySelector("input:not([type=hidden]):not([data-optional]), textarea:not([data-optional])");
  // On a phone focus raises the keyboard over the sheet and rings a button no key will press, so only an
  // empty field, there to be filled in, takes it.
  if (document.documentElement.classList.contains("phone")) { if (field && !field.value) field.focus({ preventScroll: true }); }
  else (field ?? panel.querySelector(".sheet-actions .btn"))?.focus({ preventScroll: true });
  return closeSheet;
}

function closeSheet() {
  const scrim = document.querySelector(".scrim");
  if (!scrim) return;
  scrim.remove();
  if (sheetReturn?.isConnected) sheetReturn.focus({ preventScroll: true });
  sheetReturn = null;
  scrim.dispatchEvent(new Event("close"));
}

/** Return to the same project after editing access, including its unsaved fields and scroll position. */
function openChildSheet(title, ...content) {
  const parent = document.querySelector(".scrim");
  const opener = sheetReturn;
  const focus = document.activeElement;
  const top = parent.querySelector(".sheet").scrollTop;
  openSheet(title, ...content);
  document.querySelector(".scrim").addEventListener("close", () => {
    document.body.append(parent);
    sheetReturn = opener;
    parent.querySelector(".sheet").scrollTop = top;
    focus.focus({ preventScroll: true });
  }, { once: true });
}

/**
 * Asks before something that ends or deletes work. The answer that keeps it comes first, and has focus.
 * `body` says what goes with it, under the title. `aside` is a smaller step to take instead, at the left: `{ label, id, onPress }`.
 */
function confirmSheet({ title, confirm, id, tip, keep = "Keep", body = null, aside = null, onConfirm }) {
  openSheet(title, body, h("div", { class: "sheet-actions" },
    aside ? h("button", { class: "link-btn aside", id: aside.id, onClick: () => { closeSheet(); aside.onPress(); } }, aside.label) : null,
    h("button", { class: "btn", id: id ? `${id}-keep` : null, onClick: closeSheet }, keep),
    h("button", { class: "btn danger", id, "data-tip": tip, onClick: () => { closeSheet(); onConfirm(); } }, confirm)));
}

document.addEventListener("keydown", (event) => {
  const scrim = document.querySelector(".scrim");
  if (!scrim || closeOpenMenu) return;
  if (event.key === "Escape") {
    event.preventDefault();
    event.stopImmediatePropagation();
    closeSheet();
    return;
  }
  if (event.key !== "Tab") return;
  const stops = [...scrim.querySelectorAll("button:not(:disabled), input:not(:disabled), textarea:not(:disabled), [tabindex='0']")].filter((node) => node.offsetParent);
  if (!stops.length) return;
  const [first, last] = [stops[0], stops.at(-1)];
  if (document.activeElement === scrim || !scrim.contains(document.activeElement)) { event.preventDefault(); first.focus(); }
  else if (event.shiftKey && document.activeElement === first) { event.preventDefault(); last.focus(); }
  else if (!event.shiftKey && document.activeElement === last) { event.preventDefault(); first.focus(); }
}, true);

const OUTCOME_WORDS = {
  asked: "Asked", allowed_turn: "Allowed for the turn", allowed_conversation: "Allowed for the conversation", denied: "Denied",
  withdrawn: "Withdrawn", used: "Used", handed_over: "Handed over", sent_through: "Sent through", refused: "Refused",
  taken_back: "Taken back",
};

/** A session lookup failed before the owner could be asked. Include older Bridge logs. */
function secretOutcome({ what, why }) {
  if (what === "refused" && why === "its session was not found among the project's") return "Session not found";
  return OUTCOME_WORDS[what] ?? what;
}

function ago(unixSeconds) {
  if (!unixSeconds) return "never";
  const seconds = Math.max(0, Math.floor(Date.now() / 1000 - unixSeconds));
  if (seconds < 60) return "just now";
  if (seconds < 3600) return `${Math.floor(seconds / 60)} min ago`;
  if (seconds < 86400) return `${Math.floor(seconds / 3600)} h ago`;
  return `${Math.floor(seconds / 86400)} d ago`;
}

async function copyText(text) {
  try {
    await navigator.clipboard.writeText(text);
    return true;
  } catch {
    const area = h("textarea", { style: "position:fixed;opacity:0", value: text });
    document.body.append(area);
    area.select();
    const copied = document.execCommand("copy");
    area.remove();
    return copied;
  }
}

// Antigravity's CLI is called Gemini here, as the user calls it; `agy` is its command and its id.
const HARNESS = { claude: "Claude Code", codex: "Codex", agy: "Gemini" };

// The reasoning levels the agent programs take, as both programs name them.
const EFFORT_LABEL = { minimal: "Minimal", low: "Low", medium: "Medium", high: "High", xhigh: "Extra high", max: "Max", ultra: "Ultra", persistent: "Persistent" };
const effortLabel = (level) => Object.hasOwn(EFFORT_LABEL, level) ? EFFORT_LABEL[level] : level;

// From Lucide (ISC licence). Fixed markup only: nothing from the network reaches these.
const ICONS = {
  settings: '<path d="M9.671 4.136a2.34 2.34 0 0 1 4.659 0 2.34 2.34 0 0 0 3.319 1.915 2.34 2.34 0 0 1 2.33 4.033 2.34 2.34 0 0 0 0 3.831 2.34 2.34 0 0 1-2.33 4.033 2.34 2.34 0 0 0-3.319 1.915 2.34 2.34 0 0 1-4.659 0 2.34 2.34 0 0 0-3.32-1.915 2.34 2.34 0 0 1-2.33-4.033 2.34 2.34 0 0 0 0-3.831A2.34 2.34 0 0 1 6.35 6.051a2.34 2.34 0 0 0 3.319-1.915"/><circle cx="12" cy="12" r="3"/>',
  chooser: '<path d="m7 15 5 5 5-5"/><path d="m7 9 5-5 5 5"/>',
  back: '<path d="m15 18-6-6 6-6"/>',
  // Lucide chevron-right: the whiteboard's next page.
  forward: '<path d="m9 18 6-6-6-6"/>',
  minimize: '<path d="M5 12h14"/>',
  maximize: '<rect width="18" height="18" x="3" y="3" rx="2"/>',
  close: '<path d="M18 6 6 18"/><path d="m6 6 12 12"/>',
  // Lucide plus: another agent in a project, in the side menu.
  plus: '<path d="M5 12h14"/><path d="M12 5v14"/>',
  // Lucide skip-forward: ends the line an agent is saying.
  skip: '<path d="M21 4v16"/><path d="M6.029 4.285A2 2 0 0 0 3 6v12a2 2 0 0 0 3.029 1.715l9.997-5.998a2 2 0 0 0 .003-3.432z"/>',
  // Lucide volume-2: plays the last spoken line again.
  volume: '<path d="M11 4.702a.705.705 0 0 0-1.203-.498L6.413 7.587A1.4 1.4 0 0 1 5.416 8H3a1 1 0 0 0-1 1v6a1 1 0 0 0 1 1h2.416a1.4 1.4 0 0 1 .997.413l3.383 3.384A.705.705 0 0 0 11 19.298z"/><path d="M16 9a5 5 0 0 1 0 6"/><path d="M19.364 18.364a9 9 0 0 0 0-12.728"/>',
  // Lucide volume: agents' voices on, apart from Replay's speaker with its waves.
  speaker: '<path d="M11 4.702a.705.705 0 0 0-1.203-.498L6.413 7.587A1.4 1.4 0 0 1 5.416 8H3a1 1 0 0 0-1 1v6a1 1 0 0 0 1 1h2.416a1.4 1.4 0 0 1 .997.413l3.383 3.384A.705.705 0 0 0 11 19.298z"/>',
  // Lucide volume-off: agents' voices muted.
  volumeOff: '<path d="M16 9a5 5 0 0 1 .95 2.293"/><path d="M19.364 5.636a9 9 0 0 1 1.889 9.96"/><path d="m2 2 20 20"/><path d="m7 7-.587.587A1.4 1.4 0 0 1 5.416 8H3a1 1 0 0 0-1 1v6a1 1 0 0 0 1 1h2.416a1.4 1.4 0 0 1 .997.413l3.383 3.384A.705.705 0 0 0 11 19.298V11"/><path d="M9.828 4.172A.686.686 0 0 1 11 4.657v.686"/>',
  // Lucide trash: clears the board's Done column.
  trash: '<path d="M10 11v6"/><path d="M14 11v6"/><path d="M19 6v14a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2V6"/><path d="M3 6h18"/><path d="M8 6V4a2 2 0 0 1 2-2h4a2 2 0 0 1 2 2v2"/>',
  // Lucide monitor: a machine without projects, on Home.
  monitor: '<rect width="20" height="14" x="2" y="3" rx="2"/><path d="M8 21h8"/><path d="M12 17v4"/>',
  // The whiteboard's tools, from Lucide: mouse-pointer-2, pen, type, move-up-right, square, circle, eraser,
  // image, undo-2 and redo-2. One word each would not fit along the board.
  pointer: '<path d="M4.037 4.688a.495.495 0 0 1 .651-.651l16 6.5a.5.5 0 0 1-.063.947l-6.124 1.58a2 2 0 0 0-1.438 1.435l-1.579 6.126a.5.5 0 0 1-.947.063z"/>',
  pen: '<path d="M21.174 6.812a1 1 0 0 0-3.986-3.987L3.842 16.174a2 2 0 0 0-.5.83l-1.321 4.352a.5.5 0 0 0 .623.622l4.353-1.32a2 2 0 0 0 .83-.497z"/>',
  type: '<path d="M12 4v16"/><path d="M4 7V5a1 1 0 0 1 1-1h14a1 1 0 0 1 1 1v2"/><path d="M9 20h6"/>',
  arrow: '<path d="M13 5H19V11"/><path d="M19 5L5 19"/>',
  square: '<rect width="18" height="18" x="3" y="3" rx="2"/>',
  circle: '<circle cx="12" cy="12" r="10"/>',
  // circle-check: a board card the owner checked for the project's Director to run.
  circleCheck: '<circle cx="12" cy="12" r="10"/><path d="m9 12 2 2 4-4"/>',
  eraser: '<path d="M21 21H8a2 2 0 0 1-1.42-.587l-3.994-3.999a2 2 0 0 1 0-2.828l10-10a2 2 0 0 1 2.829 0l5.999 6a2 2 0 0 1 0 2.828L12.834 21"/><path d="m5.082 11.09 8.828 8.828"/>',
  image: '<rect width="18" height="18" x="3" y="3" rx="2" ry="2"/><circle cx="9" cy="9" r="2"/><path d="m21 15-3.086-3.086a2 2 0 0 0-2.828 0L6 21"/>',
  undo: '<path d="M9 14 4 9l5-5"/><path d="M4 9h10.5a5.5 5.5 0 0 1 5.5 5.5a5.5 5.5 0 0 1-5.5 5.5H11"/>',
  redo: '<path d="m15 14 5-5-5-5"/><path d="M20 9H9.5A5.5 5.5 0 0 0 4 14.5A5.5 5.5 0 0 0 9.5 20H13"/>',
  // Lucide circle-arrow-up: a newer version is out, beside the window's own controls.
  update: '<circle cx="12" cy="12" r="10"/><path d="m16 12-4-4-4 4"/><path d="M12 16V8"/>',
};

function icon(name, size = 16) {
  const span = h("span", { class: "icon" });
  span.innerHTML = `<svg width="${size}" height="${size}" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round">${ICONS[name]}</svg>`;
  return span;
}

// The makers of the agent programs, from Simple Icons 16.38 (CC0). They name the agent, so they
// stand in for its name on a card, which the tooltip and the label still give in full.
const MARKS = {
  claude: '<path d="M17.3041 3.541h-3.6718l6.696 16.918H24Zm-10.6082 0L0 20.459h3.7442l1.3693-3.5527h7.0052l1.3693 3.5528h3.7442L10.5363 3.5409Zm-.3712 10.2232 2.2914-5.9456 2.2914 5.9456Z"/>',
  codex: '<path d="M22.2819 9.8211a5.9847 5.9847 0 0 0-.5157-4.9108 6.0462 6.0462 0 0 0-6.5098-2.9A6.0651 6.0651 0 0 0 4.9807 4.1818a5.9847 5.9847 0 0 0-3.9977 2.9 6.0462 6.0462 0 0 0 .7427 7.0966 5.98 5.98 0 0 0 .511 4.9107 6.051 6.051 0 0 0 6.5146 2.9001A5.9847 5.9847 0 0 0 13.2599 24a6.0557 6.0557 0 0 0 5.7718-4.2058 5.9894 5.9894 0 0 0 3.9977-2.9001 6.0557 6.0557 0 0 0-.7475-7.0729zm-9.022 12.6081a4.4755 4.4755 0 0 1-2.8764-1.0408l.1419-.0804 4.7783-2.7582a.7948.7948 0 0 0 .3927-.6813v-6.7369l2.02 1.1686a.071.071 0 0 1 .038.052v5.5826a4.504 4.504 0 0 1-4.4945 4.4944zm-9.6607-4.1254a4.4708 4.4708 0 0 1-.5346-3.0137l.142.0852 4.783 2.7582a.7712.7712 0 0 0 .7806 0l5.8428-3.3685v2.3324a.0804.0804 0 0 1-.0332.0615L9.74 19.9502a4.4992 4.4992 0 0 1-6.1408-1.6464zM2.3408 7.8956a4.485 4.485 0 0 1 2.3655-1.9728V11.6a.7664.7664 0 0 0 .3879.6765l5.8144 3.3543-2.0201 1.1685a.0757.0757 0 0 1-.071 0l-4.8303-2.7865A4.504 4.504 0 0 1 2.3408 7.872zm16.5963 3.8558L13.1038 8.364 15.1192 7.2a.0757.0757 0 0 1 .071 0l4.8303 2.7913a4.4944 4.4944 0 0 1-.6765 8.1042v-5.6772a.79.79 0 0 0-.407-.667zm2.0107-3.0231l-.142-.0852-4.7735-2.7818a.7759.7759 0 0 0-.7854 0L9.409 9.2297V6.8974a.0662.0662 0 0 1 .0284-.0615l4.8303-2.7866a4.4992 4.4992 0 0 1 6.6802 4.66zM8.3065 12.863l-2.02-1.1638a.0804.0804 0 0 1-.038-.0567V6.0742a4.4992 4.4992 0 0 1 7.3757-3.4537l-.142.0805L8.704 5.459a.7948.7948 0 0 0-.3927.6813zm1.0976-2.3654l2.602-1.4998 2.6069 1.4998v2.9994l-2.5974 1.4997-2.6067-1.4997Z"/>',
  agy: '<path d="M12.48 10.92v3.28h7.84c-.24 1.84-.853 3.187-1.787 4.133-1.147 1.147-2.933 2.4-6.053 2.4-4.827 0-8.6-3.893-8.6-8.72s3.773-8.72 8.6-8.72c2.6 0 4.507 1.027 5.907 2.347l2.307-2.307C18.747 1.44 16.133 0 12.48 0 5.867 0 .307 5.387.307 12s5.56 12 12.173 12c3.573 0 6.267-1.173 8.373-3.36 2.16-2.16 2.84-5.213 2.84-7.667 0-.76-.053-1.467-.173-2.053H12.48z"/>',
};

/** The maker's mark for an agent program, named in full for the tooltip and screen readers. Another program shows its name. */
function harnessMark(harness, size = 16) {
  const name = HARNESS[harness] ?? harness;
  if (!MARKS[harness]) return h("span", { class: "harness-mark named", "data-harness": harness }, name);
  const span = h("span", { class: "harness-mark", role: "img", "aria-label": name, "data-tip": name, "data-harness": harness });
  span.innerHTML = `<svg width="${size}" height="${size}" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true">${MARKS[harness]}</svg>`;
  return span;
}

let closeOpenMenu = null;

/**
 * A small menu next to the control that opened it. As a `listbox` it is a choice of one, which
 * opens at the chosen item. An item's label may be several columns.
 */
function openMenu(anchor, items, { listbox = false, label = null, wide = false } = {}) {
  closeOpenMenu?.();
  const menu = h("div", { class: `menu ${wide ? "wide" : ""}`, role: listbox ? "listbox" : "menu", "aria-label": label }, items.map((item) =>
    h("button", {
      class: `menu-item ${item.selected ? "selected" : ""} ${item.action ? "action" : ""} ${Array.isArray(item.label) ? "columns" : ""}`,
      role: listbox ? "option" : "menuitem", id: item.id, "aria-selected": listbox ? String(Boolean(item.selected)) : null,
      ...(item.attributes ?? {}),
      onClick: () => { close(); item.onSelect(); },
    }, item.label)));
  document.body.append(menu);
  const box = anchor.getBoundingClientRect();
  if (menu.offsetWidth < box.width) menu.style.minWidth = `${box.width}px`;
  // Its size as laid out: it opens scaled down, so its box on screen is still smaller than the menu will be.
  const width = menu.offsetWidth, height = menu.offsetHeight;
  const below = box.bottom + 6;
  menu.style.left = `${Math.max(8, Math.min(box.left, innerWidth - width - 8))}px`;
  menu.style.top = `${below + height > innerHeight - 8 ? Math.max(8, box.top - height - 6) : below}px`;

  const entries = [...menu.querySelectorAll(".menu-item")];
  const onPointer = (event) => { if (!menu.contains(event.target) && !anchor.contains(event.target)) close(); };
  const onKey = (event) => {
    if (event.key === "Escape") { event.preventDefault(); close(); anchor.focus(); return; }
    if (event.key !== "ArrowDown" && event.key !== "ArrowUp") return;
    event.preventDefault();
    const step = event.key === "ArrowDown" ? 1 : -1;
    const at = entries.indexOf(document.activeElement);
    entries[(at + step + entries.length) % entries.length]?.focus();
  };
  function close() {
    menu.remove();
    document.removeEventListener("mousedown", onPointer, true);
    document.removeEventListener("keydown", onKey, true);
    closeOpenMenu = null;
  }
  document.addEventListener("mousedown", onPointer, true);
  document.addEventListener("keydown", onKey, true);
  closeOpenMenu = close;
  if (listbox) {
    const chosen = menu.querySelector(".menu-item.selected") ?? entries[0];
    chosen?.focus({ preventScroll: true });
    chosen?.scrollIntoView({ block: "nearest" });
  }
}

/** Puts away the tooltip on screen, if one is, such as when a screen covers what it was about. */
let hideTip = () => {};

// One shared tooltip for every control that has a data-tip. A name cut short on screen, marked with its whole text in
// data-whole, leads the tooltip whole; shown whole, it adds nothing. A text of several lines is cut at its foot.
const TIPPED = "[data-tip], [data-whole]";
(() => {
  const tip = h("div", { class: "tip", role: "tooltip", hidden: true });
  let timer;
  let current = null;
  const hide = () => {
    clearTimeout(timer);
    current = null;
    tip.hidden = true;
  };
  hideTip = hide;
  const textOf = (target) => {
    const shown = target.matches(".truncate") ? target : target.querySelector(".truncate");
    const short = shown ? shown.scrollWidth > shown.clientWidth : target.scrollHeight > target.clientHeight + 1;
    return [target.dataset.whole && short ? target.dataset.whole : "", target.dataset.tip].filter(Boolean).join(". ");
  };
  const place = (target) => {
    const text = textOf(target);
    if (!text) { hide(); return false; }
    tip.textContent = text;
    // A target with `data-lines` has a tooltip of several lines.
    tip.classList.toggle("lines", target.hasAttribute("data-lines"));
    tip.hidden = false;
    document.body.append(tip);
    const box = target.getBoundingClientRect();
    const size = tip.getBoundingClientRect();
    const left = Math.min(Math.max(8, box.left + box.width / 2 - size.width / 2), innerWidth - size.width - 8);
    const below = box.bottom + 8;
    const top = below + size.height > innerHeight - 8 ? box.top - size.height - 8 : below;
    tip.style.left = `${left}px`;
    tip.style.top = `${top}px`;
    return true;
  };
  const show = (target, delay) => {
    if (target === current) return;
    hide();
    current = target;
    timer = setTimeout(() => { if (target.isConnected) place(target); }, delay);
  };
  document.addEventListener("mouseover", (event) => {
    const target = event.target.closest?.(TIPPED);
    if (target) show(target, 350); else hide();
  });
  document.addEventListener("focusin", (event) => {
    const target = event.target.closest?.(TIPPED);
    if (target && target.matches(":focus-visible")) show(target, 0);
  });
  document.addEventListener("focusout", hide);
  document.addEventListener("mousedown", hide);
  document.addEventListener("keydown", hide);
  document.addEventListener("scroll", hide, true);

  // A touch screen has no hover, so a long press shows the tip instead, and the
  // tap it ends in does nothing.
  let press = null;
  let swallowClick = false;
  const endPress = () => { clearTimeout(press); press = null; };
  document.addEventListener("touchstart", (event) => {
    hide();
    swallowClick = false;
    const target = event.target.closest?.(TIPPED);
    if (!target || event.touches.length > 1) return;
    press = setTimeout(() => {
      press = null;
      // A name shown whole, with nothing more to say, has no tip, and its long press is its own.
      if (!place(target)) return;
      swallowClick = true;
      current = target;
      navigator.vibrate?.(8);
      timer = setTimeout(hide, 2600);
    }, 480);
  }, { passive: true });
  document.addEventListener("touchmove", endPress, { passive: true });
  document.addEventListener("touchend", endPress, { passive: true });
  document.addEventListener("touchcancel", endPress, { passive: true });
  document.addEventListener("click", (event) => {
    if (!swallowClick) return;
    swallowClick = false;
    event.preventDefault();
    event.stopPropagation();
  }, true);
  // Words that can be selected, such as a message's, keep their menu for copying.
  document.addEventListener("contextmenu", (event) => { if (event.target.closest?.(TIPPED) && !event.target.closest(".message .body")) event.preventDefault(); });
})();

/** The window's own controls. A second set on screen at once, such as the App's lock screen's, takes another `prefix` for its ids. */
function windowControls(closeTip = "Close", prefix = "win") {
  const current = () => window.__TAURI__.window.getCurrentWindow();
  return h("div", { class: "win-controls" },
    h("button", { "aria-label": "Minimize", "data-tip": "Minimize", id: `${prefix}-minimize`, onClick: () => current().minimize() }, icon("minimize", 15)),
    h("button", { "aria-label": "Maximize", "data-tip": "Maximize", id: `${prefix}-maximize`, onClick: () => current().toggleMaximize() }, icon("maximize", 13)),
    h("button", { class: "close", "aria-label": "Close", "data-tip": closeTip, id: `${prefix}-close`, onClick: () => current().close() }, icon("close", 15)));
}

// ---- a newer version -----------------------------------------------------------------------
// Both programs look for one by themselves. Each page keeps what its native side last said in `state.update`: null
// where it doesn't look, else `{ on, offer }`, with `offer` null while there is nothing newer. `readUpdate` reads it again.

/** The icon beside the window's own controls while a newer version is out, or null. */
function updateButton(update) {
  const version = update?.offer?.version;
  if (!version) return null;
  return h("button", { class: "update-button", id: "open-update", "aria-label": `Update to ${version}`, "data-tip": `UniMatrix ${version} is available`, "data-version": version, onClick: openUpdate }, icon("update", 17));
}

/** What is new, and the one button that downloads the installer and then opens it. */
function openUpdate() {
  if (!state.update?.offer) return;
  openSheet("",
    h("p", { class: "selectable", id: "update-note" }),
    h("div", { class: "notice", id: "update-error", role: "alert", hidden: true }),
    h("div", { class: "sheet-actions" }, h("button", { class: "btn primary", id: "update-go", onClick: pressUpdate })));
  fillUpdate(state.update);
}

// While a press is on its way its button stays grey, whatever is read meanwhile. Install waits for Windows' question.
let updatePressed = false;

async function pressUpdate() {
  const offer = state.update?.offer;
  if (!offer || updatePressed) return;
  updatePressed = true;
  fillUpdate(state.update);
  try {
    await invoke(offer.phase === "ready" ? "install_update" : "download_update");
  } catch (error) { toast(error); }
  updatePressed = false;
  await readUpdate();
}

/** Brings the open sheet up to date in place, and closes it once there is nothing newer. */
function fillUpdate(update) {
  const go = document.getElementById("update-go");
  if (!go) return;
  const offer = update?.offer;
  if (!offer) { closeSheet(); return; }
  // The Bridge window reads every two seconds, and what is the same is left alone, an error read aloud included.
  const signature = JSON.stringify([offer, updatePressed]);
  if (go.dataset.signature === signature) return;
  go.dataset.signature = signature;
  document.getElementById("sheet-title").textContent = `UniMatrix ${offer.version}`;
  document.getElementById("update-note").textContent = offer.note;
  showNotice(document.getElementById("update-error"), offer.error);
  const downloading = offer.phase === "downloading";
  go.textContent = downloading ? `Downloading ${offer.percent}%` : offer.phase === "ready" ? "Install" : "Download";
  go.disabled = downloading || updatePressed;
  go.dataset.phase = offer.phase;
}

/** The switch in Settings, which is both programs' on this computer. None where nothing is looked for. */
function updateRow(update) {
  if (!update) return null;
  return namedRow("Check for updates", {}, toggle({
    id: "update-check", on: update.on, label: "Check for updates",
    tip: update.on ? "The App and the Bridge Service on this computer say when a newer version is out. Nothing installs by itself." : "Off. This computer does not look for newer versions.",
    change: async (on) => {
      await invoke("set_update_check", { on });
      await readUpdate();
    },
  }));
}

// ---- a PIN pad -----------------------------------------------------------------------------
// Ten digits and Delete under a field that masks what is typed. The keys and the keyboard both type
// into it. The field is read-only, so a phone shows the pad and never its own keyboard.

/**
 * A PIN pad with the id `id`, its keys `<id>-key-<digit>` and `<id>-key-delete`. With `length` known, the
 * PIN is finished by itself once that many digits are in; Enter finishes it too. `done` is given the
 * digits, and `change` how many there are so far.
 */
function pinPad({ id, length = 0, done, change, tip }) {
  const phone = () => document.documentElement.classList.contains("phone");
  let digits = "";
  let busy = false;
  let held = false;
  const field = h("input", {
    class: "pin-field", id: `${id}-field`, type: "password", readonly: "", autocomplete: "off", "aria-label": "PIN", "data-tip": tip,
    onKeydown: (event) => { if (!event.ctrlKey && !event.metaKey && !event.altKey && pad.key(event.key)) event.preventDefault(); },
  });
  const finish = async () => {
    if (busy || held || !digits) return;
    busy = true;
    try { await done?.(digits); } finally { busy = false; }
  };
  const key = (value, label = value) => h("button", {
    class: `pin-key ${value === "delete" ? "word" : ""}`, type: "button", id: `${id}-key-${value}`, "data-key": value, "aria-label": label,
    onClick: () => {
      pad.key(value === "delete" ? "Backspace" : value);
      if (!phone()) field.focus({ preventScroll: true });
    },
  }, label);
  const node = h("div", { class: "pin-pad", id, role: "group", "aria-label": "PIN pad" }, field,
    h("div", { class: "pin-keys" }, ["1", "2", "3", "4", "5", "6", "7", "8", "9"].map((digit) => key(digit)), h("span"), key("0"), key("delete", "Delete")));
  const pad = {
    node, field,
    get value() { return digits; },
    /** A digit, Backspace or Enter, from a key or the keyboard. Says whether it was one of those. */
    key(name) {
      if (/^\d$/.test(name)) {
        if (busy || held || digits.length >= 12) return true;
        digits += name;
      } else if (name === "Backspace") {
        if (busy || held) return true;
        digits = digits.slice(0, -1);
      } else if (name === "Enter") {
        finish();
        return true;
      } else return false;
      field.value = digits;
      change?.(digits.length);
      if (length && digits.length === length) finish();
      return true;
    },
    clear() {
      digits = "";
      field.value = "";
      change?.(0);
    },
    /** A wrong PIN: the field shakes and empties. */
    refuse() {
      pad.clear();
      node.classList.remove("shake");
      void node.offsetWidth;
      node.classList.add("shake");
    },
    /** Held, such as during the wait after wrong PINs, no key types. */
    hold(on) {
      held = on;
      for (const button of node.querySelectorAll(".pin-key")) button.disabled = on;
    },
  };
  return pad;
}
