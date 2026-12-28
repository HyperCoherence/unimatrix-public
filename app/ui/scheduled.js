// Scheduled: every card put on a schedule, on every project and machine, in the order they run. A card goes on a
// schedule with the user's signed Schedule press, on a plan or a board card, at the times its agent proposed or
// the user set. Its machine then starts it at each of them, in a conversation of its own. Any change to its brief
// or times that the user did not sign waits for the press again, and the row says so with its Schedule.

const WEEK = [["mon", "Mon"], ["tue", "Tue"], ["wed", "Wed"], ["thu", "Thu"], ["fri", "Fri"], ["sat", "Sat"], ["sun", "Sun"]];
const WORKDAYS = ["mon", "tue", "wed", "thu", "fri"];
const REPEATS = [["once", "Once"], ["daily", "Daily"], ["weekdays", "Weekdays"], ["days", "Days"], ["every", "Every"]];
// Looked at again this often while the page is on screen, since a run moves its card's next time on.
const SCHEDULED_EVERY = 30000;

/** This device's time zone, which the user's times are in. */
const deviceZone = () => { try { return Intl.DateTimeFormat().resolvedOptions().timeZone || ""; } catch { return ""; } };

const pad = (number) => String(number).padStart(2, "0");
const dayKey = (date) => `${date.getFullYear()}-${pad(date.getMonth() + 1)}-${pad(date.getDate())}`;

/** Tomorrow at 09:00, once: where a card with no proposed times starts. */
function defaultSchedule() {
  const tomorrow = new Date(Date.now() + 86400000);
  return { repeat: "once", date: dayKey(tomorrow), at: "09:00" };
}

/** How a schedule repeats, as the editor's choice. */
function repeatOf(schedule) {
  if (schedule.repeat !== "days") return schedule.repeat;
  const days = schedule.days ?? [];
  if (days.length === 7) return "daily";
  if (days.length === 5 && WORKDAYS.every((day) => days.includes(day))) return "weekdays";
  return "days";
}

/** How a schedule repeats, in a word or two. */
function repeatWords(schedule) {
  if (!schedule) return "";
  const repeat = repeatOf(schedule);
  if (repeat === "once") return "Once";
  if (repeat === "every") return schedule.hours === 1 ? "Every hour" : `Every ${schedule.hours} hours`;
  if (repeat === "days") return WEEK.filter(([day]) => schedule.days.includes(day)).map(([, name]) => name).join(" ");
  return REPEATS.find(([value]) => value === repeat)[1];
}

/** A schedule in a few words: "Weekdays 07:30", "Once 10 Dec 09:00", "Every 3 hours". */
function scheduleWords(schedule) {
  if (!schedule) return "";
  if (schedule.repeat === "every") return repeatWords(schedule);
  if (schedule.repeat === "once") return `Once ${dayWords(new Date(`${schedule.date}T${schedule.at}`))} ${schedule.at}`;
  return `${repeatWords(schedule)} ${schedule.at}`;
}

/** A day near now as people say it: Today, Tomorrow, a weekday within the week, or a date. */
function dayWords(date) {
  const today = new Date();
  const days = Math.round((new Date(date.getFullYear(), date.getMonth(), date.getDate()) - new Date(today.getFullYear(), today.getMonth(), today.getDate())) / 86400000);
  if (days === 0) return "Today";
  if (days === 1) return "Tomorrow";
  if (days > 1 && days < 7) return date.toLocaleDateString(undefined, { weekday: "short" });
  return date.toLocaleDateString(undefined, { day: "numeric", month: "short" });
}

/** When a scheduled card runs next, in this device's time; a paused one says so. */
function nextRunWords(task) {
  if (task.paused) return "Paused";
  if (!task.approved || !task.next_at) return "";
  const at = new Date(task.next_at * 1000);
  return `${dayWords(at)} ${pad(at.getHours())}:${pad(at.getMinutes())}`;
}

/** The same times as another schedule, whatever their zone and however its machine wrote them out. */
const timesOf = (schedule) => schedule ? [schedule.repeat, schedule.date ?? "", schedule.at ?? "", schedule.hours ?? "", (schedule.days ?? []).join(" ")].join("|") : "";
const sameTimes = (a, b) => timesOf(a) === timesOf(b);

/**
 * The times a card runs, to set: how it repeats, then its date, days or hours, and its time of day. Each change
 * reaches `change` with the whole schedule, and the editor draws itself again.
 */
function scheduleEditor(schedule, change) {
  const editor = h("div", { class: "schedule-editor", id: "schedule-editor" });
  let current = { ...schedule };
  const set = (next) => { current = next; change(next); draw(); };
  const at = () => current.at ?? "09:00";
  const pick = (repeat) => {
    if (repeat === "once") set({ repeat: "once", date: current.date ?? defaultSchedule().date, at: at() });
    else if (repeat === "daily") set({ repeat: "days", days: WEEK.map(([day]) => day), at: at() });
    else if (repeat === "weekdays") set({ repeat: "days", days: [...WORKDAYS], at: at() });
    else if (repeat === "days") set({ repeat: "days", days: repeatOf(current) === "days" ? current.days : ["mon"], at: at() });
    else set({ repeat: "every", hours: current.hours ?? 3 });
  };
  const draw = () => {
    const repeat = repeatOf(current);
    const time = repeat === "every" ? null : h("input", {
      type: "time", class: "schedule-time", id: "schedule-time", value: at(), "aria-label": "Time",
      onChange: (event) => { if (event.target.value) set({ ...current, at: event.target.value }); },
    });
    const detail = repeat === "once"
      ? h("input", { type: "date", class: "schedule-date", id: "schedule-date", value: current.date, min: dayKey(new Date()), "aria-label": "Date",
        onChange: (event) => { if (event.target.value) set({ ...current, date: event.target.value }); } })
      : repeat === "days"
      ? h("div", { class: "schedule-days", id: "schedule-days", role: "group", "aria-label": "Days" }, WEEK.map(([day, name]) => {
        const on = current.days.includes(day);
        return h("button", {
          class: `day ${on ? "on" : ""}`, "data-day": day, "aria-pressed": on ? "true" : "false",
          onClick: () => {
            const days = on ? current.days.filter((one) => one !== day) : [...current.days, day];
            if (days.length) set({ ...current, days: WEEK.map(([one]) => one).filter((one) => days.includes(one)) });
          },
        }, name);
      }))
      : repeat === "every"
      ? h("label", { class: "schedule-hours" },
        h("input", { type: "number", id: "schedule-hours", min: "1", max: "168", value: String(current.hours), "aria-label": "Hours",
          onChange: (event) => { const hours = Math.round(Number(event.target.value)); if (hours >= 1 && hours <= 168) set({ ...current, hours }); } }),
        h("span", {}, current.hours === 1 ? "hour" : "hours"))
      : null;
    replace(editor, segmented(REPEATS, repeat, pick, { label: "Repeat" }), h("div", { class: "schedule-when" }, detail, time));
  };
  draw();
  return editor;
}

/**
 * Signs the user's Schedule on a card: its brief as on screen, and `schedule` in this device's zone. `runNow`
 * starts a run at once as well. True once its machine has it on its schedule.
 */
async function pressSchedule(task, schedule, runNow = false) {
  const project = state.projects.find((candidate) => candidate.id === task.project_id);
  if (!project || mayNotSendTo(project.machine_id)) return false;
  const done = await boardPress(task.id, async () => {
    try {
      await signSchedule(project, task, schedule, runNow);
      const taken = await untilScheduled(task, schedule, runNow);
      if (taken !== true) {
        toast(taken || `Sent to ${project.machine_name}, which has not put it on its schedule yet.`);
        return false;
      }
      delete board.when[task.id];
      if (board.scheduling === task.id) board.scheduling = null;
      return true;
    } catch (error) {
      toast(error);
      return false;
    }
  });
  if (done) toast(runNow ? `${task.title}: started` : `${task.title}: ${scheduleWords(schedule)}`);
  return done;
}

/**
 * Waits until the card's machine lists it as pressed, a few seconds at most: the machine takes a press from its queue
 * a moment after it arrives, and the card stays grey until then. True once it has: on its schedule at these times, or
 * for Run now, started or about to be, a one-off having left the list. Why, if the machine did not take it; else nothing.
 */
async function untilScheduled(task, schedule, runNow = false) {
  const pressed = Math.floor(Date.now() / 1000);
  for (let tries = 0; tries < 12; tries++) {
    await new Promise((resolve) => setTimeout(resolve, tries ? 500 : 150));
    const tasks = await api("GET", "/v1/scheduled").catch(() => null);
    if (!tasks) continue;
    const found = tasks.find((one) => one.id === task.id);
    const taken = runNow
      ? !found || (found.last_at ?? 0) > (task.last_at ?? 0) || (found.approved && found.next_at <= pressed + 60)
      : found?.approved && !found.paused && sameTimes(found.schedule, schedule);
    const refused = found?.problem && found.problem !== task.problem ? found.problem : null;
    if (taken || refused) {
      state.scheduled = tasks;
      paint();
      return taken ? true : refused;
    }
  }
  return null;
}

/** The signed press itself, which the App's native part makes, asking a phone's owner first. */
function signSchedule(project, task, schedule, runNow) {
  return invoke("set_schedule", {
    projectId: project.id, machineId: project.machine_id, projectName: project.name, machineName: project.machine_name, harness: task.run_harness || project.harness,
    taskId: task.id, brief: task.brief, schedule: { ...schedule, zone: deviceZone() }, runNow,
  });
}

/** A plan's text without the line proposing its times, which the card keeps as its schedule instead. */
const withoutScheduleLine = (plan) => plan.replace(/\n\s*[*_`]*schedule:[^\n]*\s*$/i, "").trimEnd();

/**
 * Schedule on a plan: a card in To do with the plan as its brief, put on the plan's proposed times with the
 * user's signed press, and the agent told not to carry it out now. With no times proposed, they are set first.
 */
function schedulePlan(card, plan) {
  if (card.plan_schedule) { schedulePlanAt(card, plan, card.plan_schedule); return; }
  let chosen = defaultSchedule();
  openSheet("Schedule", h("div", { class: "ask-sheet", id: "plan-schedule-sheet", "data-card": card.id },
    h("div", { class: "ask-sheet-title muted truncate" }, planTitle(plan, card.title)),
    scheduleEditor(chosen, (next) => { chosen = next; })),
  h("div", { class: "sheet-actions" },
    h("button", { class: "btn", id: "plan-schedule-cancel", onClick: closeSheet }, "Cancel"),
    h("button", {
      class: "btn primary", id: "plan-schedule-confirm",
      // Grey from the press until its machine answers; the sheet closes once the card is on its schedule.
      onClick: async (event) => {
        const button = event.currentTarget;
        Object.assign(button, { disabled: true }).setAttribute("aria-busy", "true");
        await schedulePlanAt(card, plan, chosen);
        button.disabled = false;
        button.removeAttribute("aria-busy");
      },
    }, "Schedule")));
}

async function schedulePlanAt(card, plan, schedule) {
  const project = state.projects.find((candidate) => candidate.id === card.project_id);
  if (!project || acting.has(card.id) || mayNotSendTo(project.machine_id)) return;
  // Grey from the press, so a second Schedule does not put a second card on a schedule.
  acting.set(card.id, "schedule");
  showPressed(card);
  let made = null;
  try {
    made = await api("POST", `/v1/projects/${project.id}/tasks`, { title: planTitle(plan, card.title), lane: "todo", brief: withoutScheduleLine(plan), origin_card_id: card.id });
    await signSchedule(project, made, schedule, false);
    const taken = await untilScheduled(made, schedule);
    if (taken !== true) throw taken || `Sent to ${project.machine_name}, which has not put it on its schedule yet.`;
  } catch (error) {
    // Refused, or the phone's owner said no: the plan still waits, and no card is left behind.
    if (made) api("DELETE", `/v1/projects/${project.id}/tasks/${made.id}`, { purge: true }).catch(() => {});
    acting.delete(card.id);
    showPressed(card);
    toast(error);
    return;
  }
  acting.delete(card.id);
  showPressed(card);
  closeSheet();
  delete plans[card.id];
  keepPlans();
  board.tasks = null;
  loadScheduled(true);
  try {
    await act("message", `I scheduled this plan (${scheduleWords(schedule)}). Don't carry it out now.`, card);
  } catch (error) {
    toast(error);
  }
  toast(`${project.name}: ${scheduleWords(schedule)}`);
}

// ---- the page ---------------------------------------------------------------------------

const scheduledState = { asking: false, at: 0, again: false };

/**
 * Reads every machine's scheduled cards. `now` asks even if they were read a moment ago, and once the read under
 * way is back. A read that crossed a press on a card is older than what the press showed, so it is thrown away,
 * as on the board, and the press reads them again when it settles.
 */
async function loadScheduled(now = false) {
  if (scheduledState.asking) { scheduledState.again ||= now; return; }
  if (!now && Date.now() - scheduledState.at < 1500) return;
  scheduledState.asking = true;
  scheduledState.at = Date.now();
  const mark = board.mark;
  try {
    const tasks = await api("GET", "/v1/scheduled");
    const crossed = state.scheduled !== null && (board.mark !== mark || board.pending.size > 0);
    if (!crossed) state.scheduled = tasks;
    else if (!board.pending.size) scheduledState.again = true;
  } catch (error) {
    if (state.view === "scheduled") toast(error);
  } finally {
    scheduledState.asking = false;
  }
  refreshTaskSheet();
  paint();
  if (scheduledState.again) {
    scheduledState.again = false;
    loadScheduled(true);
  }
}

setInterval(() => {
  if (state.view === "scheduled" && !state.openCard && document.visibilityState === "visible") loadScheduled(true);
}, SCHEDULED_EVERY);

/** Scheduled cards waiting for the user's press: proposed by an agent, or changed since it. */
const scheduledWaiting = () => (state.scheduled ?? []).filter((task) => !task.approved && !task.paused && !task.briefing && ownsProject(task.project_id)).length;

/** Everything the page shows, so it is drawn again when any of it changes. */
const scheduledLook = () => [JSON.stringify(state.scheduled), (state.scheduled ?? []).map(nextRunWords), [...board.pending.keys()].filter((key) => typeof key === "string")];

/** Every machine's scheduled cards in the order they run: the next first, then the ones waiting for Schedule, then the paused. */
const scheduledInOrder = () => [...(state.scheduled ?? [])]
  .sort((a, b) => (a.next_at === null) - (b.next_at === null) || (a.next_at ?? 0) - (b.next_at ?? 0) || a.paused - b.paused || a.title.localeCompare(b.title));

function scheduledView() {
  const tasks = scheduledInOrder();
  const projectOf = (task) => state.projects.find((project) => project.id === task.project_id);
  // A machine that is off says so, since its cards are not listed until it answers.
  const off = state.machines.filter((machine) => !machine.online && state.projects.some((project) => project.machine_id === machine.id));
  return h("main", { class: "page" }, phoneBar({ title: "Scheduled" }), h("div", { class: "narrow" },
    h("div", { class: "heading" }, h("h1", {}, "Scheduled"),
      ownedProjects().length ? h("button", { class: "btn primary", id: "new-scheduled", onClick: () => openNewTask(ownedProjects().find((project) => project.id === boardProject()?.id) ?? ownedProjects()[0], { schedule: true }) }, "New card") : null),
    nothingToWorkOn(),
    off.length ? h("div", { class: "notice", role: "status", id: "scheduled-offline" }, `${off.map((machine) => machine.name).join(", ")} ${off.length === 1 ? "is" : "are"} offline`) : null,
    tasks.length ? h("div", { class: "group", id: "scheduled-list" }, tasks.map((task) => scheduledRow(task, projectOf(task))))
      : state.loaded && state.projects.length ? h("div", { class: "empty-state muted", id: "no-scheduled" }, "Nothing scheduled") : null));
}

/** One scheduled card: when it runs next, or its Schedule while it waits for the press; its title; how it repeats; its project. */
function scheduledRow(task, project) {
  const waiting = !task.approved && !task.paused;
  const look = task.paused ? "paused" : task.approved ? "scheduled" : "waiting";
  // A schedule on a project shared with this App is its owner's to press.
  const next = waiting && !ownsProject(task.project_id) ? waitsFor(task.project_id, true)
    : waiting ? h("button", {
      class: "row-act primary", "data-action": "schedule", "data-task": task.id, disabled: task.briefing, ...pressedLook(boardPending(task.id)),
      "data-tip": task.problem ?? scheduleWords(task.schedule), onClick: (event) => { event.stopPropagation(); pressSchedule(task, task.schedule); },
    }, "Schedule")
    : h("span", { class: `next-run ${task.paused ? "muted" : ""}`, "data-tip": task.next_at ? new Date(task.next_at * 1000).toLocaleString() : null }, nextRunWords(task));
  return h("div", {
    class: "list-row scheduled-row", role: "button", tabindex: "0", "data-task": task.id, "data-title": task.title, "data-state": look,
    "aria-busy": boardPending(task.id) ? "true" : null,
    onClick: () => openTask(task), onKeydown: (event) => { if (event.key === "Enter") openTask(task); },
  },
    h("div", { class: "next" }, next),
    h("div", { class: "title truncate" }, task.title),
    h("div", { class: "muted truncate repeat" }, repeatWords(task.schedule)),
    h("div", { class: "muted truncate project", "data-tip": project?.machine_name ?? null }, project?.name ?? ""));
}
