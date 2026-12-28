const state = { tab: "projects", projects: [], status: {}, apps: [], people: [], pairing: null, codePairing: { state: "idle" }, autostart: false, error: "", pairingEnded: false, secrets: [], agents: [], requests: [], uses: [], grants: [], update: null, setup: [], builtinVoices: [], customVoices: [] };
const root = document.getElementById("root");
const ACCESS = { edit_folder: "Edit this folder", full_access: "Full access" };

async function refresh() {
  const before = { pairing: state.pairing, apps: state.apps.map((app) => app.app_id), code: state.codePairing.state };
  try {
    const [projects, status, apps, pairing, codePairing, secrets, agents, requests, uses, grants, people, customVoices] = await Promise.all([
      invoke("list_projects"), invoke("status"), invoke("trusted_apps"), invoke("current_pairing"), invoke("code_pairing"), invoke("list_secrets"),
      invoke("terminal_agents"), invoke("secret_requests"), invoke("secret_log"), invoke("secret_grants"), invoke("people"),
      invoke("list_custom_voices"),
    ]);
    Object.assign(state, { projects, status, apps, pairing, codePairing, secrets, agents, requests, uses, grants, people, customVoices, error: "" });
  } catch (error) {
    // Asked every two seconds, so it stays on screen once rather than coming back as a message each time.
    state.error = sentence(error);
  }
  // A code typed from an App's screen that has just paired.
  if (before.code === "waiting" && state.codePairing.state === "paired") toast(`Paired with ${state.codePairing.app || "an App"}`);
  // A code that has gone was either used, by the App now in the list, or ran out.
  if (before.pairing && !state.pairing && !state.error) {
    const added = state.apps.find((app) => !before.apps.includes(app.app_id));
    if (added) toast(`Paired with ${added.device_name || "an App"}`);
    state.pairingEnded = !added;
  }
  if (state.pairing) state.pairingEnded = false;
  await Promise.all([readUpdate(), readSetup()]);
}

/** Reads whether a newer version is out, by itself, so that nothing else here depends on it, and shows the window as it is now. */
async function readUpdate() {
  state.update = await invoke("update_state").catch(() => null);
  fillUpdate(state.update);
  renderTop();
  renderPage();
}

// How often something was pressed in a program's setup, and answered: a read that crossed either says how it was before.
let setupPresses = 0;

/**
 * Reads which agent programs are missing or not signed in, by itself as the update is. Only while their rows are in view,
 * since the programs are asked for it.
 */
async function readSetup() {
  if (document.visibilityState !== "visible" || (state.tab !== "settings" && state.projects.length)) return;
  const presses = setupPresses;
  const setup = await invoke("agent_setup").catch(() => null);
  if (presses !== setupPresses) return;
  state.setup = setup ?? [];
  renderPage();
}

const pageHost = h("main", { class: "page" });
const topHost = h("header", { class: "top", "data-tauri-drag-region": "" });
root.append(topHost, pageHost);

/** Takes in what a switch or a button changed, then shows the machine as it is now. */
const andRefresh = (work) => async (...args) => { await work(...args); await refresh(); };

/**
 * Whether Apps can reach this machine, as a dot and a word beside its name, and the step
 * still missing before an App can send work here, if one is. Settings uses the same word.
 */
function linkStatus() {
  const { connected, hub_url, last_error, last_error_detail, task_hub, local_network } = state.status;
  const pair = state.apps.length ? {} : { next: "Pair an App", nextTip: "Type the code an App shows under Settings", pairs: true };
  if (task_hub === false) return { dot: "green", word: local_network ? "On this Wi-Fi only" : "On this computer only", ...pair };
  if (connected) return { dot: "green", word: "Online", ...pair };
  if (hub_url) return { dot: "offline", word: "Waiting for the Task Hub", waiting: true, error: last_error || "", detail: last_error_detail || "" };
  return { dot: "offline", word: "Not connected", next: "Connect", nextTip: "Connect this machine to your Task Hub" };
}

function showTab(tab) {
  state.tab = tab;
  if (tab === "settings") { void readModels(); void readSetup(); }
  else stopVoiceAudio(false);
  renderTop();
  renderPage(true);
}

let topSignature = "";
function renderTop() {
  const waiting = state.requests.length;
  const signature = JSON.stringify([state.tab, waiting, state.update?.offer?.version]);
  if (signature === topSignature) return;
  topSignature = signature;
  // The requests waiting for an answer are counted on their tab, as in the App.
  const requests = ["Requests", waiting ? h("span", { class: "badge", id: "requests-count" }, waiting) : null];
  replace(topHost,
    h("div", { class: "wordmark brand" }, "Bridge Service"),
    segmented([["projects", "Projects"], ["people", "People"], ["requests", requests, "Secrets agents ask for, and every use of them"], ["secrets", "Secrets"], ["settings", "Settings"]], state.tab, showTab, { tabs: true, label: "Sections" }),
    h("div", { class: "top-right" },
      updateButton(state.update),
      windowControls("Hides this window. The Bridge Service keeps running in the tray.")));
}

let pageSignature = "";
function renderPage(animate = false) {
  // Leave the page alone while the user is typing in it.
  if (pageHost.contains(document.activeElement) && document.activeElement.tagName === "INPUT") return;
  const { status } = state;
  const signature = JSON.stringify([state.tab, state.error, state.projects, linkStatus(), status.hub_url, status.task_hub, status.local_network, status.machine_name,
    status.version, status.hub_version, status.pairing_error, state.pairingEnded, state.codePairing,
    state.apps.map((app) => [app.app_id, app.device_name, app.version, Boolean(app.sealing_key), ago(app.added_at)]), state.people,
    state.pairing && [state.pairing.code, Math.ceil(state.pairing.expires_in_secs / 60)], state.autostart, state.update?.on ?? null, state.setup,
    status.voice_messages, state.builtinVoices, state.customVoices, voiceJobs, voiceAudio.id, voiceAudio.loading, status.agents, status.agents_at_once, status.usage_floor_percent, status.cards_at_once, status.lookups_at_once, status.longest_brief, status.worktrees_in, status.worktrees_folder, status.has_drives,
    state.secrets.map((secret) => [secret, ago(secret.used_at)]), state.agents,
    state.requests, state.uses.map((use) => [use, ago(use.at)]), state.grants.map((grant) => [grant, ago(grant.at)])]);
  if (signature === pageSignature && !animate) return;
  pageSignature = signature;
  const top = pageHost.scrollTop;
  replace(pageHost, h("div", { class: `inner view ${animate ? "enter" : ""}` },
    // The Bridge Service itself not answering changes everything below, so it stays at the top.
    state.error ? h("p", { class: "notice page-error", id: "page-error", role: "alert" }, state.error) : null,
    state.tab === "projects" ? projectsPage()
      : state.tab === "people" ? peoplePage()
      : state.tab === "requests" ? requestsPage()
      : state.tab === "secrets" ? secretsPage()
      : settingsPage()));
  pageHost.scrollTop = animate ? 0 : top;
}

// ---- projects --------------------------------------------------------------------

function projectsPage() {
  const status = linkStatus();
  // The name the Apps know this machine by, and whether they can reach it.
  const hero = h("section", { class: "hero", id: "machine-hero" },
    h("div", { class: "hero-row" },
      h("h1", { class: "truncate", id: "machine-name", "data-tip": state.status.machine_name || null }, state.status.machine_name || "This machine"),
      h("span", { class: `state ${status.waiting ? "waiting" : "muted"}`, id: "machine-state" }, h("span", { class: `dot ${status.dot}` }), status.word),
      h("div", { class: "hero-actions" },
        h("button", { class: `btn large ${status.next ? "" : "primary"}`, id: "add-project", "data-tip": "Add a folder that agents can work in", onClick: () => openProjectSheet() }, "Add project"),
        status.next ? h("button", { class: "btn primary large", id: "go-link", "data-tip": status.nextTip, onClick: () => takeNextStep(status) }, status.next) : null)),
    // Why Apps cannot reach it, in a few words; the whole chain of causes is in the tooltip.
    status.error ? h("p", { class: "notice", id: "link-error", "data-tip": status.detail || null }, sentence(status.error)) : null);
  if (!state.projects.length) {
    const agents = (state.status.agents ?? []).map((agent) => ({ agent, setup: setupOf(agent) }));
    if (agents.some(({ setup }) => setup && setup.state !== "ready")) return [hero, firstAgents(agents)];
  }
  return [hero, h("div", { class: "group list", id: "project-list" },
    state.projects.length ? [
      columnHead("project", ["Project", "Folder", "Agent", "People", "Access", "Director", "Status"]),
      ...state.projects.map(projectRow),
    ] : h("div", { class: "empty-row", id: "no-projects" }, "No projects"))];
}

/** The agent programs before the first project, while one of them is still to be installed or signed in to. */
function firstAgents(agents) {
  return h("div", { class: "group list", id: "agent-setup" }, agents.flatMap(({ agent, setup }) => {
    const there = setup ? setup.state === "ready" : agent.found;
    return [
      namedRow(agentName(agent.harness), { "data-harness": agent.harness, "data-setup": setup?.state },
        setup && !there ? setup.control : h("span", { class: "state muted" }, there ? "Installed" : "Not found")),
      setup?.failure,
    ];
  }));
}

/** Takes the user to the step that is missing, and starts it where it can be started. */
function takeNextStep(status) {
  if (status.pairs) {
    showTab("people");
    openPersonSheet({ owner: true });
    return;
  }
  showTab("settings");
  document.getElementById("hub-settings")?.scrollIntoView({ block: "start", behavior: "smooth" });
}

/** A folder's path, cut at its start when it is too long, so the folder's own name stays in view. */
function folderPath(folder, attributes = {}) {
  // The marks keep the path reading left to right inside a box that cuts from the left.
  return h("div", { class: "path-tail", "data-tip": folder || null, ...attributes }, folder ? `‎${folder}‎` : "");
}

function columnHead(row, labels) {
  return h("div", { class: row + " column-head" }, labels.map((label) => h("span", {}, label)));
}

function projectRow(project) {
  const missing = !project.harness_found;
  const people = peopleOn(state.people, project.id);
  const names = people.map((person) => `${personLabel(person, people)} (${person.owner ? "Owner" : ROLE_WORD[person.projects[project.id]]})`);
  const privateProject = project.harness === "codex";
  const count = `${people.length} ${people.length === 1 ? "device" : "devices"}`;
  return h("div", { class: "project", "data-project": project.name, "data-director": project.director ?? null },
    h("button", { class: "open name truncate", "data-tip": `${project.name}. Change name, agent, access, Director or people`, onClick: () => openProjectSheet(project) }, project.name),
    folderPath(project.folder, { class: "path-tail muted" }),
    h("div", {}, HARNESS[project.harness]),
    h("button", { class: "link-btn project-people", "data-count": people.length,
      "data-tip": [...names, privateProject ? CODEX_PRIVATE : null].filter(Boolean).join(", ") || "No one paired",
      "aria-label": `People on ${project.name}, ${count}`, onClick: () => openProjectSheet(project, true) },
      privateProject ? "Owners only" : count),
    project.access === "full_access"
      ? h("div", { class: "state", "data-tip": "The agent can run any command on this machine without asking" }, ACCESS.full_access)
      : h("div", { class: "state muted", "data-tip": ACCESS.edit_folder }, "Folder"),
    // The agent that leads the project's work, on the agent program it runs on.
    h("div", { class: "truncate project-director", "data-tip": project.director ? `${project.name} Director, on ${HARNESS[project.director]}` : null }, project.director ? HARNESS[project.director] : ""),
    missing
      ? h("div", { class: "state failed", "data-tip": `${HARNESS[project.harness]} was not found on this machine` }, "Missing")
      : project.busy
        ? h("div", { class: "state" }, h("span", { class: "dot blue pulse" }), "Running")
        : h("div"),
    h("button", {
      class: "link-btn remove", "aria-label": `Remove ${project.name}`, disabled: project.busy,
      "data-tip": project.busy ? "A Project Agent is running in this folder" : "Remove from UniMatrix. The folder stays.",
      onClick: () => confirmRemove(project),
    }, "Remove"));
}

// ---- requests --------------------------------------------------------------------

/** What the agents on this machine ask for: the secrets waiting for an answer, answered here, and every use of one. */
function requestsPage() {
  const hero = h("section", { class: "hero", id: "requests-hero" }, h("div", { class: "hero-row" }, h("h1", {}, "Requests")));
  return [hero,
    h("h2", { class: "section-title" }, "Waiting"),
    h("div", { class: "group list", id: "waiting-requests" },
      state.requests.length ? state.requests.map(requestRow) : h("div", { class: "empty-row", id: "no-requests" }, "Nothing waiting")),
    // What agents may use now without asking, each with a way to end it. Only there while something is.
    state.grants.length ? h("h2", { class: "section-title" }, "Allowed now") : null,
    state.grants.length ? h("div", { class: "group list", id: "allowed-now" }, state.grants.map(grantRow)) : null,
    h("h2", { class: "section-title" }, "Log"),
    h("div", { class: "group list", id: "secret-log" },
      state.uses.length ? state.uses.map(useRow) : h("div", { class: "empty-row", id: "no-uses" }, "No secret used yet"))];
}

/** A secret an agent asks for: which, whose, the agent's reason, and the answers. */
function requestRow(request) {
  const answer = andRefresh(async (allow, always = false) => {
    try {
      await invoke("answer_request", { card: request.card_id, ask: request.ask, allow, always });
    } catch (error) { toast(error); }
  });
  return h("div", { class: "request", "data-secret": request.name, "data-project": request.project_name, "data-ask": request.ask },
    h("div", { class: "name truncate selectable" }, request.name),
    h("div", { class: "truncate", "data-tip": `${request.title} · asked ${ago(request.since)}` }, request.project_name),
    h("div", { class: "muted request-why selectable", "data-tip": request.why }, request.why),
    h("div", { class: "row request-actions" },
      h("button", { class: "btn", "data-action": "deny", onClick: () => answer(false) }, "Deny"),
      h("button", { class: "btn", "data-action": "always", "data-tip": "Allows it for the rest of this conversation without asking", onClick: () => answer(true, true) }, "Always"),
      h("button", { class: "btn primary", "data-action": "allow", "data-tip": "Allows it until this turn ends", onClick: () => answer(true) }, "Allow")));
}

/** A permission that still holds: which secret, whose, for how long and since when, and Take back. */
function grantRow(grant) {
  const takeBack = andRefresh(async () => {
    try {
      await invoke("take_back_secret", { card: grant.card_id, name: grant.name });
    } catch (error) { toast(error); }
  });
  const tip = [grant.title, grant.agent, grant.by ? `Allowed ${grant.by}` : null].filter(Boolean).join(" · ");
  return h("div", { class: "grant", "data-secret": grant.name, "data-project": grant.project_name || "", "data-card": grant.card_id, "data-lasts": grant.lasts },
    h("div", { class: "name truncate" }, grant.name),
    h("div", { class: "truncate", "data-tip": tip || null }, grant.project_name || ""),
    h("div", { class: "muted" }, grant.lasts === "turn" ? "For the turn" : "For the conversation"),
    h("div", { class: "muted", "data-tip": new Date(grant.at * 1000).toLocaleString() }, ago(grant.at)),
    h("button", { class: "btn", "data-action": "take-back", "data-tip": "Ends it now. The agent has to ask again.", onClick: () => takeBack() }, "Take back"));
}

/** One use of a secret: when, which, whose, and what came of it. Who acted and why is in the tooltip. */
function useRow(use) {
  const what = secretOutcome(use);
  const tip = [use.by, use.why].filter(Boolean).join(" · ");
  return h("div", { class: `use ${use.what}`, "data-what": use.what, "data-secret": use.name },
    h("div", { class: "muted", "data-tip": new Date(use.at * 1000).toLocaleString() }, ago(use.at)),
    h("div", { class: "name truncate" }, use.name),
    h("div", { class: "truncate" }, use.project_name || ""),
    h("div", { class: "use-what", "data-tip": tip || null }, use.count > 1 ? `${what} ×${use.count}` : what));
}

// ---- secrets ---------------------------------------------------------------------

/** The secrets agents may ask for, and Claude Code, Codex and Gemini in a terminal, which ask through the unimatrix MCP server. */
function secretsPage() {
  const hero = h("section", { class: "hero", id: "secrets-hero" },
    h("div", { class: "hero-row" },
      h("h1", {}, "Secrets"),
      h("div", { class: "hero-actions" },
        h("button", { class: "btn primary large", id: "add-secret", "data-tip": "Keep a key here that agents ask for instead of finding it in files", onClick: () => openSecretSheet() }, "Add secret"))));
  return [hero,
    h("div", { class: "group list", id: "secret-list" },
      state.secrets.length ? state.secrets.map(secretRow) : h("div", { class: "empty-row", id: "no-secrets" }, "No secrets")),
    h("div", { class: "group", id: "terminal-agents" }, state.agents.map(terminalRow))];
}

/** The host a proxied secret goes to, such as openrouter.ai. */
function hostOf(address) {
  try { return new URL(address).host; } catch { return address; }
}

/** Which projects' agents see a secret. */
function scopeOf(secret) {
  if (!secret.projects) return "Every project";
  const names = state.projects.filter((project) => secret.projects.includes(project.id)).map((project) => project.name);
  return names.length ? names.join(", ") : "No project";
}

function secretRow(secret) {
  return h("div", { class: "secret", "data-secret": secret.name },
    h("button", { class: "open name truncate", "data-tip": `${scopeOf(secret)}. Change it here.`, onClick: () => openSecretSheet(secret) }, secret.name),
    secret.proxy
      ? h("div", { class: "truncate", "data-tip": `Agents send their requests through the Bridge Service, which adds it on the way to ${secret.proxy.address}. They never see it.` }, `Proxy · ${hostOf(secret.proxy.address)}`)
      : h("div", { class: "muted", "data-tip": "Agents fetch it from this computer when they need it" }, "Value"),
    h("div", { "data-tip": secret.ask ? "Each use waits for your Allow, in the App or under Requests here" : "Each use is logged under Requests, and the App is told the first time in a conversation" }, secret.ask ? "Ask me" : "Tell me"),
    h("div", { class: "muted truncate", "data-tip": secret.used_at ? new Date(secret.used_at * 1000).toLocaleString() : null },
      secret.used_at ? `${secret.used_by || "An agent"} · ${ago(secret.used_at)}` : "Never used"),
    h("button", { class: "link-btn remove", "aria-label": `Remove ${secret.name}`, "data-tip": "Deletes it from this machine", onClick: () => confirmRemoveSecret(secret) }, "Remove"));
}

/** An agent program in a terminal: once added, its sessions ask for secrets and use the board on the unimatrix MCP server. */
function terminalRow(agent) {
  const name = HARNESS[agent.harness];
  const add = async (button) => {
    button.disabled = true;
    try {
      await invoke("add_to_agent", { harness: agent.harness });
      toast(`Added to ${name}`);
    } catch (error) { toast(error); }
    await refresh();
  };
  return h("div", { class: "setting-row", id: `terminal-${agent.harness}`, "data-state": agent.added ? "added" : "missing" },
    h("div", { class: "setting-label", "data-tip": `Sessions you start in a terminal ask for these secrets, and use their project's board, through the unimatrix MCP server` }, `${name} in a terminal`),
    h("div", { class: "setting-control" },
      agent.added
        ? h("span", { class: "state muted", id: `${agent.harness}-added` }, "Added")
        : h("button", {
          class: "btn", id: `add-to-${agent.harness}`, disabled: !agent.found,
          "data-tip": agent.found ? `Adds the unimatrix MCP server to ${name} for every session you start` : `${name} was not found on this machine`,
          onClick: (event) => add(event.currentTarget),
        }, "Add")));
}

function openSecretSheet(existing) {
  const form = { ask: existing ? existing.ask : true, proxy: Boolean(existing?.proxy) };
  const enter = (event) => { if (event.key === "Enter") submit(); };
  const ready = () => {
    save.disabled = !name.value.trim() || (!existing && !value.value) || (form.proxy && !address.value.trim());
  };
  const name = h("input", { id: "secret-name", value: existing?.name || "", spellcheck: "false", autocomplete: "off", "aria-label": "Name", onInput: ready, onKeydown: enter });
  const value = h("input", {
    id: "secret-value", type: "password", autocomplete: "new-password", spellcheck: "false", "aria-label": "Value", placeholder: existing ? "••••••••" : "",
    "data-tip": existing ? "Leave empty to keep the value it has" : null, onInput: ready, onKeydown: enter,
  });
  // Show unmasks the field, first reading a kept secret's value into it when it is empty. The value
  // lives in the field alone, never in state or an attribute, and goes with the sheet.
  const shown = (on) => { value.type = on ? "text" : "password"; show.textContent = on ? "Hide" : "Show"; };
  const toggleShown = async () => {
    showNotice(error, "");
    if (value.type === "text") { shown(false); return; }
    if (existing && !value.value) {
      show.disabled = true;
      let stored;
      try {
        stored = await invoke("reveal_secret", { name: existing.name });
      } catch (message) {
        if (value.isConnected) showNotice(error, message);
        return;
      } finally { show.disabled = false; }
      if (!value.isConnected) return;
      if (!value.value) value.value = stored;
    }
    shown(true);
  };
  const show = h("button", { class: "btn", id: "secret-show", onClick: toggleShown }, "Show");
  const address = h("input", { id: "secret-address", value: existing?.proxy?.address || "", spellcheck: "false", "aria-label": "Address", placeholder: "https://", onInput: ready, onKeydown: enter });
  const header = h("input", { id: "secret-header", value: existing?.proxy?.header || "Authorization: Bearer", spellcheck: "false", "aria-label": "Header", onKeydown: enter });
  const boxes = state.projects.map((project) => h("input", {
    type: "checkbox", value: project.id, "data-project": project.name, checked: !existing?.projects || existing.projects.includes(project.id),
  }));
  const error = h("div", { class: "notice", id: "secret-error", hidden: true });
  const askHost = h("div");
  const proxyHost = h("div");

  const row = (label, ...control) => h("div", { class: "form-row" }, h("div", { class: "form-label" }, label), h("div", { class: "form-control" }, control));
  const paint = () => {
    replace(askHost, segmented([
      ["ask", "Ask me", "Each use waits for your Allow in the App"],
      ["tell", "Tell me", "Agents use it without asking, and you are told when one first does in a conversation"],
    ], form.ask ? "ask" : "tell", (choice) => { form.ask = choice === "ask"; paint(); }, { label: "Access" }));
    replace(proxyHost, toggle({
      id: "secret-proxy", on: form.proxy, label: "Proxy only",
      tip: "Agents never get the value. They send their requests through the Bridge Service, which adds it on the way to this one address.",
      change: (on) => { form.proxy = on; paint(); ready(); },
    }));
    addressRow.hidden = headerRow.hidden = !form.proxy;
  };
  const addressRow = row("Address", address);
  const headerRow = row("Header", header);
  paint();

  const submit = async () => {
    if (save.disabled) return;
    save.disabled = true;
    const ticked = boxes.filter((box) => box.checked).map((box) => box.value);
    const secret = {
      name: name.value.trim(),
      ask: form.ask,
      proxy: form.proxy ? { address: address.value.trim(), header: header.value.trim() } : null,
      projects: ticked.length === boxes.length ? null : ticked,
      used_at: existing?.used_at ?? null,
      used_by: existing?.used_by ?? null,
    };
    try {
      await invoke("save_secret", { was: existing?.name ?? null, secret, value: value.value || null });
      closeSheet();
      await refresh();
    } catch (message) {
      showNotice(error, message);
      ready();
    }
  };
  const save = h("button", { class: "btn primary", id: "save-secret", onClick: submit }, existing ? "Save" : "Add");
  openSheet(existing ? existing.name : "Add secret",
    h("div", { class: "form secret-form" },
      row("Name", name),
      row("Value", value, show),
      row("Access", askHost),
      row("Proxy only", proxyHost),
      addressRow,
      headerRow,
      boxes.length ? row("Projects", h("div", { class: "checks", id: "secret-projects" },
        boxes.map((box) => h("label", { class: "check" }, box, h("span", { class: "truncate" }, box.dataset.project))))) : null),
    error,
    h("div", { class: "sheet-actions" },
      existing ? h("button", { class: "link-btn remove", id: "secret-remove", onClick: () => { closeSheet(); confirmRemoveSecret(existing); } }, "Remove") : null,
      h("button", { class: "btn", id: "secret-cancel", onClick: closeSheet }, "Cancel"),
      save));
  ready();
  name.focus();
}

function confirmRemoveSecret(secret) {
  confirmSheet({
    title: `Remove ${secret.name}?`, confirm: "Remove", id: "confirm-remove-secret", tip: "Agents can no longer ask for it",
    onConfirm: async () => {
      try {
        await invoke("remove_secret", { name: secret.name });
        await refresh();
      } catch (error) { toast(error); }
    },
  });
}

// ---- settings --------------------------------------------------------------------

let modelChoices = null;
async function readModels() {
  try {
    modelChoices = await invoke("model_choices");
  } catch (error) {
    modelChoices = [];
    toast(String(error));
  }
  if (state.tab === "settings") renderPage(true);
}

function modelDefault(agent) {
  const name = HARNESS[agent.harness] ?? agent.harness;
  const offered = (modelChoices ?? []).filter((model) => model.harness === agent.harness);
  const picked = offered.find((model) => model.bridge_default);
  const fallback = agent.harness === "claude" ? "Default (Opus)" : "Default";
  return h("button", {
    class: "btn", id: `default-model-${agent.harness}`, "aria-haspopup": "listbox",
    "aria-label": `Default model for ${name}`, "data-tip": "Default for conversations without a model choice",
    onClick: (event) => {
      if (!offered.length) { void readModels(); return; }
      openMenu(event.currentTarget, [{ id: "", name: fallback }, ...offered].map((model) => ({
        label: model.name || model.id, selected: (picked?.id ?? "") === model.id,
        onSelect: async () => {
          try {
            await invoke("set_model_default", { harness: agent.harness, model: model.id });
            await readModels();
          } catch (error) { toast(String(error)); }
        },
      })), { listbox: true, label: name });
    },
  }, !modelChoices ? "Loading" : !offered.length ? "Retry models" : picked?.name || picked?.id || fallback);
}

/**
 * The reasoning an agent's conversations run with when none is named, beside its default model: one of
 * the levels that model offers. Not shown for an agent whose model offers none, such as Gemini, which
 * carries it in the model's name.
 */
function effortDefault(agent) {
  const name = HARNESS[agent.harness] ?? agent.harness;
  const offered = (modelChoices ?? []).filter((model) => model.harness === agent.harness);
  const runs = offered.find((model) => model.bridge_default) ?? offered.find((model) => model.default);
  const levels = Array.isArray(runs?.efforts) ? runs.efforts : [];
  if (!levels.length) return null;
  const picked = offered.find((model) => model.bridge_effort)?.bridge_effort ?? "";
  const fallback = "Default reasoning";
  return h("button", {
    class: "btn", id: `default-effort-${agent.harness}`, "aria-haspopup": "listbox", "data-effort": picked,
    "aria-label": `Default reasoning for ${name}`, "data-tip": "Default for conversations without a reasoning choice",
    onClick: (event) => {
      openMenu(event.currentTarget, [{ id: "", name: fallback }, ...levels.map((level) => ({ id: level, name: EFFORT_LABEL[level] ?? level }))].map((level) => ({
        label: level.name, selected: picked === level.id, attributes: { "data-effort": level.id },
        onSelect: async () => {
          try {
            await invoke("set_effort_default", { harness: agent.harness, effort: level.id });
            await readModels();
          } catch (error) { toast(String(error)); }
        },
      })), { listbox: true, label: `${name} reasoning` });
    },
  }, EFFORT_LABEL[picked] ?? (picked || fallback));
}

function settingsPage() {
  return h("div", { class: "settings" },
    nameGroup(),
    connectionGroup(),
    agentsGroup(),
    voiceGroup(),
    h("div", { class: "group", id: "startup-settings" },
      settingRow("Start at login", toggle({
        id: "autostart", on: state.autostart, label: "Start at login", tip: "Starts the Bridge Service when you log in to Windows",
        change: async (on) => {
          await invoke("set_autostart", { enabled: on });
          state.autostart = on;
          renderPage();
        },
      }))),
    versionsGroup());
}

/** What the Apps call this machine: a name of its own, or the computer's. */
function nameGroup() {
  const { status } = state;
  const computer = status.computer_name || "";
  const named = Boolean(status.machine_name) && status.machine_name !== computer;
  const field = h("input", {
    id: "machine-name", value: named ? status.machine_name : "", placeholder: computer, maxlength: "60", spellcheck: "false", "aria-label": "Name",
    onInput: () => { save.disabled = field.value.trim() === (named ? status.machine_name : ""); },
    onKeydown: (event) => { if (event.key === "Enter") rename(field.value); },
  });
  const error = h("div", { class: "setting-row notice", id: "machine-name-error", hidden: true });
  const rename = async (name) => {
    error.hidden = true;
    try {
      await invoke("set_machine_name", { name });
      field.blur();
      await refresh();
    } catch (reason) { showNotice(error, reason); }
  };
  const save = h("button", { class: "btn primary", id: "save-machine-name", disabled: true, "data-tip": "The name your Apps show for this machine", onClick: () => rename(field.value) }, "Save");
  const reset = named ? h("button", { class: "btn", id: "reset-machine-name", "data-tip": `Goes back to the computer's name, ${computer}`, onClick: () => rename("") }, "Reset") : null;
  return h("div", { class: "group", id: "name-settings" },
    settingRow("Name"),
    h("div", { class: "setting-row address" }, field, reset, save),
    error);
}

/** How Apps reach this machine: through the Task Hub from anywhere, and directly on this Wi-Fi. */
function connectionGroup() {
  const { status } = state;
  const hubOn = status.task_hub !== false;
  const saved = status.hub_url || "";
  const hub = h("input", {
    id: "hub-url", value: saved || DEFAULT_HUB, spellcheck: "false", "aria-label": "Task Hub address",
    onInput: () => { save.disabled = Boolean(saved) && hub.value.trim() === saved; },
    onKeydown: (event) => { if (event.key === "Enter") saveHub(); },
  });
  // Why the address was refused, on a row of its own under it, only while there is a reason.
  const error = h("div", { class: "setting-row notice", id: "hub-url-error", hidden: true });
  const saveHub = async () => {
    if (save.disabled) return;
    error.hidden = true;
    try {
      await invoke("set_hub_url", { url: hub.value });
      hub.blur();
      await refresh();
    } catch (reason) { showNotice(error, reason); }
  };
  // Until an address is saved, the one shown is only a suggestion, and saving it connects.
  const save = h("button", {
    class: "btn primary", id: "save-hub", disabled: Boolean(saved),
    "data-tip": saved ? "Saves the address of your Task Hub" : "Connects this machine to this Task Hub", onClick: saveHub,
  }, saved ? "Save" : "Connect");
  const link = linkStatus();
  return h("div", { class: "group", id: "hub-settings" },
    settingRow("Task Hub",
      hubOn ? h("span", { class: `state ${link.waiting ? "waiting" : "muted"}`, id: "link-status" }, h("span", { class: `dot ${link.dot}` }), link.word) : null,
      toggle({
        id: "task-hub", on: hubOn, label: "Task Hub", change: andRefresh((on) => invoke("set_task_hub", { on })),
        tip: hubOn ? "Lets your Apps reach this machine from anywhere. Off, only Apps on this computer or Wi-Fi can." : "Off. Only Apps on this computer or Wi-Fi can reach this machine.",
      })),
    hubOn ? h("div", { class: "setting-row address" }, hub, save) : null,
    hubOn ? error : null,
    hubOn && status.last_error ? h("div", { class: "setting-row" }, h("div", { class: "notice", id: "hub-error", "data-tip": status.last_error_detail || null }, sentence(status.last_error))) : null,
    settingRow("Local network", toggle({
      id: "local-network", on: status.local_network !== false, label: "Local network", change: andRefresh((on) => invoke("set_local_network", { on })),
      tip: status.local_network !== false ? "Lets Apps on this Wi-Fi reach this machine directly. Off, only Apps on this computer can." : "Off. Apps on this Wi-Fi cannot reach this machine directly.",
    })));
}

const agentName = (harness) => h("span", { class: "agent-row" }, harnessMark(harness, 16), h("span", {}, HARNESS[harness] ?? harness));

/** Starts installing a program, or signing in to it, and shows that before the call is answered. */
async function pressSetup(harness, signing) {
  setupPresses += 1;
  state.setup = state.setup.map((one) => one.harness === harness ? { ...one, state: signing ? "signed_out" : "installing", reason: null } : one);
  if (signing) toast("Finish in your browser");
  renderPage();
  try {
    await invoke(signing ? "sign_in_agent" : "install_agent", { harness });
  } catch (error) { toast(error); }
  setupPresses += 1;
  await readSetup();
}

/**
 * How far a program is with being installed and signed in, for its row at the first start and in Settings: `control` is
 * what the row shows of it, and `failure` the row under it once it failed, which has the buttons then. Null where this
 * machine says nothing of it, and the row goes by `status.agents`.
 */
function setupOf(agent) {
  const { harness } = agent;
  const known = state.setup.find((one) => one.harness === harness);
  if (!known) return null;
  const name = HARNESS[harness] ?? harness;
  const signing = known.state === "signed_out" || known.state === "sign_in_failed";
  // One switched off in Settings needs no sign-in. One put in by hand is not offered either until the engine has found it.
  const now = signing && agent.found && !agent.offered ? "ready" : known.state;
  const press = () => pressSetup(harness, signing);
  const control = now === "missing"
    ? h("button", { class: "btn", id: `install-${harness}`, "aria-label": `Install ${name}`, "data-tip": `Runs the maker's own installer from ${known.from}`, onClick: press }, "Install")
    : now === "installing" ? h("span", { class: "state waiting" }, "Installing")
    : now === "signed_out"
      ? h("button", { class: "btn", id: `sign-in-${harness}`, "aria-label": `Sign in to ${name}`, "data-tip": "Opens the sign-in in your browser", onClick: press }, "Sign in")
    : null;
  const failure = now === "install_failed" || now === "sign_in_failed" ? h("div", { class: "setting-row" },
    h("div", { class: "notice grow", id: `setup-error-${harness}`, "data-tip": known.reason, "data-lines": "" },
      signing ? `Signing in to ${name} did not finish.` : `${name} could not be installed.`),
    h("div", { class: "row" },
      h("button", { class: "btn", id: `setup-again-${harness}`, onClick: press }, "Try again"),
      h("button", { class: "btn", id: `by-hand-${harness}`, "data-tip": "Opens the maker's page in your browser",
        onClick: () => invoke("open_agent_page", { harness, signIn: signing }).catch(toast) }, signing ? "Sign in by hand" : "Install by hand"))) : null;
  return { state: now, missing: ["missing", "installing", "install_failed"].includes(now), control, failure };
}

/**
 * The agent programs the Apps may switch this machine's projects between: each one found here, until switched
 * off. One a project uses stays on, and one not found here cannot be switched on, but installed.
 */
function agentsGroup() {
  const agents = state.status.agents ?? [];
  return h("div", { class: "group", id: "agent-settings" }, agents.flatMap((agent) => {
    const name = HARNESS[agent.harness] ?? agent.harness;
    const setup = setupOf(agent);
    const attributes = { "data-harness": agent.harness, "data-setup": setup?.state };
    if (setup?.missing) return [namedRow(agentName(agent.harness), attributes, setup.control), setup.failure];
    const user = state.projects.find((project) => project.harness === agent.harness);
    const control = toggle({
      id: `agent-${agent.harness}`, on: agent.offered, label: name, change: andRefresh((on) => invoke("set_agent_offered", { harness: agent.harness, on })),
      tip: !agent.found ? "Not found on this computer"
        : agent.offered && user ? `${user.name} uses ${name}. Give it another agent to switch this off.`
        : agent.offered ? `Your Apps can switch projects to ${name}`
        : `Off. Your Apps cannot switch projects to ${name}.`,
    });
    control.disabled = !agent.found;
    // A program missing here cannot be switched on, so that stays on screen.
    const missing = agent.found || setup?.control ? null : h("span", { class: "state muted", id: `agent-${agent.harness}-missing` }, "Not found");
    return [namedRow(agentName(agent.harness), attributes, setup?.control, missing, agent.found ? modelDefault(agent) : null, agent.found ? effortDefault(agent) : null, control), setup?.failure];
  }), ...LIMITS.map(numberRows), worktreeRows());
}

/**
 * The machine's numbers, a row each. `key` is the number's name in the status, and `usual` what it is while none is set.
 * Emptied, one with `clears` is saved as null: no limit, or the usual number again.
 */
const LIMITS = [
  {
    id: "agents-at-once", label: "Agents at once", key: "agents_at_once", min: 1, usual: null, clears: true, placeholder: "No limit",
    tip: "How many agents may work in one project's folder at once, whoever started them. Empty means no limit.",
    refusal: "A whole number from 1, or empty for no limit.",
    save: (cap) => invoke("set_agents_at_once", { cap }),
  },
  {
    id: "usage-floor", label: "Usage floor", key: "usage_floor_percent", min: 0, max: 100, usual: 10, unit: "%",
    tip: "Pause automatic starts below this percentage of remaining quota. Zero turns the floor off.",
    save: (percent) => invoke("set_usage_floor_percent", { percent }),
  },
  {
    id: "cards-at-once", label: "Cards at once", key: "cards_at_once", min: 1, max: 20, usual: 4, clears: true,
    tip: "How many of the cards a Director hands out are worked on side by side. Agents at once counts everyone in a project's folder, this only a Director's cards. Empty goes back to 4.",
    save: (cards) => invoke("set_cards_at_once", { cards }),
  },
  {
    id: "lookups-at-once", label: "Look-ups at once", key: "lookups_at_once", min: 1, max: 20, usual: 5, clears: true,
    tip: "How many agents a Director may have looking something up at once. Empty goes back to 5.",
    save: (lookups) => invoke("set_lookups_at_once", { lookups }),
  },
  {
    id: "longest-brief", label: "Longest brief", key: "longest_brief", min: 20000, max: 200000, usual: 100000, clears: true,
    tip: "How many characters a card's brief may have. A longer one is refused, and briefs already on the board still run. Empty goes back to 100,000.",
    save: (characters) => invoke("set_longest_brief", { characters }),
  },
];

/** One of them: saved on Enter or on leaving the field, with the reason under it when it is refused. */
function numberRows({ id, label, key, min, max, usual, clears, placeholder, unit, tip, refusal = `Enter a whole number from ${min} to ${max}.`, save }) {
  // Read each time: the page is not drawn again while the next field is being typed in.
  const saved = () => state.status[key] ?? usual;
  const field = h("input", {
    class: "count", id, type: "number", min, max, step: "1", inputmode: "numeric", value: saved(), placeholder, "aria-label": label, "data-tip": tip,
    onKeydown: (event) => { if (event.key === "Enter") field.blur(); },
    onChange: () => store(),
  });
  const error = h("div", { class: "setting-row notice", id: `${id}-error`, hidden: true });
  const store = async () => {
    // What is no number reads as empty too, but is not taken for an emptied field.
    const emptied = clears && field.value === "" && !field.validity.badInput;
    const value = emptied ? null : field.value === "" ? NaN : Number(field.value);
    if (!emptied && !(Number.isInteger(value) && value >= min && value <= (max ?? Infinity))) { showNotice(error, refusal); return; }
    error.hidden = true;
    if (value === saved()) return;
    try {
      await save(value);
      await refresh();
      // Where that changed nothing, such as emptied at the usual number, the page is not drawn again and the field stays.
      if (document.activeElement !== field) field.value = saved() ?? "";
    } catch (reason) { showNotice(error, reason); }
  };
  return [settingRow(label, field, unit ? h("span", { class: "setting-value", "aria-hidden": "true" }, unit) : null), error];
}

/**
 * Where the worktrees of the Directors' agents go: UniMatrix's own folder, on Windows each project's own drive, or a
 * folder picked here. While a picked one is not there, new work goes in UniMatrix's folder.
 */
function worktreeRows() {
  const { status } = state;
  const place = status.worktrees_in ?? null;
  const onDrive = place === "project_drive";
  const picked = onDrive ? null : place;
  const word = picked ?? (onDrive ? "Project's drive" : "UniMatrix's folder");
  const gone = Boolean(picked) && !(status.worktrees_folder ?? "").startsWith(picked);
  // Looked up each time: the page may have been drawn again while a folder was being picked.
  const notice = () => document.getElementById("worktrees-error");
  const set = async (next) => {
    const before = notice();
    if (before) before.hidden = true;
    try {
      await invoke("set_worktrees_in", { place: next });
      await refresh();
    } catch (reason) { showNotice(notice(), reason); }
  };
  const choose = async () => {
    try {
      const folder = await invoke("pick_folder");
      if (folder) await set(folder);
    } catch (reason) { showNotice(notice(), reason); }
  };
  const button = h("button", {
    class: "btn", id: "worktrees-in", "aria-haspopup": "listbox", "aria-label": `Worktrees, ${word}`, "data-place": place ?? "unimatrix",
    "data-whole": picked, "data-tip": "Where a Director's agents work side by side, each folder removed once its work is merged",
    onClick: (event) => {
      openMenu(event.currentTarget, [
        { label: "UniMatrix's folder", id: "worktrees-unimatrix", selected: !place, onSelect: () => set(null) },
        ...(status.has_drives ? [{ label: "Project's drive", id: "worktrees-project-drive", selected: onDrive, onSelect: () => set("project_drive") }] : []),
        { label: "Choose a folder…", id: "worktrees-choose", selected: Boolean(picked), onSelect: choose },
      ], { listbox: true, label: "Worktrees" });
    },
  }, picked ? folderPath(picked, { class: "path-tail truncate", "data-tip": null }) : word);
  const error = h("div", { class: "setting-row notice", id: "worktrees-error", hidden: !gone },
    gone ? `${picked} is not there. New work goes in UniMatrix's folder meanwhile.` : null);
  return [settingRow("Worktrees", button), error];
}

/** Links to the address shown when no Task Hub is set yet, so a code can reach the App through it. */
async function linkFirst() {
  const { status } = state;
  if (status.task_hub === false || status.hub_url) return true;
  const address = document.getElementById("hub-url")?.value || DEFAULT_HUB;
  try { await invoke("set_hub_url", { url: address }); } catch (error) { toast(error); return false; }
  return true;
}

/** A QR code for a phone to scan instead of typing the App's code. */
async function createPairing() {
  if (!(await linkFirst())) return;
  try {
    state.pairing = await invoke("start_pairing");
    state.pairingEnded = false;
  } catch (error) { toast(error); return; }
  await refresh();
}

// ---- people ----------------------------------------------------------------------

/** Owners reach every project. Members have a separate role on each one. */
function peoplePage() {
  const { pairing, codePairing } = state;
  const waiting = codePairing.state === "waiting";
  const qr = pairing ? h("div", { class: "qr", role: "img", "aria-label": "QR code for pairing a phone as an owner",
    "data-tip": `Works once, for ${Math.ceil(pairing.expires_in_secs / 60)} min.` }) : null;
  if (qr) qr.innerHTML = pairing.qr_svg;
  return h("section", { id: "app-settings" },
    h("div", { class: "hero-row" }, h("h1", {}, "People"),
      h("div", { class: "hero-actions" },
        h("button", { class: "btn large", id: "pair-with-code", disabled: waiting, "data-tip": "Pair your own App as an owner",
          onClick: () => openPersonSheet({ owner: true }) }, "Pair my App"),
        h("button", { class: "btn primary large", id: "invite-person", disabled: waiting, onClick: () => openPersonSheet() }, waiting ? "Pairing" : "Invite"))),
    codePairing.state === "failed" ? h("p", { class: "notice", role: "alert", id: "code-pairing-error" }, sentence(codePairing.reason)) : null,
    state.status.pairing_error ? h("p", { class: "notice", role: "alert", id: "pairing-error" }, sentence(state.status.pairing_error)) : null,
    state.pairingEnded ? h("span", { class: "state waiting", id: "pairing-expired" }, "QR code expired") : null,
    qr ? h("div", { class: "group list", id: "pairing-qr" }, settingRow("Owner QR code", qr,
      h("button", { class: "link-btn", id: "new-code", onClick: createPairing }, "New QR code"))) : null,
    h("div", { class: "group list", id: "people-list" },
      state.people.length ? [
        columnHead("person-row", ["Name", "Device", "Projects", "Role", "Version"]),
        ...state.people.map(personRow),
      ] : h("div", { class: "empty-row", id: "no-people" }, "No one paired")));
}

function personRow(person) {
  const name = personName(person);
  const mine = state.status.version;
  const differs = person.version && mine && releaseOf(person.version) !== releaseOf(mine);
  const sealed = state.apps.find((app) => app.app_id === person.app_id)?.sealing_key;
  const projects = state.projects.filter((project) => person.projects?.[project.id]);
  const grants = person.owner
    ? [h("span", {}, "Everything"), h("span", { class: "people-role" }, "Owner")]
    : projects.flatMap((project) => [
      h("span", { class: "grant-name", "data-project": project.name }, project.name),
      h("span", { class: "people-role", "data-role": person.projects[project.id] }, ROLE_WORD[person.projects[project.id]]),
    ]);
  return h("div", { class: "person-line", "data-app": person.device || person.app_id },
    h("button", { class: "person-row", "data-person": person.owner ? "owner" : person.app_id, "data-app-id": person.app_id,
      "data-tip": `${name} on ${person.device || "App"}. Paired ${ago(person.added_at)}`, onClick: () => openPersonSheet({ person }) },
      h("span", { class: "name" }, name),
      h("span", { class: "muted" }, person.name ? person.device : ""),
      !sealed ? h("span", { class: "state waiting people-projects", "data-tip": "Pair this App again so the machine can answer it" }, "Has to pair again")
        : h("span", { class: "people-projects" }, grants.length ? grants : "No projects"),
      h("span", { class: `version ${differs ? "differs" : ""}`, "data-version": person.version || "",
        "data-tip": differs ? "Another release than this Bridge Service. Update them together." : person.version || "Says its version when it next reaches this machine" },
        person.version?.split(" ")[0] || "Unknown")),
    h("button", { class: "link-btn remove", "aria-label": `Remove ${personLabel(person, state.people)}`, onClick: () => removePerson(person) }, "Remove"));
}

function removePerson(person) {
  confirmSheet({
    title: `Unpair ${personLabel(person, state.people)} from this machine?`, confirm: "Remove", id: "confirm-remove-app",
    tip: "Their App loses access to all projects on this machine.",
    onConfirm: async () => {
      try {
        await invoke("revoke_app", { appId: person.app_id });
        await refresh();
      } catch (error) { toast(error); }
    },
  });
}

async function pairCode(code, invite) {
  if (!(await linkFirst())) throw "Connect to the Task Hub first.";
  await invoke("pair_with_code", { code, invite });
}

/** Invite starts with no grants. Only Pair my App starts with Everything, including pairing by QR code. */
function openPersonSheet({ person = null, owner = false } = {}) {
  const title = person ? personLabel(person, state.people) : owner ? "Pair my App" : "Invite";
  const remove = person ? h("button", { class: "link-btn remove", id: "person-remove", onClick: () => removePerson(person) }, "Remove") : null;
  if (person?.owner) {
    openSheet(title, namedRow("Device", {}, person.device), namedRow("Owner", {}, "Everything"),
      h("div", { class: "sheet-actions" }, remove, h("button", { class: "btn", onClick: closeSheet }, "Close")));
    return;
  }
  const roles = { ...person?.projects };
  const error = h("div", { class: "notice", role: "alert", id: "person-error", hidden: true });
  const row = (label, ...control) => h("div", { class: "form-row" }, h("div", { class: "form-label" }, label), h("div", { class: "form-control" }, control));
  const code = h("input", { id: "app-code", placeholder: "D4S1-DFR4", maxlength: "12", spellcheck: "false",
    autocomplete: "off", autocapitalize: "characters", "aria-label": "App code", "aria-description": "The code in the App's Settings", onInput: () => ready() });
  const name = h("input", { id: "person-name", value: person?.name || "", maxlength: "40", spellcheck: "false", autocomplete: "off",
    "aria-label": "Name", placeholder: "Name from App", "aria-description": "What agents and conversations call them. Leave empty to use the name from their App." });
  const nameRow = row(h("span", { "data-tip": name.getAttribute("aria-description") }, "Name"), name);
  const qr = h("button", { class: "link-btn", id: "create-pairing", onClick: async () => {
    closeSheet();
    await createPairing();
  } }, "Owner QR code");
  const kind = h("div");
  const projects = h("div", { class: "form", id: "person-projects" });
  const chosen = () => Object.fromEntries(Object.entries(roles).filter(([, role]) => role !== "none"));
  const save = h("button", { class: "btn primary", id: "save-person", onClick: submit });
  let saving = false;
  const ready = () => {
    save.disabled = saving || (!person && !code.value.trim()) || (!owner && !Object.keys(chosen()).length);
  };
  const paint = () => {
    if (!person) replace(kind, segmented([
      ["projects", "Projects", "Only the projects and roles you choose"],
      ["everything", "Everything", "Owner access to every project and all machine controls"],
    ], owner ? "everything" : "projects", (next) => { owner = next === "everything"; paint(); }, { label: "Access" }));
    nameRow.hidden = owner;
    projects.hidden = owner;
    qr.hidden = !owner;
    save.textContent = person ? "Save" : owner ? "Pair as owner" : "Invite";
    ready();
  };
  const choices = [["none", "None", "No access to this project"], ...ROLE_CHOICES];
  for (const project of state.projects) {
    const control = h("div", { "data-project": project.name });
    const draw = () => replace(control, project.harness === "codex"
      ? h("span", { class: "state muted", "data-tip": CODEX_PRIVATE }, "Owners only")
      : segmented(choices, roles[project.id] || "none", (role) => { roles[project.id] = role; draw(); ready(); }, { label: project.name }));
    draw();
    projects.append(row(project.name, control));
  }
  if (!state.projects.length) projects.append(h("span", { class: "muted" }, "No projects"));
  paint();
  openSheet(title,
    h("div", { class: "form person-form" }, person ? row("Device", person.device) : row(h("span", { "data-tip": "The code in the App's Settings" }, "App code"), code),
      nameRow, person ? null : row("Access", kind)), projects, error,
    h("div", { class: "sheet-actions" }, remove, person ? null : qr,
      h("button", { class: "btn", id: "person-cancel", onClick: closeSheet }, "Cancel"), save));

  async function submit() {
    if (save.disabled) return;
    saving = true;
    ready();
    showNotice(error, "");
    try {
      if (person) {
        const renamed = name.value.trim() !== person.name ? name.value.trim() : null;
        const latest = (await invoke("people")).find((other) => other.app_id === person.app_id);
        if (!save.isConnected) return;
        const before = Object.entries(person.projects);
        if (!latest || latest.owner || latest.name !== person.name || Object.keys(latest.projects).length !== before.length
            || before.some(([id, role]) => latest.projects[id] !== role)) throw "Access changed. Reopen this person.";
        await invoke("set_person", { appId: person.app_id, name: renamed, projects: chosen() });
      } else {
        await pairCode(code.value.trim(), owner ? null : { name: name.value.trim(), projects: chosen() });
      }
      if (save.isConnected) closeSheet();
      await refresh();
    } catch (message) {
      saving = false;
      showNotice(error, message);
      ready();
    }
  }
}

const VOICE_MODEL_LABEL = { neutts: "NeuTTS Mini 1", phonon: "Phonon 40M" };
const VOICE_LANGS = [
  ["en", "English"],
  ["de", "German"],
  ["fr", "French"],
  ["es", "Spanish"],
  ["pt", "Portuguese"],
];
const VOICE_LANG_LABEL = Object.fromEntries(VOICE_LANGS);

// In-flight or failed voice imports and remakes, shown in the list until ready or dismissed.
let voiceJobs = [];
let nextVoiceJobId = 1;
let activeImportLoader = null;
const voiceAudio = { context: null, source: null, id: null, loading: null, token: 0 };

function voiceModelState() {
  const voice = state.status.voice_messages || {};
  const downloading = voice.downloading ?? null;
  const voiceDownloading = voice.voice_downloading ?? null;
  const error = voice.error || voice.voice_error || "";
  const model = voice.model === "neutts" ? "neutts" : "phonon";
  const activeModel = voice.active_model !== undefined
    ? voice.active_model
    : (voice.on && downloading === null && voiceDownloading === null && !error ? model : null);
  const quality = voice.quality === "q8" ? "q8" : "q4k";
  const neuttsActive = Boolean(voice.on) && model === "neutts" && activeModel === "neutts";
  const canSpeak = Boolean(voice.on) && Boolean(activeModel) && downloading === null && !voice.error;
  return { voice, downloading, voiceDownloading, error, model, activeModel, quality, neuttsActive, canSpeak };
}

function fileBasename(filePath) {
  return String(filePath || "").split(/[\\/]/).filter(Boolean).pop() || "";
}

/** Suggests a display name from a WAV file path: no ending, no underscores. */
function tidyVoiceName(filePath) {
  const base = fileBasename(filePath);
  const stem = base.replace(/\.[^.]+$/, "");
  const clean = stem.replace(/_/g, " ").replace(/\s+/g, " ").trim().slice(0, 40);
  return clean ? clean[0].toUpperCase() + clean.slice(1) : "";
}

function voiceNameError(rawName, excludeId = null, excludeJobId = null) {
  const trimmed = String(rawName || "").trim();
  if (!trimmed) return "";
  if (trimmed.length > 40) return "Use 40 characters or fewer.";
  const lower = trimmed.toLowerCase();
  if (lower === "announcer" || state.builtinVoices.some((voice) => voice.id.toLowerCase() === lower || voice.label.toLowerCase() === lower)) {
    return "That name is already used by a built-in voice.";
  }
  if (state.customVoices.some((voice) => voice.id !== excludeId && voice.name.toLowerCase() === lower)) {
    return "A voice with that name already exists.";
  }
  if (voiceJobs.some((job) => job.jobId !== excludeJobId && job.id !== excludeId && job.name.toLowerCase() === lower)) {
    return "A voice with that name already exists.";
  }
  return "";
}

async function readCustomVoices() {
  try {
    state.customVoices = await invoke("list_custom_voices");
  } catch (error) { toast(error); }
  renderPage();
}

function stopVoiceAudio(render = true) {
  voiceAudio.token += 1;
  if (voiceAudio.source) {
    try { voiceAudio.source.onended = null; voiceAudio.source.stop(); } catch {}
    voiceAudio.source = null;
  }
  const changed = voiceAudio.id !== null || voiceAudio.loading !== null;
  voiceAudio.id = null;
  voiceAudio.loading = null;
  if (render && changed) renderPage();
}

function playPcmBase64(pcmBase64, rate, onEnd) {
  const binary = atob(pcmBase64 || "");
  const bytes = new Uint8Array(binary.length);
  for (let i = 0; i < binary.length; i += 1) bytes[i] = binary.charCodeAt(i);
  const count = Math.floor(bytes.length / 2);
  if (!count) { onEnd?.(); return null; }
  const context = voiceAudio.context ?? (voiceAudio.context = new AudioContext());
  context.resume().catch(() => {});
  const buffer = context.createBuffer(1, count, rate || 24000);
  const channel = buffer.getChannelData(0);
  const view = new DataView(bytes.buffer, bytes.byteOffset, count * 2);
  for (let i = 0; i < count; i += 1) channel[i] = view.getInt16(i * 2, true) / 32768;
  const source = context.createBufferSource();
  source.buffer = buffer;
  source.connect(context.destination);
  source.onended = () => {
    if (voiceAudio.source === source) voiceAudio.source = null;
    onEnd?.();
  };
  voiceAudio.source = source;
  source.start();
  return source;
}

async function toggleVoicePreview(id) {
  if (voiceAudio.id === id || voiceAudio.loading === id) {
    stopVoiceAudio();
    return;
  }
  stopVoiceAudio(false);
  const token = ++voiceAudio.token;
  voiceAudio.loading = id;
  renderPage();
  try {
    const spoken = await invoke("preview_voice", { id });
    if (voiceAudio.token !== token) return;
    voiceAudio.loading = null;
    voiceAudio.id = id;
    renderPage();
    playPcmBase64(spoken.pcm, spoken.rate, () => {
      if (voiceAudio.token === token) {
        voiceAudio.id = null;
        renderPage();
      }
    });
  } catch (error) {
    if (voiceAudio.token === token) {
      voiceAudio.loading = null;
      voiceAudio.id = null;
      renderPage();
    }
    toast(error);
  }
}

async function runVoiceJob(job) {
  job.state = "making";
  job.error = "";
  renderPage();
  try {
    if (job.kind === "add") {
      await invoke("add_custom_voice", {
        path: job.path,
        name: job.name,
        transcript: job.transcript,
        lang: job.lang,
        consent: true,
      });
    } else {
      await invoke("update_custom_voice", {
        id: job.id,
        name: job.name,
        transcript: job.transcript,
        lang: job.lang,
      });
    }
    voiceJobs = voiceJobs.filter((item) => item.jobId !== job.jobId);
    await readCustomVoices();
  } catch (error) {
    job.state = "failed";
    job.error = sentence(error);
    renderPage();
  }
}

function dismissVoiceJob(jobId) {
  voiceJobs = voiceJobs.filter((item) => item.jobId !== jobId);
  renderPage();
}

function ownVoiceEntries() {
  const updatesById = new Map(voiceJobs.filter((job) => job.kind === "update").map((job) => [job.id, job]));
  const entries = state.customVoices.map((voice) => {
    const job = updatesById.get(voice.id);
    if (job) {
      return {
        id: voice.id,
        name: job.name,
        lang: job.lang,
        state: job.state,
        error: job.error,
        warnings: [],
        existing: voice,
        job,
      };
    }
    return {
      id: voice.id,
      name: voice.name,
      lang: voice.lang,
      state: "ready",
      error: "",
      warnings: voice.warnings || [],
      existing: voice,
      job: null,
    };
  });
  for (const job of voiceJobs) {
    if (job.kind === "add") {
      entries.push({
        id: `pending-${job.jobId}`,
        name: job.name,
        lang: job.lang,
        state: job.state,
        error: job.error,
        warnings: [],
        existing: null,
        job,
      });
    }
  }
  entries.sort((a, b) => a.name.toLowerCase().localeCompare(b.name.toLowerCase()) || a.id.localeCompare(b.id));
  return entries;
}

function dropVoiceFile(filePath) {
  if (!filePath) return;
  if (activeImportLoader) {
    activeImportLoader(filePath);
    return;
  }
  const { neuttsActive } = voiceModelState();
  if (!neuttsActive) {
    toast("Your own voices need NeuTTS Mini 1.");
    return;
  }
  openVoiceImportSheet({ initialPath: filePath });
}

function voiceGroup() {
  const { voice, downloading, voiceDownloading, error, model, activeModel, quality, neuttsActive, canSpeak } = voiceModelState();
  const switchVoiceMessages = andRefresh((on) => {
    if (!on) stopVoiceAudio(false);
    return invoke("set_voice_messages", { on });
  });
  const switchVoiceModel = andRefresh((next) => {
    stopVoiceAudio(false);
    return invoke("set_voice_model", { model: next });
  });
  const switchVoiceQuality = andRefresh((next) => invoke("set_voice_quality", { quality: next }));

  const standingIn = activeModel && activeModel !== model ? VOICE_MODEL_LABEL[activeModel] : null;
  const modelStatusText = standingIn && voiceDownloading !== null
    ? `Speaking with ${standingIn} · ${voiceDownloading}%`
    : standingIn
      ? `Speaking with ${standingIn}`
      : voiceDownloading !== null
        ? `Downloading ${voiceDownloading}%`
        : voice.fallback_reason
          ? sentence(voice.fallback_reason)
          : "";
  const modelStatusTip = voice.fallback_reason || (voiceDownloading !== null ? "Downloading the speaking voice model" : null);
  const ownTip = !neuttsActive
    ? (model === "neutts" && voiceDownloading !== null ? "Wait until NeuTTS Mini 1 finishes downloading" : "Your own voices need NeuTTS Mini 1")
    : null;
  const ownVoices = ownVoiceEntries();

  const list = voice.on ? h("div", { id: "voices-list" },
    ownVoices.map((entry) => ownVoiceRow(entry, { neuttsActive, ownTip })),
    h("div", { class: "voice-builtins", id: "builtin-voices" },
      state.builtinVoices.map(({ id, label }) => {
        const playing = voiceAudio.id === id;
        const loading = voiceAudio.loading === id;
        return h("div", { class: "voice-builtin", "data-voice-id": id },
          h("span", { class: "voice-builtin-name truncate" }, label),
          h("button", {
            class: "link-btn voice-play", "data-action": "play", "aria-label": `${playing ? "Stop" : "Play"} ${label}`,
            "aria-busy": loading ? "true" : null, disabled: !canSpeak,
            onClick: () => toggleVoicePreview(id),
          }, playing ? "Stop" : "Play"));
      }))) : null;

  return h("div", { class: "group", id: "voice-settings" },
    // Whether this machine hears what is recorded in an App and says agents' lines for it, both models kept loaded.
    h("div", { class: "setting-row", id: "voice-messages", "data-state": !voice.on ? "off" : error ? "failed" : (downloading !== null || voiceDownloading !== null) ? "downloading" : "ready" },
      h("div", { class: "setting-label", "data-tip": "Hears what you record in the App and says agents' lines, on this computer, with Fluid Speech Pro by FluidVoice and Phonon 40M Multilingual by Gradium or NeuTTS Mini 1 by Neuphonic, kept loaded while on" }, "Voice"),
      h("div", { class: "setting-control" },
        downloading !== null ? h("span", { class: "state waiting", id: "voice-messages-progress", "data-tip": "Downloading the voice models" }, `Downloading ${downloading}%`) : null,
        toggle({
          id: "voice-messages-switch", on: Boolean(voice.on), label: "Voice",
          tip: voice.on ? "Off deletes the voice models from this computer. Your own voices stay." : "Downloads the voice models, about 1 GB",
          // Off throws away a download of about 1 GB, so it asks first.
          change: (on) => on ? switchVoiceMessages(true) : confirmSheet({
            title: downloading !== null ? "Stop downloading the voice models?" : "Switch off voice?",
            confirm: downloading !== null ? "Stop" : "Switch off", id: "confirm-voice-off",
            tip: "Deletes the voice models from this computer. Your own voices stay. Switching on again downloads the models again, about 1 GB.",
            onConfirm: () => switchVoiceMessages(false).catch(toast),
          }),
        }))),
    voice.on ? h("div", { class: "setting-row", id: "voice-model", "data-model": model, "data-active-model": activeModel || "" },
      h("div", { class: "setting-label", "data-tip": "Phonon 40M Multilingual by Gradium uses built-in voices only. NeuTTS Mini 1 by Neuphonic supports voices of your own." }, "Voice model"),
      h("div", { class: "setting-control" },
        modelStatusText ? h("span", { class: "state waiting truncate", id: "voice-model-status", "data-tip": modelStatusTip }, modelStatusText) : null,
        segmented([
          ["phonon", "Phonon 40M", "By Gradium. Built-in voices only."],
          ["neutts", "NeuTTS Mini 1", "By Neuphonic. Speaks in five languages and supports voices of your own."],
        ], model, (next) => { if (next !== model) switchVoiceModel(next).catch(toast); }, { label: "Voice model" }))) : null,
    voice.on && model === "phonon" ? h("div", { class: "setting-row", id: "voice-quality", "data-quality": quality },
      h("div", { class: "setting-label", "data-tip": "4-bit (60 MB) is faster; 8-bit (75 MB) uses higher-precision Phonon weights" }, "Voice quality"),
      h("div", { class: "setting-control" },
        segmented([
          ["q4k", "4-bit", "Faster, smaller weights (60 MB, default)"],
          ["q8", "8-bit", "Higher-precision weights (75 MB)"],
        ], quality, (next) => { if (next !== quality) switchVoiceQuality(next).catch(toast); }, { label: "Voice quality" }))) : null,
    error ? h("div", { class: "setting-row" },
      h("div", { class: "notice grow", id: "voice-messages-error" }, sentence(error)),
      h("button", {
        class: "btn", id: "voice-messages-retry",
        "data-tip": voice.error ? "Downloads the voice models again" : "Tries the speaking voice again",
        onClick: () => switchVoiceMessages(true).catch(toast),
      }, "Try again")) : null,
    voice.on ? h("div", { class: "setting-row", id: "voices-header" },
      h("div", { class: "setting-label", "data-tip": "Voices kept on this computer. Drop a 5 to 8 second WAV file on the list to import it." }, "Voices"),
      h("div", { class: "setting-control" },
        h("button", {
          class: "btn primary", id: "import-voice", disabled: !neuttsActive,
          "data-tip": ownTip || "Import a 5 to 8 second WAV recording as a voice",
          onClick: () => openVoiceImportSheet(),
        }, "Import"))) : null,
    list);
}

function ownVoiceRow(entry, { neuttsActive, ownTip }) {
  const making = entry.state === "making";
  const failed = entry.state === "failed";
  const playing = voiceAudio.id === entry.id;
  const loading = voiceAudio.loading === entry.id;
  const openEdit = () => {
    if (making) return;
    if (entry.existing) openVoiceImportSheet({ existing: entry.existing });
    else if (entry.job) openVoiceImportSheet({ initialPath: entry.job.path, draft: entry.job });
  };
  const actionControl = making
    ? h("span", { class: "state waiting", "data-state": "making" }, "Making")
    : failed
      ? h("div", { class: "voice-row-actions" },
        h("span", { class: "state failed", "data-state": "failed" }, "Failed"),
        h("button", { class: "link-btn", "data-action": "retry", "aria-label": `Try again for ${entry.name}`, onClick: () => runVoiceJob(entry.job) }, "Try again"))
      : h("button", {
        class: "link-btn voice-play", "data-action": "play", "aria-label": `${playing ? "Stop" : "Play"} ${entry.name}`,
        "aria-busy": loading ? "true" : null, disabled: !neuttsActive, "data-tip": ownTip,
        onClick: () => toggleVoicePreview(entry.id),
      }, playing ? "Stop" : "Play");
  const removeControl = making
    ? h("button", { class: "link-btn remove", "data-action": "remove", "aria-label": `Remove ${entry.name}`, disabled: true }, "Remove")
    : failed
      ? h("button", {
        class: "link-btn remove", "data-action": "remove",
        "aria-label": entry.job?.kind === "update" ? `Cancel changes to ${entry.name}` : `Remove ${entry.name}`,
        onClick: () => dismissVoiceJob(entry.job.jobId),
      }, entry.job?.kind === "update" ? "Cancel" : "Remove")
      : h("button", {
        class: "link-btn remove", "data-action": "remove", "aria-label": `Remove ${entry.name}`,
        "data-tip": "Deletes this voice from this machine",
        onClick: () => confirmRemoveVoice(entry.existing),
      }, "Remove");
  return h("div", { class: "voice-row", "data-voice-id": entry.id, "data-voice-name": entry.name, "data-voice-state": entry.state },
    h("div", { class: "voice-row-main" },
      h("button", {
        class: "open name truncate", "aria-label": entry.name, disabled: making,
        "data-tip": making ? "Making this voice" : "Rename or remake this voice",
        onClick: openEdit,
      }, entry.name),
      h("div", { class: "muted truncate" }, VOICE_LANG_LABEL[entry.lang] ?? entry.lang),
      h("div", { class: "voice-row-actions" }, actionControl),
      removeControl),
    failed && entry.error ? h("div", { class: "voice-note notice", role: "alert" }, entry.error) : null,
    !failed && !making && entry.warnings?.length
      ? h("div", { class: "voice-note warning", "data-voice-warning": "" }, entry.warnings.map(sentence).join(" ")) : null);
}

function confirmRemoveVoice(voice) {
  confirmSheet({
    title: `Remove ${voice.name}?`,
    confirm: "Remove",
    id: "confirm-remove-voice",
    body: h("p", { class: "muted" }, "Agents using this voice go back to their built-in voice."),
    tip: "Deletes this voice and its kept recording from this computer",
    onConfirm: async () => {
      if (voiceAudio.id === voice.id || voiceAudio.loading === voice.id) stopVoiceAudio(false);
      try {
        await invoke("remove_custom_voice", { id: voice.id });
        await readCustomVoices();
      } catch (error) { toast(error); }
    },
  });
}

function openVoiceImportSheet({ initialPath = null, existing = null, draft = null } = {}) {
  const editing = Boolean(existing);
  const form = {
    path: initialPath || draft?.path || "",
    lang: existing?.lang || draft?.lang || "en",
    pcm: null,
    rate: 24000,
    fileError: "",
    checking: false,
  };
  let loadToken = 0;
  let nameTouched = Boolean(existing || draft?.name);
  let wordsTouched = Boolean(existing || draft?.transcript);
  let modalPlaying = false;
  let modalPlayToken = 0;

  const stopModalPlayback = () => {
    modalPlayToken += 1;
    if (modalPlaying) {
      modalPlaying = false;
      stopVoiceAudio(false);
      if (playRecording.isConnected) playRecording.textContent = "Play";
    }
  };

  const fileBox = h("div", {
    class: "path path-tail", id: "voice-file",
    "data-tip": editing ? existing.wav_file : form.path || null,
  }, editing ? existing.wav_file : fileBasename(form.path));
  const fileError = h("div", { class: "form-error notice", id: "voice-file-error", role: "alert", hidden: true });
  const name = h("input", {
    id: "voice-name", value: existing?.name || draft?.name || "", maxlength: "40",
    spellcheck: "false", autocomplete: "off", "aria-label": "Name",
    onInput: () => { nameTouched = true; ready(); },
    onKeydown: (event) => { if (event.key === "Enter") submit(); },
  });
  const nameError = h("div", { class: "form-error notice", id: "voice-name-error", role: "alert", hidden: true });
  const langHost = h("div", { id: "voice-lang" });
  const transcript = h("textarea", {
    id: "voice-transcript", rows: "3", maxlength: "400", "aria-label": "Words",
    value: existing?.transcript || draft?.transcript || "",
    onInput: () => { wordsTouched = true; ready(); },
  });
  const wordsError = h("div", { class: "form-error notice", id: "voice-words-error", role: "alert", hidden: true });
  const consent = editing ? null : h("input", {
    type: "checkbox", id: "voice-consent", checked: Boolean(draft?.consent),
    onChange: () => ready(),
  });
  const error = h("div", { class: "notice", id: "voice-error", role: "alert", hidden: true });

  const toggleRecordingPlayback = async () => {
    if (modalPlaying) { stopModalPlayback(); return; }
    stopVoiceAudio(false);
    const token = ++modalPlayToken;
    if (editing && !form.pcm) {
      playRecording.disabled = true;
      playRecording.setAttribute("aria-busy", "true");
      try {
        const audio = await invoke("read_custom_voice_recording", { id: existing.id });
        if (modalPlayToken !== token || !playRecording.isConnected) return;
        form.pcm = audio.pcm;
        form.rate = audio.rate;
      } catch (reason) {
        if (playRecording.isConnected) showNotice(error, reason);
        return;
      } finally {
        if (playRecording.isConnected) {
          playRecording.removeAttribute("aria-busy");
          playRecording.disabled = false;
        }
      }
    }
    if (!form.pcm) return;
    modalPlaying = true;
    playRecording.textContent = "Stop";
    playPcmBase64(form.pcm, form.rate, () => {
      if (modalPlayToken === token) {
        modalPlaying = false;
        if (playRecording.isConnected) playRecording.textContent = "Play";
      }
    });
  };

  const playRecording = h("button", {
    class: "btn", id: "play-voice-recording", "aria-label": "Play recording",
    hidden: !editing && !form.path, disabled: !editing && !form.pcm,
    onClick: toggleRecordingPlayback,
  }, "Play");

  const choose = editing ? null : h("button", {
    class: "btn", id: "choose-voice-file", "data-tip": "Choose a 5 to 8 second WAV recording on this computer",
    onClick: async () => {
      try {
        const picked = await invoke("pick_voice_file");
        if (picked) { wordsTouched = false; void loadRecording(picked); }
      } catch (reason) { showNotice(error, reason); }
    },
  }, "Choose");

  const paintLang = () => {
    replace(langHost, segmented(VOICE_LANGS, form.lang, (next) => { form.lang = next; paintLang(); ready(); }, { label: "Language" }));
  };
  paintLang();

  const save = h("button", { class: "btn primary", id: "save-voice", onClick: submit }, editing ? "Save" : "Import");

  function ready() {
    const trimmedName = name.value.trim();
    const trimmedWords = transcript.value.trim();
    const nameProblem = voiceNameError(trimmedName, existing?.id ?? null, draft?.jobId ?? null);
    name.classList.toggle("invalid", Boolean(nameProblem));
    showNotice(nameError, nameProblem);

    const { neuttsActive } = voiceModelState();
    if (editing) {
      const changed = trimmedName !== existing.name || trimmedWords !== existing.transcript || form.lang !== existing.lang;
      const needsRemake = trimmedWords !== existing.transcript || form.lang !== existing.lang;
      const blockedByModel = needsRemake && !neuttsActive;
      showNotice(error, blockedByModel ? "Switch the voice model to NeuTTS Mini 1 to remake a voice." : "");
      save.disabled = !trimmedName || !trimmedWords || Boolean(nameProblem) || !changed || blockedByModel;
      return;
    }
    showNotice(error, "");
    save.disabled = !form.path || form.checking || Boolean(form.fileError) || !trimmedName || Boolean(nameProblem) || !trimmedWords || !consent.checked;
  }

  async function loadRecording(filePath) {
    stopModalPlayback();
    const token = ++loadToken;
    form.path = filePath;
    form.pcm = null;
    form.fileError = "";
    form.checking = true;
    fileBox.textContent = fileBasename(filePath);
    fileBox.dataset.tip = filePath;
    fileBox.setAttribute("aria-description", filePath);
    fileBox.classList.remove("invalid");
    showNotice(fileError, "");
    showNotice(wordsError, "");
    playRecording.hidden = false;
    playRecording.disabled = true;
    if (!nameTouched || !name.value.trim()) {
      name.value = tidyVoiceName(filePath);
      nameTouched = false;
    }
    if (!wordsTouched) {
      transcript.value = "";
      transcript.placeholder = "Transcribing…";
      transcript.setAttribute("aria-busy", "true");
    }
    ready();
    try {
      const preview = await invoke("transcribe_voice_file", { path: filePath });
      if (token !== loadToken || !save.isConnected) return;
      form.checking = false;
      form.pcm = preview?.pcm || null;
      form.rate = preview?.rate || 24000;
      playRecording.disabled = !form.pcm;
      transcript.placeholder = "";
      transcript.removeAttribute("aria-busy");
      if (!wordsTouched && preview?.transcript) transcript.value = preview.transcript;
      if (preview?.transcript_error) showNotice(wordsError, preview.transcript_error);
      ready();
    } catch (reason) {
      if (token !== loadToken || !save.isConnected) return;
      form.checking = false;
      form.fileError = sentence(reason);
      fileBox.classList.add("invalid");
      showNotice(fileError, form.fileError);
      playRecording.disabled = true;
      transcript.placeholder = "";
      transcript.removeAttribute("aria-busy");
      ready();
    }
  }

  function submit() {
    if (save.disabled) return;
    const trimmedName = name.value.trim();
    const trimmedWords = transcript.value.trim();
    stopModalPlayback();
    if (editing) {
      voiceJobs = voiceJobs.filter((item) => !(item.kind === "update" && item.id === existing.id));
      const job = {
        jobId: nextVoiceJobId++,
        kind: "update",
        id: existing.id,
        name: trimmedName,
        transcript: trimmedWords,
        lang: form.lang,
        state: "making",
        error: "",
      };
      voiceJobs.push(job);
      closeSheet();
      void runVoiceJob(job);
      return;
    }
    if (draft) voiceJobs = voiceJobs.filter((item) => item.jobId !== draft.jobId);
    const job = {
      jobId: nextVoiceJobId++,
      kind: "add",
      path: form.path,
      name: trimmedName,
      transcript: trimmedWords,
      lang: form.lang,
      consent: true,
      state: "making",
      error: "",
    };
    voiceJobs.push(job);
    closeSheet();
    void runVoiceJob(job);
  }

  const row = (label, tip, control, top = false) => h("div", { class: `form-row ${top ? "top-align" : ""}` },
    h("div", { class: "form-label", "data-tip": tip || null }, label),
    h("div", { class: "form-control" }, control));

  openSheet(editing ? existing.name : "Import voice",
    h("div", { class: "form voice-form", id: "voice-import-form" },
      h("div", { class: "form-field" },
        row("Recording", "A 5 to 8 second uncompressed WAV recording of one speaker", [fileBox, playRecording, choose]),
        fileError),
      h("div", { class: "form-field" },
        row("Name", null, [name]),
        nameError),
      row("Language", "Language spoken in the recording", [langHost]),
      h("div", { class: "form-field" },
        row("Words", "Exact words spoken in the recording", [transcript], true),
        wordsError),
      editing ? null : h("div", { class: "voice-consent-row" },
        h("label", { class: "check voice-consent" }, consent, h("span", {}, "I have the speaker's explicit consent to clone this voice")))),
    error,
    h("div", { class: "sheet-actions" },
      h("button", { class: "btn", id: "voice-cancel", onClick: closeSheet }, "Cancel"),
      save));

  if (!editing) activeImportLoader = (path) => { wordsTouched = false; void loadRecording(path); };
  document.querySelector(".scrim")?.addEventListener("close", () => {
    stopModalPlayback();
    activeImportLoader = null;
  }, { once: true });

  ready();
  if (!editing && form.path) void loadRecording(form.path);
  if (!editing && !form.path) choose?.focus();
  else name.focus();
}

// Tauri native drag-and-drop: dropping one WAV on the voices list opens the import window with it.
if (window.__TAURI__?.event?.listen) {
  const overVoices = (position) => {
    const list = document.getElementById("voices-list");
    if (!list || state.tab !== "settings") return false;
    if (!position) return true;
    const scale = window.devicePixelRatio || 1;
    const x = position.x / scale;
    const y = position.y / scale;
    const rect = (document.getElementById("voice-settings") || list).getBoundingClientRect();
    return x >= rect.left && x <= rect.right && y >= rect.top && y <= rect.bottom;
  };
  const setDropHighlight = (on) => document.getElementById("voices-list")?.classList.toggle("drop-active", Boolean(on));
  window.__TAURI__.event.listen("tauri://drag-over", ({ payload }) => {
    setDropHighlight(voiceModelState().neuttsActive && overVoices(payload?.position));
  }).catch(() => {});
  window.__TAURI__.event.listen("tauri://drag-leave", () => setDropHighlight(false)).catch(() => {});
  window.__TAURI__.event.listen("tauri://drag-drop", ({ payload }) => {
    setDropHighlight(false);
    const paths = payload?.paths || [];
    if (!paths.length) return;
    if (!activeImportLoader && (!overVoices(payload?.position) || document.querySelector(".scrim"))) return;
    if (paths.length > 1) { toast("Drop one WAV file at a time."); return; }
    dropVoiceFile(paths[0]);
  }).catch(() => {});
}

/** This Bridge Service's version, and the Task Hub's as it last said. Each App's is on its row in People. */
function versionsGroup() {
  const { status } = state;
  const mine = status.version || "";
  const hubOn = status.task_hub !== false;
  const hubDiffers = Boolean(status.hub_version && mine) && releaseOf(status.hub_version) !== releaseOf(mine);
  return h("div", { class: "group", id: "version-settings" },
    namedRow("Bridge Service", { id: "version-bridge", "data-version": mine },
      h("span", { class: "setting-value version selectable" }, mine || "Unknown")),
    // With the Task Hub off nothing here is asked outside, so there is nothing to switch.
    hubOn ? updateRow(state.update) : null,
    hubOn && status.connected ? namedRow("Task Hub", { id: "version-hub", "data-version": status.hub_version || "" },
      h("span", {
        class: `setting-value version selectable ${hubDiffers ? "differs" : ""}`,
        "data-tip": hubDiffers ? "Another release than this Bridge Service. Update them together." : status.hub_version ? null : "Too old to say its version",
      }, status.hub_version || "Unknown")) : null);
}

// ---- sheets ------------------------------------------------------------------------

function openProjectSheet(existing, showPeople = false) {
  // The agents this machine offers, and the one the project has, which stays offered while it has it. With none
  // offered, such as before any is installed, every agent is listed.
  const offered = (state.status.agents ?? []).filter((agent) => agent.offered || agent.harness === existing?.harness).map((agent) => agent.harness);
  const agents = Object.entries(HARNESS).filter(([harness]) => !offered.length || offered.includes(harness));
  const form = {
    folder: existing?.folder || "",
    name: existing?.name || "",
    harness: existing?.harness || (agents.some(([harness]) => harness === "claude") ? "claude" : agents[0][0]),
    access: existing?.access || "edit_folder",
    // The agent program the project's Director is on, or off.
    director: existing?.director || "off",
  };
  const directorWas = form.director;
  let shared = existing && state.people.some((person) => !person.owner && person.projects?.[existing.id]);
  const ready = () => { save.disabled = !form.folder || !name.value.trim() || (form.harness === "codex" && shared); };
  const name = h("input", { id: "project-name", value: form.name, spellcheck: "false", "aria-label": "Name", onInput: ready, onKeydown: (event) => { if (event.key === "Enter") submit(); } });
  const path = folderPath(form.folder, { class: "path path-tail selectable", id: "project-folder" });
  const error = h("div", { class: "notice", id: "project-error", hidden: true });
  const harnessHost = h("div");
  const accessHost = h("div");
  const directorHost = h("div", { id: "project-director" });

  const sharingState = () => {
    const invite = name.closest(".sheet")?.querySelector("#card-invite");
    if (invite) {
      invite.disabled = form.harness === "codex";
      invite.textContent = invite.disabled ? "Owners only" : "Invite";
      invite.dataset.tip = invite.disabled ? CODEX_PRIVATE : `Give access on ${state.status.machine_name || "this machine"}`;
      invite.setAttribute("aria-description", invite.dataset.tip);
    }
    showNotice(error, form.harness === "codex" && shared ? "Remove members before switching to Codex." : "");
    ready();
  };
  const paint = () => {
    replace(harnessHost, segmented(agents, form.harness, (value) => { form.harness = value; paint(); sharingState(); }, { label: "Agent" }));
    const access = segmented([
      ["edit_folder", "Edit this folder", "The agent can change files in this folder without asking. Other actions are refused."],
      ["full_access", "Full access", "The agent can run any command on this machine without asking."],
    ], form.access, (value) => { form.access = value; paint(); }, { label: "Access" });
    access.classList.toggle("danger", form.access === "full_access");
    replace(accessHost, access);
    // Off, or the agent program it leads the project on. One it is on stays offered while it is.
    const programs = Object.entries(HARNESS).filter(([harness]) => !offered.length || offered.includes(harness) || harness === directorWas);
    replace(directorHost, segmented([["off", "Off"], ...programs], form.director, (value) => { form.director = value; paint(); }, { label: "Director" }));
  };
  paint();

  const submit = async () => {
    if (save.disabled) return;
    form.name = name.value;
    save.disabled = true;
    try {
      const id = existing
        ? (await invoke("update_project", { id: existing.id, name: form.name, harness: form.harness, access: form.access }), existing.id)
        : (await invoke("add_project", { name: form.name, folder: form.folder, harness: form.harness, access: form.access }))?.id;
      if (id && form.director !== directorWas) await invoke("set_director", { id, harness: form.director === "off" ? null : form.director });
      closeSheet();
      await refresh();
    } catch (message) {
      showNotice(error, message);
      ready();
    }
  };
  const choose = async () => {
    let folder;
    try {
      folder = await invoke("pick_folder");
    } catch (reason) { showNotice(error, reason); return; }
    if (!folder) return;
    form.folder = folder;
    path.textContent = `‎${folder}‎`;
    path.dataset.tip = folder;
    path.setAttribute("aria-description", folder);
    if (!name.value) name.value = folder.split(/[\\/]/).filter(Boolean).pop() || "";
    ready();
  };
  const save = h("button", { class: "btn primary", id: "save-project", onClick: submit }, existing ? "Save" : "Add");

  // One field per row, each named on its left, as in Settings.
  const row = (label, ...control) => h("div", { class: "form-row" }, h("div", { class: "form-label" }, label), h("div", { class: "form-control" }, control));
  openSheet(existing ? existing.name : "Add project",
    h("div", { class: "form" },
      row("Folder", path, existing ? null : h("button", { class: "btn", id: "choose-folder", "data-tip": "Pick the project folder on this machine", onClick: choose }, "Choose")),
      row("Name", name),
      row("Agent", harnessHost),
      row("Access", accessHost),
      row("Director", directorHost)),
    existing ? projectPeople(existing, {
      machine: state.status.machine_name || "this machine",
      showPeople,
      onList: (people) => { shared = people.some((person) => !person.owner); sharingState(); },
      list: () => invoke("people"),
      change: andRefresh((person, projects) => invoke("set_person", { appId: person.app_id, name: null, projects })),
      invite: ({ code, name, projects }) => pairCode(code, { name, projects }),
      pairing: () => invoke("code_pairing"),
    }) : null,
    error,
    h("div", { class: "sheet-actions" },
      h("button", { class: "btn", id: "project-cancel", onClick: closeSheet }, "Cancel"),
      save));
  ready();
  // A new project starts with its folder, so that is where the keyboard is.
  if (!existing) document.getElementById("choose-folder")?.focus();
  if (showPeople) document.getElementById("card-people")?.focus({ preventScroll: true });
}

/** What removing a project takes with it and what it leaves, a line each, named for tools by what it is about. */
function removalLines(project) {
  const { director, scheduled, rooms } = project;
  // Those who reach nothing else here are unpaired with it.
  const people = state.people.filter((person) => !person.owner && Object.keys(person.projects ?? {}).join() === project.id)
    .map((person) => personLabel(person, state.people));
  return [
    ["folder", "The folder and its files stay on this machine."],
    ["board", `Its board ${director ? "and its Director go" : "goes"}. Added again, the project starts with an empty board.`],
    ["history", "Old conversations and finished cards stay in History, to read only."],
    scheduled ? ["scheduled", scheduled === 1 ? "Its scheduled card won't run." : `Its ${scheduled} scheduled cards won't run.`] : null,
    rooms.length ? ["rooms", `Its agent no longer answers in ${rooms.length > 2 ? `its ${rooms.length} rooms` : `the ${rooms.length === 1 ? "room" : "rooms"} ${rooms.join(" and ")}`}.`] : null,
    people.length ? ["people", `${people.length > 2 ? `${people.length} people` : people.join(" and ")} ${people.length === 1 ? "loses" : "lose"} access to this machine.`] : null,
  ].filter(Boolean);
}

function confirmRemove(project) {
  const change = andRefresh(invoke);
  confirmSheet({
    title: `Remove ${project.name} from UniMatrix?`, confirm: "Remove", id: "confirm-remove",
    body: h("ul", { id: "confirm-remove-loses" }, removalLines(project).map(([about, line]) => h("li", { "data-loses": about }, line))),
    aside: project.director ? {
      label: "Only switch off the Director", id: "confirm-remove-director-off",
      onPress: () => change("set_director", { id: project.id, harness: null }).catch(toast),
    } : null,
    onConfirm: () => change("remove_project", { id: project.id }).catch(toast),
  });
}

renderTop();
invoke("autostart_enabled").then((enabled) => { state.autostart = enabled; renderPage(); }).catch(toast);
invoke("list_builtin_voices").then((voices) => { state.builtinVoices = voices; renderPage(); }).catch(toast);
refresh();
setInterval(refresh, 2000);
// A hidden window's page is slowed down, so it looks again the moment the window opens.
document.addEventListener("visibilitychange", () => { if (document.visibilityState === "visible") refresh(); });
