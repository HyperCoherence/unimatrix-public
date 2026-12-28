// The microphone and speaker: recordings for the Project Agent, what agents say aloud, and Settings.
const voice = { phase: 0, devices: { mic: [], speaker: [] }, meter: null, micError: "" };

const DEVICE_STORE = { mic: "unimatrix.microphone", speaker: "unimatrix.speaker" };
const METER_DOTS = 28;

function savedDevice(kind) {
  try { return localStorage.getItem(DEVICE_STORE[kind]) || ""; } catch { return ""; }
}

function saveDevice(kind, id) {
  try { localStorage.setItem(DEVICE_STORE[kind], id); } catch {}
}

function toBase64(buffer) {
  const bytes = new Uint8Array(buffer);
  // In pieces, because a whole recording is too many arguments for one call.
  let binary = "";
  for (let at = 0; at < bytes.length; at += 0x8000) binary += String.fromCharCode(...bytes.subarray(at, at + 0x8000));
  return btoa(binary);
}

// ---- devices ------------------------------------------------------------------

async function requestMicrophone(id) {
  const audio = { channelCount: 1, echoCancellation: true, noiseSuppression: true, autoGainControl: true };
  try {
    return await navigator.mediaDevices.getUserMedia({ audio: id ? { ...audio, deviceId: { exact: id } } : audio });
  } catch (error) {
    if (id && (error.name === "OverconstrainedError" || error.name === "NotFoundError")) {
      saveDevice("mic", "");
      return navigator.mediaDevices.getUserMedia({ audio });
    }
    throw error;
  }
}

function deviceLabel(device) {
  return device.label.replace(/\s*\([0-9a-f]{4}:[0-9a-f]{4}\)\s*$/i, "").replace(/^Default - /, "Default: ");
}

async function loadDevices() {
  const found = await navigator.mediaDevices.enumerateDevices();
  const listed = (kind) => found
    .filter((device) => device.kind === kind && device.deviceId !== "communications")
    .map((device) => ({ id: device.deviceId === "default" ? "" : device.deviceId, label: deviceLabel(device) || "Default" }));
  voice.devices = { mic: listed("audioinput"), speaker: listed("audiooutput") };
  if (state.view === "settings" && !state.openCard) paint();
}

function chooseDevice(kind, id) {
  saveDevice(kind, id);
  if (kind === "mic") stopMeter();
  paintMain(false);
}

/** A button that opens a menu of choices, showing the one chosen. */
function choicePicker(id, choices, current, choose, label) {
  const shown = choices.find((choice) => choice.id === current)?.label ?? label;
  return h("button", {
    class: "picker-button", id, "aria-haspopup": "menu", disabled: !choices.length,
    onClick: (event) => openMenu(event.currentTarget, choices.map((choice) => ({
      label: choice.label, selected: choice.id === current, onSelect: () => choose(choice.id),
    }))),
  }, h("span", { class: "truncate" }, shown), icon("chooser", 15));
}

function devicePicker(kind, id) {
  const list = voice.devices[kind];
  const current = savedDevice(kind);
  return choicePicker(id, list, list.some((device) => device.id === current) ? current : list[0]?.id, (chosen) => chooseDevice(kind, chosen), "Default");
}

const levelBuffer = new Float32Array(1024);

function rawLevel(analyser) {
  if (!analyser) return 0;
  analyser.getFloatTimeDomainData(levelBuffer);
  let sum = 0;
  for (const sample of levelBuffer) sum += sample * sample;
  return Math.sqrt(sum / levelBuffer.length);
}

// ---- the wave ------------------------------------------------------------------

const WAVE_LAYERS = [[1, 1, 2.2], [-0.62, 0.42, 1.5], [0.36, 0.26, 1.2], [-0.18, 0.16, 1]];
const reducedMotion = matchMedia("(prefers-reduced-motion: reduce)");

function drawWave(canvas, amplitude, colour) {
  const ratio = devicePixelRatio || 1;
  const width = canvas.clientWidth;
  const height = canvas.clientHeight;
  if (canvas.width !== Math.round(width * ratio)) canvas.width = Math.round(width * ratio);
  if (canvas.height !== Math.round(height * ratio)) canvas.height = Math.round(height * ratio);
  const context = canvas.getContext("2d");
  context.setTransform(ratio, 0, 0, ratio, 0, 0);
  context.clearRect(0, 0, width, height);
  context.strokeStyle = colour;
  context.lineCap = "round";
  const middle = height / 2;
  const reach = middle - 3;
  const floor = reach * 0.035;
  for (const [scale, opacity, lineWidth] of WAVE_LAYERS) {
    context.globalAlpha = opacity;
    context.lineWidth = lineWidth;
    context.beginPath();
    for (let px = 0; px <= width; px += 2) {
      const x = (px / width) * 4 - 2;
      const envelope = (4 / (4 + x * x * x * x)) ** 4;
      const y = middle + (floor + reach * amplitude) * scale * envelope * Math.sin(x * 5.5 - voice.phase);
      if (px === 0) context.moveTo(px, y); else context.lineTo(px, y);
    }
    context.stroke();
  }
  context.globalAlpha = 1;
}

/** A colour of the theme, for drawing on a canvas, which cannot read CSS variables itself. */
function themeColour(name) {
  return getComputedStyle(document.documentElement).getPropertyValue(name).trim();
}

function microphoneMessage(error) {
  if (error?.name === "NotAllowedError") {
    return state.session?.mobile ? "Allow the microphone for UniMatrix in the phone's settings." : "Windows is blocking microphone access. Allow it in Privacy settings.";
  }
  if (error?.name === "NotFoundError") return "No microphone was found.";
  if (error?.name === "NotReadableError") return "Another program is using the microphone.";
  return String(error?.message ?? error);
}

// ---- recordings ----------------------------------------------------------------------
// Recorded here and turned into text on the Card's machine, so they need no key. The audio is handed over while
// the user talks, and heard whole after the stop. Hearing a long recording in pieces meanwhile is built and switched
// off (`crates/client/src/recording.rs` says why), and nothing here would change with it: one text comes back at the
// end. It goes to the Project Agent at once as the user's message, marked as transcribed, and is signed like anything
// typed: the press that ends the recording is the press that sends it.

// How long a recording may last until its machine has said, in seconds. One from before takes no more.
const RECORDING_SECONDS = 120;
// So long before its end the clock changes colour.
const ENDING_SECONDS = 30;
// How many blocks of 100 ms are handed over at a time.
const BLOCKS_AT_ONCE = 10;
let recordings = 0;
// `cardId` is the conversation whose machine hears it; `targets` all those it goes to, named as `names`.
// `room` is the room it is for, instead of a conversation, and `note` the board card. `made` is the conversation a new
// one had become before, `id` tells this recording from the next, `most` is how many seconds it may last, `calls` its
// calls so far, and `blocks` what is not handed over yet.
const recording = { active: false, id: 0, cardId: null, targets: [], names: "", note: null, room: null, made: null, most: RECORDING_SECONDS, calls: Promise.resolve(), stream: null, context: null, analyser: null, blocks: [], samples: 0, level: 0 };
// The Card, or the room, whose recording a machine is turning into text.
const dictation = { cardId: null, noteFor: null, room: null };

/**
 * Whether the Card's machine turns recordings into text, as its last conversation opened here said.
 * Where that is not known it tries, and the machine says so if it does not.
 */
function recordsVoiceMessages(card) {
  if (state.detail?.card.id === card.id && "voice_messages" in state.detail) return Boolean(state.detail.voice_messages);
  return card.machine_id in voiceOn ? voiceOn[card.machine_id] : true;
}

function transcribing() {
  return Boolean(dictation.cardId) && dictation.cardId === state.openCard;
}

function repaintComposer() {
  if (state.openCard && document.querySelector(".detail")) {
    hosts.composerKey = null;
    paintDetail();
  }
}

/** The project whose machine hears a recording: the note's, that of the member who hears for a room, or the conversation's. */
function hearingProject(cardId, note, room) {
  if (note) return note.project_id;
  if (room) return roomTranscriber(rooms.details[room])?.project_id;
  if (isFresh(cardId)) return cardId.slice(FRESH.length);
  return (state.detail?.card.id === cardId ? state.detail.card : state.cards.find((card) => card.id === cardId))?.project_id;
}

/** One call for the recording under way. Each waits for the one before, so the audio arrives in order. After one that failed none follows. */
function callRecording(command, args = {}) {
  const { id } = recording;
  const call = recording.calls.then(() => invoke(command, { id, ...args }));
  recording.calls = call;
  // What went wrong is said at the end, where its text is asked for.
  call.catch(() => {});
  return call;
}

/** Hands over what was recorded since the last time. */
function handOver() {
  if (!recording.blocks.length) return;
  const blocks = recording.blocks;
  recording.blocks = [];
  const pcm = new Int16Array(blocks.reduce((sum, block) => sum + block.length, 0));
  let at = 0;
  for (const block of blocks) { pcm.set(block, at); at += block.length; }
  callRecording("recording_add", { audio: toBase64(pcm.buffer) });
}

/** What was said in the recording, once the rest of it is handed over and heard. */
function recordedText() {
  handOver();
  const text = callRecording("recording_finish").then((said) => said.trim());
  // Whoever it is for waits for it a moment later.
  text.catch(() => {});
  return text;
}

async function startRecording(cardId, targets = [cardId], names = "", note = null, room = null) {
  if (recording.active || dictation.cardId || dictation.room) return;
  const id = ++recordings;
  const mine = () => recording.active && recording.id === id;
  Object.assign(recording, { active: true, id, cardId, targets, names, note, room, box: state.openCard ? cardId : TALK_BOX, made: madeFrom.get(cardId), most: RECORDING_SECONDS, calls: Promise.resolve(), blocks: [], samples: 0, level: 0 });
  callRecording("recording_start", { projectId: hearingProject(cardId, note, room) }).then((most) => { if (recording.id === id) recording.most = most; }, () => {});
  if (note) refreshTaskSheet();
  repaintComposer();
  repaintOrb();
  requestAnimationFrame(recordingFrame);
  try {
    const stream = await Promise.race([
      requestMicrophone(savedDevice("mic")),
      new Promise((_, reject) => setTimeout(() => reject(new Error("The microphone did not respond.")), 15000)),
    ]);
    if (!mine()) { stream.getTracks().forEach((track) => track.stop()); return; }
    recording.stream = stream;
    recording.context = new AudioContext({ sampleRate: 16000 });
    await recording.context.resume();
    await recording.context.audioWorklet.addModule("voice-capture.js");
    const node = new AudioWorkletNode(recording.context, "voice-capture", { numberOfInputs: 1, numberOfOutputs: 0 });
    node.port.onmessage = (event) => {
      if (!mine()) return;
      const block = new Int16Array(event.data);
      recording.blocks.push(block);
      recording.samples += block.length;
      if (recording.blocks.length >= BLOCKS_AT_ONCE) handOver();
      if (recording.samples >= recording.most * 16000) finishRecording();
    };
    const source = recording.context.createMediaStreamSource(recording.stream);
    recording.analyser = recording.context.createAnalyser();
    recording.analyser.fftSize = 1024;
    source.connect(recording.analyser);
    source.connect(node);
  } catch (error) {
    // Cancelled while the microphone was still starting.
    if (!mine()) return;
    cancelRecording();
    toast(microphoneMessage(error));
  }
}

function stopRecording() {
  currentOrb()?.label.removeAttribute("data-ending");
  recording.stream?.getTracks().forEach((track) => track.stop());
  recording.context?.close().catch(() => {});
  const forNote = Boolean(recording.note);
  Object.assign(recording, { active: false, stream: null, context: null, analyser: null, level: 0 });
  if (forNote) refreshTaskSheet();
  repaintComposer();
  repaintOrb();
  // What the agents said while the user talked plays now.
  nextLine();
}

function cancelRecording() {
  if (!recording.active) return;
  // At once, not after the calls before it: what they still bring is for a recording that is gone.
  invoke("recording_cancel", { id: recording.id }).catch(() => {});
  recording.blocks = [];
  recording.room = null;
  stopRecording();
}

/** How loud the recording is, from 0 to 1, for the orb. */
function recordingLevel() {
  return recording.active ? Math.min(1, Math.sqrt(rawLevel(recording.analyser)) * 1.5) : 0;
}

/** The conversation a recording began in, made now if it was a new one. Words typed since then may have made it already. */
function recordedIn(cardId, before) {
  const made = madeFrom.get(cardId);
  return startedCard(made && made !== before && !starting.has(cardId) ? made : cardId);
}

/** Ends a recording, and once its text is there sends that to each agent it was for. */
async function finishRecording() {
  if (!recording.active) return;
  const { cardId, targets, samples, note, room, made } = recording;
  let { box } = recording;
  const from = currentOrb()?.button;
  if (samples < 16000) {
    cancelRecording();
    toast("That recording is too short.");
    return;
  }
  const text = recordedText();
  recording.room = null;
  if (room) {
    // For a room: posted to the agents picked by now, or left in the room's box with Send and Cancel.
    stopRecording();
    await finishRoomRecording(room, text);
    return;
  }
  if (note) {
    // A note for a board card: added to the card, not sent to an agent.
    stopRecording();
    recording.note = null;
    await addSpokenNote(note, text);
    return;
  }
  dictation.cardId = cardId;
  stopRecording();
  try {
    const said = `${await text}\n\n${TRANSCRIBED_NOTE}`;
    // A new conversation is made only now, so a recording with nothing in it leaves none behind.
    const id = await recordedIn(cardId, made);
    dictation.cardId = null;
    // The words go out now. The next ones are for whoever is picked, so the orb names those again at once.
    repaintOrb();
    // The words go to the first conversation, now made, and to each other one it was for.
    const known = (target) => state.cards.find((card) => card.id === target) ?? { id: target, project_id: target.slice(FRESH.length), machine_id: null };
    const cards = [known(id), ...targets.filter((target) => target !== cardId).map(known)];
    // The pictures waiting in the box it was made at go along. Those that can't stay there: what was said still goes.
    if (box === cardId) box = id;
    const pictures = picturesRefused(box, cards) ? [] : takePictures(box);
    if (!(await sendToAll(cards, said, from, pictures))) putPicturesBack(box, pictures);
    repaintOrb();
    offerAnswersAloud();
  } catch (error) {
    dictation.cardId = null;
    repaintComposer();
    repaintOrb();
    showError(error);
  }
}

// ---- the screen stays on while the user talks ------------------------------------------
// On a phone the screen stays on while the user records, while the machine turns that into text, while an
// agent the user just spoke to is at its answer, and while an agent's line is made or played. Android lets
// go by itself when the App leaves the screen or the phone is locked.

// An answer is waited for until its agent was seen at work and then stopped, and a little after, so its
// line can start, or at most five minutes. Short gaps, as between a recording and its sending, keep it on.
const AWAIT_MOST = 5 * 60000;
const AWAIT_GRACE = 10000;
const AWAKE_LINGER = 4000;
// `waiting` maps each Card the user spoke to from here to when, the Card as the sending left it (`from`, its
// `updated_at`), whether it was seen at work, and when it stopped.
const awake = { on: false, wanted: 0, waiting: new Map() };

/** The user spoke to a conversation's agent from here, so the screen stays on for its answer. `card` is as the sending left it. */
function awaitAnswer(cardId, card) {
  awake.waiting.set(cardId, { since: Date.now(), from: card?.updated_at ?? 0, seen: IN_MOTION.includes(card?.stage), stopped: 0 });
  holdAwake();
}

function holdAwake() {
  if (!state.session?.mobile) return;
  const now = Date.now();
  for (const [id, wait] of awake.waiting) {
    const card = state.detail?.card.id === id ? state.detail.card : state.cards.find((candidate) => candidate.id === id);
    // Only a look at the Card from after the sending tells: one from before still shows it idle. A turn too short
    // to be seen at work has still changed the Card.
    if (card && card.updated_at >= wait.from) {
      if (IN_MOTION.includes(card.stage)) Object.assign(wait, { seen: true, stopped: 0 });
      else if ((wait.seen || card.updated_at > wait.from) && !wait.stopped) wait.stopped = now;
    }
    if (now - wait.since > AWAIT_MOST || (wait.stopped && now - wait.stopped > AWAIT_GRACE)) awake.waiting.delete(id);
  }
  const talking = recording.active || Boolean(dictation.cardId || dictation.room || dictation.noteFor) || speaking() || speech.queue.length > 0 || awake.waiting.size > 0;
  if (talking) awake.wanted = now;
  const on = talking || now - awake.wanted < AWAKE_LINGER;
  if (on === awake.on) return;
  awake.on = on;
  invoke("keep_awake", { on }).catch(() => {});
}

function recordingFrame() {
  if (!recording.active) return;
  requestAnimationFrame(recordingFrame);
  const seconds = Math.floor(recording.samples / 16000);
  const clock = currentOrb()?.label;
  const shown = `${Math.floor(seconds / 60)}:${String(seconds % 60).padStart(2, "0")}`;
  if (clock && clock.textContent !== shown) clock.textContent = shown;
  clock?.toggleAttribute("data-ending", recording.most - seconds <= ENDING_SECONDS);
}

// ---- answers aloud ---------------------------------------------------------------
// What an agent says aloud is said on its machine, with the voice model kept loaded there. The App cuts a line into parts, at the ends of its sentences and, where one is
// long or opens the line, at a break inside it. It asks for one part at a time and plays each while it
// asks for the next, so the first words come soon.
// Every agent's lines wait in one queue and play one at a time, in the order they arrived, wherever
// the user is in the App. A line from another agent than the last starts with that agent's name.
// Answers aloud is switched on and off on this device; a machine that does not speak leaves its lines as text.

// Agents muted one by one, on this device, from each project's card on Home. A muted agent is not heard,
// the name said before its lines included, and what it says stays as text. The other agents, the notice
// sound and a voice tried in a project's sheet still play.
const MUTED_STORE = "unimatrix.muted-projects";
// Everything muted, on this device, from the button beside the usage rings: every agent, the names said before their
// lines, the announcer and the notice sound. Only a voice tried in a project's sheet still plays. Each agent's own
// switch stays as it is.
const MUTE_ALL_STORE = "unimatrix.mute-everything";
// `said` is the line playing, `last` the one before, for Again, and `lastOf` each project's last, for its card's Replay.
const speech = { context: null, analyser: null, next: 0, sources: new Set(), lines: 0, queue: [], said: null, last: null, lastOf: {}, speaker: null, turn: 0, mutedProjects: savedMutes(), mutedAll: savedMuteAll() };
// A line can be played again for two minutes after it was heard.
const REPLAY_MS = 120000;

function savedMutes() {
  try {
    // One switch muted every agent before each card had its own; it is let go.
    localStorage.removeItem("unimatrix.agents-muted");
    const saved = JSON.parse(localStorage.getItem(MUTED_STORE) ?? "[]");
    return new Set(Array.isArray(saved) ? saved.filter((id) => typeof id === "string") : []);
  } catch {
    return new Set();
  }
}

function savedMuteAll() {
  try { return localStorage.getItem(MUTE_ALL_STORE) === "on"; } catch { return false; }
}

/** Whether the whole App is muted on this device. */
function allMuted() {
  return speech.mutedAll;
}

/** Whether an agent is not heard on this device: everything is muted, or the agent is. */
function isMuted(projectId, cardId = null) {
  return allMuted() || agentMuted(projectId, cardId);
}

/** Whether an agent's own switch is on mute, whatever is muted with everything: its whole project's, or its conversation's. */
function agentMuted(projectId, cardId = null) {
  return (Boolean(projectId) && speech.mutedProjects.has(projectId)) || (Boolean(cardId) && speech.mutedProjects.has(cardId));
}

/**
 * Mutes a project's agents, or one agent by its conversation's id, or lets them be heard again. Muting stops its line
 * playing and drops its lines waiting, at once.
 */
function muteProject(key, muted) {
  if (!key) return;
  if (muted) speech.mutedProjects.add(key); else speech.mutedProjects.delete(key);
  try { localStorage.setItem(MUTED_STORE, JSON.stringify([...speech.mutedProjects])); } catch { /* for this run of the App */ }
  if (muted) {
    const theirs = (line) => !line.sample && (line.projectId === key || line.cardId === key);
    const kept = speech.queue.filter((line) => !theirs(line));
    speech.queue.splice(0, speech.queue.length, ...kept);
    if (speech.said && theirs(speech.said)) { skipLine(); return; }
  }
  repaintOrb();
}

/** Mutes the whole App, or lets it be heard again. Muting stops what is playing and drops the lines waiting, at once. */
function muteAll(muted) {
  speech.mutedAll = muted;
  try { localStorage.setItem(MUTE_ALL_STORE, muted ? "on" : "off"); } catch { /* for this run of the App */ }
  if (muted) { stopNotes(); stopSpeaking(); return; }
  // This press lets the page play what comes next, as the first one on the orb does.
  audioContext();
  repaintOrb();
}
// Lines already queued or let go, by conversation, time and words, so each is spoken once.
const heardLines = new Set();
const openedAt = Date.now() / 1000;
// A line said before the App was opened, or waiting longer than this, stays as text.
const STALE_LINE_SECONDS = 60;

/** Queues what a conversation's agent has said aloud and not been heard yet. */
function hearSaid(detail) {
  const card = detail?.card;
  // A conversation shown from what was last seen, before its machine answers, says nothing new.
  if (!card || isFresh(card.id) || detail.shown) return;
  speaksOn[card.machine_id] = Boolean(detail.voice_speaks);
  for (const message of detail.messages ?? []) {
    // The machine's clock says when it was said. A few seconds either way are allowed for. The lines from before the App was
    // opened are never spoken, and a long conversation has many, so they are passed over first.
    if (message.role !== "said" || message.created_at < openedAt - 10) continue;
    const key = `${card.id}\n${message.created_at}\n${message.text}`;
    if (heardLines.has(key)) continue;
    heardLines.add(key);
    // Said while its agent is muted, it stays as text, even if the agent is heard again before its turn would have come.
    if (!detail.voice_speaks || isMuted(card.project_id, card.id)) continue;
    if (Date.now() / 1000 - message.created_at > STALE_LINE_SECONDS + 30) continue;
    // Named as its tile is, so two agents of one project are told apart by ear.
    speech.queue.push({ cardId: card.id, projectId: card.project_id, name: agentLabel(card, true), text: message.text, lang: message.lang || null, queuedAt: Date.now() });
  }
  nextLine();
}

/** Plays the next line waiting, unless one is playing or the user is talking. */
function nextLine() {
  if (!state.voice?.ready) { speech.queue.length = 0; return; }
  if (speaking() || recording.active) return;
  while (speech.queue.length) {
    const line = speech.queue.shift();
    if (Date.now() - line.queuedAt > STALE_LINE_SECONDS * 1000) continue;
    // Its agent muted, it was heard as text and is let go, so it does not play once that agent is heard again.
    if (!line.sample && isMuted(line.projectId, line.cardId)) continue;
    // A line the announcer says names its agent itself.
    const named = line.voice !== "announcer" && line.name !== speech.speaker;
    Object.assign(speech, { said: line, last: { ...line, heardAt: Date.now() }, speaker: line.name });
    // A voice tried in its sheet is not the project's line.
    if (!line.sample) speech.lastOf[line.projectId] = speech.last;
    // A new speaker is named first, in the announcer's voice, then the line follows in the agent's.
    const name = named ? playName(line.name, line.projectId) : null;
    speakLine(line.text, line.voice ?? voiceOf(line.projectId), line.projectId, name, line.lang ?? null);
    return;
  }
  speech.said = null;
  repaintOrb();
}

/** Ends the line playing. The next one plays, unless the user has started talking. */
function skipLine() {
  hush();
  speech.said = null;
  nextLine();
  repaintOrb();
}

/** The line Again or a card's Replay would play now, if any: the last of any agent, or of one project. */
function replayable(projectId = null) {
  const line = projectId ? speech.lastOf[projectId] : speech.last;
  if (!line || isMuted(line.projectId, line.cardId) || speaking() || recording.active || Date.now() - line.heardAt > REPLAY_MS) return null;
  return line;
}

/** Plays the last line again, with its agent's name: the last of any agent, or of one project. A muted agent's is not offered. */
function againLine(projectId = null) {
  const line = projectId ? speech.lastOf[projectId] : speech.last;
  if (line && !isMuted(line.projectId, line.cardId)) playAgain(line);
}

/** Plays a line that was said before, now, with its agent's name first. */
function playAgain(line) {
  audioContext();
  speech.queue.unshift({ ...line, queuedAt: Date.now() });
  speech.speaker = null;
  if (speaking()) skipLine(); else nextLine();
}

/** Stops the sound, and the line being made. What waits stays. */
function hush() {
  speech.sources.forEach((source) => { try { source.stop(); } catch {} });
  speech.sources.clear();
  Object.assign(speech, { next: 0, lines: 0, turn: speech.turn + 1 });
}

/** The page's sound, made on the first press, since a webview may only play after one. */
function audioContext() {
  if (!speech.context) {
    speech.context = new AudioContext();
    speech.analyser = speech.context.createAnalyser();
    speech.analyser.fftSize = 1024;
    speech.analyser.connect(speech.context.destination);
    const speaker = savedDevice("speaker");
    if (speaker && speech.context.setSinkId) speech.context.setSinkId(speaker).catch(() => {});
  }
  speech.context.resume().catch(() => {});
  return speech.context;
}

// ---- the notice sound ---------------------------------------------------------------
// A short, soft chime when an agent asks something of the user: a Brief, a Confirm, a Question or a
// Secret, and when board work could not finish or stopped with a card still open. A softer falling
// pair when a board task is done. Two sine notes made here, so there is no file to ship. Switched off
// in Settings, on this device, and quiet while everything is muted. A webview plays sound only after a first press, so
// before that it stays quiet.

const NOTICE_STORE = "unimatrix.notice";
// Its notes playing, or about to.
const noticeTones = new Set();

function noticeOn() {
  try { return localStorage.getItem(NOTICE_STORE) !== "off"; } catch { return true; }
}

function setNotice(on) {
  try { localStorage.setItem(NOTICE_STORE, on ? "on" : "off"); } catch { /* on until the App closes */ }
}

/** Two sine notes, each `[after, pitch]`, as loud as `peak` and fading over `length` seconds. */
function playNotes(notes, peak, length) {
  if (!noticeOn() || allMuted()) return;
  let context;
  try { context = audioContext(); } catch { return; }
  const start = context.currentTime + 0.02;
  for (const [after, pitch] of notes) {
    const tone = context.createOscillator();
    const gain = context.createGain();
    tone.type = "sine";
    tone.frequency.value = pitch;
    gain.gain.setValueAtTime(0, start + after);
    gain.gain.linearRampToValueAtTime(peak, start + after + 0.015);
    gain.gain.exponentialRampToValueAtTime(0.0001, start + after + length);
    tone.connect(gain).connect(context.destination);
    tone.start(start + after);
    tone.stop(start + after + length + 0.05);
    noticeTones.add(tone);
    tone.onended = () => noticeTones.delete(tone);
  }
}

function stopNotes() {
  for (const tone of noticeTones) { try { tone.stop(); } catch {} }
  noticeTones.clear();
}

/** A rising pair: an agent asks something of the user, or its board work stopped short. */
function playNotice() {
  playNotes([[0, 880], [0.13, 1318.5]], 0.12, 0.35);
}

/** A softer falling pair: a board task is done. */
function playDone() {
  playNotes([[0, 1046.5], [0.16, 784]], 0.08, 0.55);
}

// ---- names in the announcer's voice ---------------------------------------------------
// Each project's name is made once in a voice of its own, on its machine, kept here, and played at
// once whenever its agent speaks after another, so who is talking is heard apart from what is said. A
// machine without the announcer's voice says names in the default one.

// By name: `{ rate, pcms }` once made, or the promise of it while it is being made.
const nameClips = new Map();

/** A name or one part of a line, said on a project's machine: `{ rate, pcm, voice }`, or null when it could not be. */
function sayOne(projectId, text, voice, lang = null) {
  return invoke("voice_speak", { projectId, text, voice: voice === "default" ? null : voice, lang: lang || null }).catch(() => null);
}

/**
 * A name's clip, made once in the announcer's voice. One made in the default voice, before the
 * announcer's has arrived, plays but is not kept, nor is one cut short by Skip or Stop.
 */
function nameClip(name, projectId) {
  const known = nameClips.get(name);
  if (known) return known instanceof Promise ? known : Promise.resolve(known);
  const turn = speech.turn;
  const made = sayOne(projectId, `${name}.`, "announcer", "en").then((spoken) => {
    const clip = spoken?.pcm && turn === speech.turn ? { rate: spoken.rate, pcms: [spoken.pcm] } : null;
    if (clip && spoken.voice === "announcer") nameClips.set(name, clip); else nameClips.delete(name);
    return clip;
  });
  nameClips.set(name, made);
  return made;
}

/** Plays a speaker's name before its line. Resolves once its audio is scheduled, or there is none. */
async function playName(name, projectId) {
  const context = audioContext();
  const turn = speech.turn;
  speech.lines += 1;
  try {
    const clip = await nameClip(name, projectId);
    if (clip && turn === speech.turn) clip.pcms.forEach((pcm) => playPcm(context, pcm, clip.rate));
  } finally {
    if (turn === speech.turn) speech.lines = Math.max(0, speech.lines - 1);
  }
}

// Names are being fetched ahead, so a second call leaves it to the first.
let preparingNames = false;

/**
 * Fetches the name of every project on a machine that speaks ahead of time, one after another, while
 * nothing is said or waiting: an agent's line always goes first. The machines keep the names, said
 * once at their start, so this only copies them here.
 */
async function prepareNames() {
  if (!state.voice?.ready || preparingNames) return;
  preparingNames = true;
  try {
    for (const project of state.projects) {
      if (!speaksOn[project.machine_id] || nameClips.has(project.name)) continue;
      while (speaking() || speech.queue.length) await new Promise((resolve) => setTimeout(resolve, 300));
      if (!state.voice?.ready) return;
      if (!nameClips.has(project.name)) await nameClip(project.name, project.id);
    }
  } finally {
    preparingNames = false;
  }
}

/** An agent's line is being made or played. */
function speaking() {
  return speech.sources.size > 0 || speech.lines > 0;
}

/** How loud the agent's voice is, from 0 to 1, for the orb. */
function speechLevel() {
  return speech.analyser && speech.sources.size ? Math.min(1, Math.sqrt(rawLevel(speech.analyser)) * 1.6) : 0;
}

// The most characters in a line's first part, its second, and those after. The first is short so it is heard soon,
// the second short enough to be made while the first plays.
const PART_MOST = [60, 90, 200];
// A shorter piece of a sentence saves no time and loses the voice's melody.
const PART_LEAST = 20;
// A stop after these ends no sentence: titles, single letters, and letters with stops between them, as in "z.B.".
const TITLES = /(?:^|[\s("“«„])(?:Dr|Dra|Mr|Mrs|Ms|Prof|St|Sr|Sra|Srta|Jr|Hr|Mme|Mlle|vs|ca|bzw|approx|\p{L}|(?:\p{L}{1,2}\.)+\p{L}{1,2})\.$/u;
// Nor after these when a number follows. "No." alone is a sentence.
const BEFORE_NUMBER = /(?:^|[\s("“«„])(?:No|Nr|Art|Abs|Kap|Abb|[Ff]ig|[Vv]ol|pp|pág|núm|Jan|Feb|Mar|Apr|Jun|Jul|Aug|Sept?|Oct|Nov|Dec)\.$/u;
// Short quotes and brackets stay whole.
const HELD_TOGETHER = /"[^"]{1,80}"|“[^”]{1,80}”|«[^»]{1,80}»|„[^“”]{1,80}[“”]|\([^)]{1,80}\)/g;

/** Where a line may be cut: `{ end, kind }`, 3 after a sentence, 2 after a dash, semicolon or colon, 1 after a comma. In doubt it is not cut. */
function breaksIn(text, lang) {
  const held = [...text.matchAll(HELD_TOGETHER)].map((found) => [found.index, found.index + found[0].length]);
  const breaks = [];
  let sentence = 0;
  for (const found of text.matchAll(/[.!?…]+["'”’»)\]]*(?= )|[;:,](?= )| ?—(?=.)| –(?= )/g)) {
    const end = found.index + found[0].length, mark = found[0].trim()[0];
    const before = text.slice(0, found.index), after = text.slice(end).trimStart();
    if (held.some(([from, to]) => found.index > from && end < to)) continue;
    if (".!?…".includes(mark)) {
      const word = `${before}.`;
      if (/^\p{Ll}/u.test(after)) continue;
      if (found[0] === "." && (TITLES.test(word) || (/^\d/.test(after) && BEFORE_NUMBER.test(word))
        || /^\d{1,3}$/.test(before.slice(sentence).trim()) || (lang === "de" && /(?:^|\s)\d{1,2}$/.test(before)))) continue;
      breaks.push({ end, kind: 3 });
      sentence = end;
    } else if (mark === ",") breaks.push({ end, kind: 1 });
    else if (!("—–".includes(mark) && /\d$/.test(before) && /^\d/.test(after))) breaks.push({ end, kind: 2 });
  }
  return breaks;
}

/** A part with its dashes as commas: the voice skips a dash, and reads words before one as a finished sentence. */
const dashesSaid = (part) => part.replace(/ ?(?:—|–(?= |$)) ?/g, (dash, at) => {
  const before = part[at - 1] ?? "", after = part[at + dash.length] ?? "";
  if (/\d/.test(before) && /\d/.test(after)) return dash;
  return /[\p{L}\p{N}"”»)\]]/u.test(before) ? ", " : " ";
}).trim();

/** A line in the parts it is said in, so the first is heard soon and each next one is made while the one before plays. */
function partsOf(given, lang = null) {
  const text = given.replace(/\s+/g, " ").trim();
  const breaks = breaksIn(text, lang);
  const parts = [];
  for (let from = 0; from < text.length;) {
    const nth = parts.length;
    const most = nth === 1 ? Math.min(PART_MOST[1], Math.max(45, parts[0].length * 2)) : PART_MOST[Math.min(nth, 2)];
    const ahead = breaks.filter((one) => one.end > from);
    // Up to the end of the sentence. A later one of a word or two takes the next with it.
    let cut = ahead.find((one) => one.kind === 3 && (nth === 0 || one.end - from >= 16))?.end ?? text.length;
    // A first part ends at a dash, semicolon or colon if there is one. Any part too long is cut there, then at a comma outside a list.
    for (const kind of [2, 1]) {
      if (cut - from <= most && (nth > 0 || kind === 1)) continue;
      const fits = ahead.filter((one, index) => one.kind === kind && one.end - from >= PART_LEAST && cut - one.end >= PART_LEAST
        && (kind === 2 || (one.end - (ahead[index - 1]?.end ?? from) >= 15 && (ahead[index + 1]?.end ?? text.length) - one.end >= 15)));
      const pick = nth === 0 ? fits[0] : fits.filter((one) => one.end - from <= most).pop() ?? fits[0];
      if (pick) cut = pick.end;
    }
    parts.push(dashesSaid(text.slice(from, cut)));
    from = cut;
  }
  // A machine says no more than 600 characters at once.
  return parts.filter(Boolean).flatMap((part) => part.match(/.{1,500}(?:\s|$)/g)?.map((piece) => piece.trim()) ?? [part]);
}

/**
 * Speaks one line in its agent's voice, part by part, each asked for as soon as the one before has
 * come. `before` is the speaker's name, which is scheduled first. When the line has been made and
 * played, the next one waiting follows, at once if there was nothing in it to say.
 */
async function speakLine(text, voiceName = "default", projectId = null, before = null, lang = null) {
  if (!state.voice?.ready || !projectId) return;
  const context = audioContext();
  speech.lines += 1;
  // A line stopped by Skip may still have a part on its way. That is not the next line's.
  const turn = speech.turn;
  repaintOrb();
  const parts = partsOf(text, lang);
  let coming = parts.length ? sayOne(projectId, parts[0], voiceName, lang) : null;
  if (before) await before;
  for (let index = 0; index < parts.length && turn === speech.turn; index++) {
    const spoken = await coming;
    if (turn !== speech.turn) break;
    if (index + 1 < parts.length) coming = sayOne(projectId, parts[index + 1], voiceName, lang);
    if (spoken?.pcm) playPcm(context, spoken.pcm, spoken.rate);
  }
  if (turn !== speech.turn) return;
  speech.lines = Math.max(0, speech.lines - 1);
  repaintOrb();
  nextLine();
}

// ---- a voice for each agent -------------------------------------------------------------
// Each project's agent speaks in a voice of its own, from any custom voice imported on its machine
// (while that machine speaks with NeuTTS) or the eight built-in voices. One is picked from the
// project's id, the next free one if another project has it, so it is the same on every device
// without being kept anywhere, and can be changed in the project's sheet, on this device.

const VOICES = [["default", "Default"], ["miles", "Miles"], ["hugh", "Hugh"], ["edwin", "Edwin"], ["maeve", "Maeve"], ["bryony", "Bryony"], ["delia", "Delia"], ["pippa", "Pippa"]];
const BUILTIN_VOICES = VOICES.map(([id, label]) => ({ id, label }));
const VOICE_CHOICES = "unimatrix.voices";

let voicesReadAt = 0;
let voicesAgain = false;
async function loadVoices(force = false) {
  if (state.loadingVoices) {
    if (force) voicesAgain = true;
    return;
  }
  if (!force && state.voices && Date.now() - voicesReadAt < 60000) return;
  state.loadingVoices = true;
  try {
    do {
      voicesAgain = false;
      try {
        const listed = await api("GET", "/v1/voices");
        state.voices = Array.isArray(listed) ? listed : [];
      } catch {
        if (!state.voices) state.voices = [];
      }
      voicesReadAt = Date.now();
    } while (voicesAgain);
  } finally {
    state.loadingVoices = false;
  }
  refreshVoicePicker();
}

/** The voices a project on `machineId` can pick: its machine's own voices first (unless resting on Phonon), then the built-in ones. */
function voicesFor(machineId) {
  const seen = new Set(VOICES.map(([id]) => id));
  const own = (state.voices ?? [])
    .filter((entry) => entry && entry.custom === true && !entry.resting
      && Boolean(machineId) && entry.machine_id === machineId
      && typeof entry.id === "string" && entry.id && !seen.has(entry.id) && seen.add(entry.id))
    .map((entry) => ({ id: entry.id, label: entry.label || entry.id }));
  return [...own, ...BUILTIN_VOICES];
}

function chosenVoices() {
  try { return JSON.parse(localStorage.getItem(VOICE_CHOICES) || "{}") ?? {}; } catch { return {}; }
}

function voiceHash(text) {
  let hash = 2166136261;
  for (const character of String(text ?? "")) hash = Math.imul(hash ^ character.charCodeAt(0), 16777619) >>> 0;
  return hash;
}

/** The deterministic built-in voice assigned to a project from its id. */
function defaultVoiceOf(projectId) {
  // The projects take their voices in the order of their ids, each the next free one from its own.
  const ids = [...new Set(state.projects.map((project) => project.id))].sort();
  if (!ids.includes(projectId)) return VOICES[voiceHash(projectId) % VOICES.length][0];
  const taken = new Set();
  for (const id of ids) {
    if (taken.size === VOICES.length) taken.clear();
    let at = voiceHash(id) % VOICES.length;
    while (taken.has(at)) at = (at + 1) % VOICES.length;
    taken.add(at);
    if (id === projectId) return VOICES[at][0];
  }
  return VOICES[0][0];
}

/**
 * The voice a project's agent speaks in: the one chosen here if built-in or currently offered on its machine,
 * else its deterministic built-in voice. A stored custom voice is kept across startup (until `/v1/voices` loads)
 * and across Phonon fallback (when it rests) without overwriting what was saved.
 */
function voiceOf(projectId) {
  const chosen = chosenVoices()[projectId];
  if (VOICES.some(([id]) => id === chosen)) return chosen;
  if (typeof chosen === "string" && chosen.startsWith("custom-")) {
    if (!state.voices) return chosen;
    const project = state.projects.find((known) => known.id === projectId);
    if (voicesFor(project?.machine_id).some((entry) => entry.id === chosen)) return chosen;
  }
  return defaultVoiceOf(projectId);
}

function chooseVoice(projectId, voiceName) {
  const chosen = chosenVoices();
  chosen[projectId] = voiceName;
  try { localStorage.setItem(VOICE_CHOICES, JSON.stringify(chosen)); } catch { /* for this run of the App */ }
  const project = state.projects.find((known) => known.id === projectId);
  // Its picker, in the project's sheet, names the new voice at once.
  const shown = document.getElementById(`voice-${projectId}`);
  if (shown && project) shown.replaceWith(voicePicker(project));
  sampleVoice(project);
}

function voicePicker(project) {
  const choices = voicesFor(project.machine_id);
  const current = voiceOf(project.id);
  const shown = choices.some((choice) => choice.id === current) ? current : defaultVoiceOf(project.id);
  const button = choicePicker(`voice-${project.id}`, choices, shown, (chosen) => chooseVoice(project.id, chosen), "Voice");
  button.dataset.voices = JSON.stringify([shown, choices]);
  return button;
}

function refreshVoicePicker(project = null) {
  if (document.querySelector(".menu")) return;
  const target = project ?? (typeof factsShown !== "undefined" && factsShown && state.projects.find((known) => known.id === factsShown.project));
  if (!target) return;
  const shown = document.getElementById(`voice-${target.id}`);
  if (!shown) return;
  const next = voicePicker(target);
  if (next.dataset.voices !== shown.dataset.voices) shown.replaceWith(next);
}

/** In a project's sheet, beside its Voice switch: the voice its agent speaks in, on this device, and Play to hear it. Only while answers can be heard. */
function voicePick(project) {
  if (!state.voice?.ready) return null;
  return [voicePicker(project),
    h("button", { class: "btn", id: "card-voice-play", "data-action": "sample-voice", "data-project": project.name, onClick: () => sampleVoice(project) }, "Play")];
}

/** Says a line in a project's voice, with its name first as an agent's would be, over whatever plays. */
function sampleVoice(project) {
  if (!project || !state.voice?.ready) return;
  hush();
  speech.queue.length = 0;
  speech.speaker = null;
  speech.queue.push({ cardId: null, projectId: project.id, name: project.name, text: "This is how I sound.", lang: "en", queuedAt: Date.now(), sample: true });
  audioContext();
  nextLine();
}

function playPcm(context, data, rate) {
  const bytes = Uint8Array.from(atob(data), (character) => character.charCodeAt(0));
  const samples = new Int16Array(bytes.buffer, 0, bytes.length >> 1);
  if (!samples.length) return;
  const buffer = context.createBuffer(1, samples.length, rate);
  const channel = buffer.getChannelData(0);
  for (let index = 0; index < samples.length; index++) channel[index] = samples[index] / 32768;
  const source = context.createBufferSource();
  source.buffer = buffer;
  source.connect(speech.analyser);
  const at = Math.max(context.currentTime + 0.04, speech.next);
  source.start(at);
  speech.next = at + buffer.duration;
  speech.sources.add(source);
  source.onended = () => { speech.sources.delete(source); repaintOrb(); nextLine(); };
  repaintOrb();
}

/** Stops what is being said, and what waits to be said, such as on signing out. */
function stopSpeaking() {
  speech.queue.length = 0;
  speech.said = null;
  if (speaking()) hush();
  repaintOrb();
}

// Answers aloud, on this device. The lines are said on the agents' machines, so nothing downloads here.
const ANSWERS_STORE = "unimatrix.answers-aloud";
let voiceMoveChecked = false;

function answersAloudOn() {
  try { return localStorage.getItem(ANSWERS_STORE) === "on"; } catch { return false; }
}

async function loadVoice() {
  // Once, after the update that moved the voice to the machines: an App that had its own keeps Answers aloud on.
  if (!voiceMoveChecked) {
    voiceMoveChecked = true;
    try { if (await invoke("voice_moved")) localStorage.setItem(ANSWERS_STORE, "on"); } catch { /* as it was */ }
  }
  state.voice = { ready: answersAloudOn() };
}

/** Answers aloud on or off. Off stops what is being said. */
function switchVoice(on) {
  try { localStorage.setItem(ANSWERS_STORE, on ? "on" : "off"); } catch { /* for this run of the App */ }
  state.voice = { ready: on };
  if (on) { audioContext(); prepareNames(); } else stopSpeaking();
  paint();
}

/** Once, after the first recording to a machine that speaks: answers can be heard as well as read. */
function offerAnswersAloud() {
  const asked = "unimatrix.answers-aloud-offered";
  try {
    if (state.voice?.ready || allMuted() || !state.detail?.voice_speaks || localStorage.getItem(asked)) return;
    localStorage.setItem(asked, "1");
  } catch { return; }
  openSheet("Hear the answers?",
    h("div", { class: "sheet-actions" },
      h("button", { class: "btn", id: "answers-aloud-later", onClick: closeSheet }, "Not now"),
      h("button", { class: "btn primary", id: "answers-aloud-download", onClick: () => { closeSheet(); switchVoice(true); } }, "Turn on")));
}

function answersAloudRows() {
  return [
    settingRow("Answers aloud", toggle({
      id: "answers-aloud", on: Boolean(state.voice?.ready), label: "Answers aloud",
      tip: "Agents' spoken lines play here, said on their machines",
      change: (on) => switchVoice(on),
    })),
    settingRow("Notice sound", toggle({
      id: "notice-sound", on: noticeOn(), label: "Notice sound",
      tip: "A short chime here when an agent asks you something",
      change: (on) => { setNotice(on); if (on) playNotice(); paintMain(false); },
    })),
  ];
}

// ---- settings -------------------------------------------------------------------

function stopMeter() {
  const meter = voice.meter;
  if (!meter) return;
  voice.meter = null;
  meter.stream?.getTracks().forEach((track) => track.stop());
  meter.context?.close().catch(() => {});
  paintMeterButton();
}

function paintMeterButton() {
  const button = document.getElementById("mic-test");
  if (button) button.textContent = voice.meter ? "Stop" : "Test";
  document.querySelectorAll("#mic-meter i").forEach((bar) => bar.classList.remove("on"));
}

function meterFrame(meter) {
  if (voice.meter !== meter) return;
  requestAnimationFrame(() => meterFrame(meter));
  const level = Math.min(1, Math.sqrt(rawLevel(meter.analyser)) * 1.8);
  meter.level = Math.max(level, meter.level * 0.9);
  const lit = Math.round(meter.level * METER_DOTS);
  if (lit === meter.lit) return;
  meter.lit = lit;
  document.querySelectorAll("#mic-meter i").forEach((bar, index) => bar.classList.toggle("on", index < lit));
}

/** Listens to the microphone only after Test is pressed, so opening Settings never asks for it. */
async function startMeter() {
  if (voice.meter || recording.active) return;
  const meter = { lit: -1, level: 0 };
  voice.meter = meter;
  voice.micError = "";
  paintMeterButton();
  try {
    meter.stream = await requestMicrophone(savedDevice("mic"));
    if (voice.meter !== meter) { meter.stream.getTracks().forEach((track) => track.stop()); return; }
    meter.context = new AudioContext();
    await meter.context.resume();
    meter.analyser = meter.context.createAnalyser();
    meter.analyser.fftSize = 1024;
    meter.context.createMediaStreamSource(meter.stream).connect(meter.analyser);
    meterFrame(meter);
    await loadDevices();
  } catch (error) {
    if (voice.meter !== meter) return;
    voice.meter = null;
    // It changes what the user can do here, so it stays on screen beside the microphone.
    voice.micError = microphoneMessage(error);
    paintMain(false);
  }
}

async function testSpeaker() {
  const context = new AudioContext();
  const speaker = savedDevice("speaker");
  if (speaker && context.setSinkId) await context.setSinkId(speaker).catch(() => {});
  await context.resume();
  const start = context.currentTime + 0.02;
  [[660, 0], [880, 0.14]].forEach(([frequency, offset]) => {
    const tone = context.createOscillator();
    const gain = context.createGain();
    tone.frequency.value = frequency;
    gain.gain.setValueAtTime(0, start + offset);
    gain.gain.linearRampToValueAtTime(0.16, start + offset + 0.02);
    gain.gain.exponentialRampToValueAtTime(0.0001, start + offset + 0.26);
    tone.connect(gain).connect(context.destination);
    tone.start(start + offset);
    tone.stop(start + offset + 0.28);
  });
  setTimeout(() => context.close().catch(() => {}), 700);
}

/**
 * A program's version, in its own column. The programs share their formats, so one on
 * another release than this App is marked.
 */
function versionCell(version, attributes = {}) {
  const mine = state.session?.version || "";
  const differs = Boolean(version && mine) && releaseOf(version) !== releaseOf(mine);
  return h("span", {
    class: `setting-value version selectable ${differs ? "differs" : ""}`, "data-version": version || "", ...attributes,
    "data-tip": differs ? `Another release than this App's ${releaseOf(mine)}. Update them together.` : version ? null : "Too old to say its version",
  }, version || "Unknown");
}

/** The machines this App paired with: whether each answers, the version of its Bridge Service, and pairing another. */
function machinesGroup() {
  return h("div", { class: "group", id: "machine-settings" },
    h("div", { class: "setting-row pairing" }, pairingControls()),
    state.machines.map((machine) => {
      const projects = state.projects.filter((p) => p.machine_id === machine.id);
      return namedRow(machine.name, { "data-machine": machine.name, "data-version": machine.version || "", "data-tip": projects.map((p) => p.name).join(", ") || null },
        unpaired(machine.id)
          ? h("span", { class: "state waiting", "data-tip": "It no longer trusts this App. Type the code above into its Bridge Service to pair again." }, "Not paired with this App")
          // Online as the sidebar says it, with the same badge. Off, the offline dot and when it was last seen.
          : machine.online ? h("span", { class: "state-badge online", "data-state": "online", "aria-label": "Online" }, "Online")
          : h("span", { class: "state muted", "data-state": "offline" }, h("span", { class: "dot offline" }), machine.last_seen ? `Last seen ${ago(machine.last_seen)}` : "Offline"),
        versionCell(machine.version),
        h("button", { class: "link-btn remove", "aria-label": `Remove ${machine.name}`, "data-tip": "This App and this machine stop reaching each other", onClick: () => confirmRemoveMachine(machine) }, "Remove"));
    }));
}

// ---- models ---------------------------------------------------------------------
// Each machine says which models its Claude Code, Codex and Gemini offer, Haiku and its
// class left out. The choice is kept in this App and signed with every message, so a
// machine never runs a model the user did not pick. Claude Code runs on Opus until
// another is picked, and the others on their own default.

const DEFAULT_MODEL = { claude: "opus" };

let modelsReadAt = 0;
async function loadModels(force = false) {
  if (state.loadingModels || (!force && state.models && Date.now() - modelsReadAt < 60000)) return;
  state.loadingModels = true;
  try {
    state.models = await api("GET", "/v1/models");
  } catch {
    state.models = [];
  } finally {
    modelsReadAt = Date.now();
    state.loadingModels = false;
  }
  if (state.view === "settings" && !state.openCard) paint();
  if (typeof refreshTaskSheet === "function") refreshTaskSheet();
  refreshCardFacts();
}

/** The models offered for one agent program, once each across the machines (or on one machine when `machineId` is given). */
function modelsFor(harness, machineId = null) {
  const seen = new Set();
  return (state.models ?? [])
    .filter((model) => model.harness === harness
      && (!machineId || !model.machine_id || model.machine_id === machineId)
      && !seen.has(model.id) && seen.add(model.id))
    .map((model) => ({
      id: model.id, label: model.name || model.id, description: model.description, default: model.default,
      efforts: Array.isArray(model.efforts) ? model.efforts : [], default_effort: model.default_effort ?? null,
      bridge_default: Boolean(model.bridge_default),
    }));
}

/**
 * Supported reasoning efforts for a harness and optional chosen model. With no model chosen, those of the model that
 * will run: the machine's own default when a machine is named, else the agent program's. Empty when the model or
 * CLI doesn't report effort levels.
 */
function effortsFor(harness, modelId = "", machineId = null) {
  const offered = modelsFor(harness, machineId);
  const picked = (modelId && offered.find((model) => model.id === modelId))
    || (machineId && offered.find((model) => model.bridge_default))
    || offered.find((model) => model.default)
    || offered[0];
  return picked?.efforts?.length ? picked.efforts : [];
}

function chosenModel(harness, machine) {
  const local = state.models?.find((m) => m.harness === harness && m.machine_id === machine && m.bridge_default);
  return state.session?.models?.[harness] ?? local?.id ?? DEFAULT_MODEL[harness] ?? modelsFor(harness).find((model) => model.default)?.id ?? null;
}

/**
 * The reasoning a machine's agent runs `model` with: the one picked in this App, else the machine's own default,
 * which the machine leaves out for a model that does not offer it. None is the agent program's own.
 */
function chosenEffort(harness, machine, model = chosenModel(harness, machine)) {
  const picked = state.session?.efforts?.[harness];
  if (picked) return picked;
  const there = (state.models ?? []).filter((known) => known.harness === harness && (!known.machine_id || known.machine_id === machine));
  const local = there.find((known) => known.bridge_effort)?.bridge_effort ?? null;
  const runs = there.find((known) => known.id === model);
  return local && runs && !(runs.efforts ?? []).includes(local) ? null : local;
}

async function chooseModel(harness, model) {
  try {
    await invoke("set_model", { harness, model });
    const currentEffort = state.session?.efforts?.[harness] ?? "";
    if (currentEffort && !effortsFor(harness, model).includes(currentEffort)) {
      await invoke("set_effort", { harness, effort: "" });
    }
    state.session = await invoke("session_info");
    paintMain(false);
  } catch (error) { toast(error); }
}

async function chooseEffort(harness, effort) {
  try {
    await invoke("set_effort", { harness, effort });
    state.session = await invoke("session_info");
    paintMain(false);
  } catch (error) { toast(error); }
}

function effortChoices(efforts, fallback = "Default reasoning") {
  return [{ id: "", label: fallback }, ...efforts.map((level) => ({ id: level, label: EFFORT_LABEL[level] ?? level }))];
}

function modelsGroup() {
  loadModels();
  const rows = Object.entries(HARNESS).map(([harness, name]) => {
    const offered = modelsFor(harness);
    if (!offered.length && !state.projects.some((project) => project.harness === harness)) return null;
    const selectedModel = state.session?.models?.[harness] ?? "";
    const efforts = state.models ? effortsFor(harness, selectedModel) : [];
    const selectedEffort = state.session?.efforts?.[harness] ?? "";
    const picker = state.models
      ? choicePicker(`model-${harness}`, [{ id: "", label: "Default model" }, ...offered], selectedModel, (model) => chooseModel(harness, model), selectedModel || "Default model")
      : h("span", { class: "state muted loading", role: "status" }, "Loading");
    const reasoning = state.models && efforts.length
      ? choicePicker(`effort-${harness}`, effortChoices(efforts, "Default reasoning"), selectedEffort, (effort) => chooseEffort(harness, effort), EFFORT_LABEL[selectedEffort] || "Default reasoning")
      : null;
    return settingRow(name, reasoning ? h("div", { class: "setting-pickers" }, picker, reasoning) : picker);
  }).filter(Boolean);
  return rows.length ? h("div", { class: "group", id: "model-settings" }, rows,
    settingRow("Models", h("button", { class: "btn", id: "refresh-models", "data-tip": "Asks each machine again which models its agents offer", onClick: () => loadModels(true) }, "Refresh"))) : null;
}

function voiceGroup() {
  // A phone routes its own audio, to a headset or its speaker, so it has no device pickers.
  if (state.phone) return h("div", { class: "group", id: "voice-settings" }, answersAloudRows());
  return h("div", { class: "group", id: "voice-settings" },
    answersAloudRows(),
    settingRow("Microphone", devicePicker("mic", "mic-picker"),
      h("button", { class: "btn", id: "mic-test", "data-tip": "Shows the level your microphone hears", onClick: () => (voice.meter ? stopMeter() : startMeter()) }, voice.meter ? "Stop" : "Test")),
    voice.micError ? h("div", { class: "setting-row" }, h("div", { class: "notice", id: "mic-error" }, voice.micError)) : null,
    settingRow("Input level", h("div", { class: "meter", id: "mic-meter", role: "img", "aria-label": "Microphone level" },
      Array.from({ length: METER_DOTS }, () => h("i")))),
    settingRow("Speaker", devicePicker("speaker", "speaker-picker"),
      h("button", { class: "btn", id: "speaker-test", "data-tip": "Plays a short sound", onClick: testSpeaker }, "Test")));
}

/** This App's version, and the Task Hub's. Each machine's is on its row above, as each App's is in the Bridge Service. */
function versionsGroup() {
  const hubOn = state.session?.task_hub !== false;
  return h("div", { class: "group", id: "version-settings" },
    namedRow("App", { id: "version-app", "data-version": state.session?.version || "" },
      h("span", { class: "setting-value version selectable" }, state.session?.version || "Unknown")),
    // With the Task Hub off this App asks nobody outside, so there is nothing to switch.
    hubOn ? updateRow(state.update) : null,
    hubOn && state.hubVersion !== null ? namedRow("Task Hub", { id: "version-hub", "data-version": state.hubVersion || "" },
      // A Task Hub that does not answer cannot say, which is not the same as one too old to.
      state.hubVersion === false ? h("span", { class: "state waiting", "data-tip": "The Task Hub did not answer" }, "Not answering") : versionCell(state.hubVersion)) : null);
}

async function loadHubVersion() {
  if (state.session?.task_hub === false) return;
  try {
    state.hubVersion = (await api("GET", "/v1/version"))?.version ?? "";
  } catch (error) {
    // A Task Hub from before versions were shown answers that it has no such page.
    state.hubVersion = String(error).includes("cannot be reached") ? false : "";
  }
  if (state.view === "settings" && !state.openCard) paint();
}

// Settings is four tabs, each short enough to take in at once: General is this person and this device, Agents
// the model and reasoning of each agent program, Voice this device's sound, Machines the machines paired, the
// Task Hub and the versions. What belongs to one project is on that project's sheet.
const SETTINGS_TABS = [["general", "General"], ["agents", "Agents"], ["voice", "Voice"], ["machines", "Machines"]];

/** The tab of Settings shown: the one picked last, else General, or Machines while pairing one is the next step. */
function settingsTab() {
  if (SETTINGS_TABS.some(([tab]) => tab === state.settingsTab)) return state.settingsTab;
  return state.loaded && !state.machines.length ? "machines" : "general";
}

/** Opens Settings on a tab, or on the one shown last. */
function showSettings(tab = null) {
  // Kept from here on, so the page does not change tab under the user once a machine is paired.
  state.settingsTab = SETTINGS_TABS.some(([known]) => known === tab) ? tab : settingsTab();
  navigate("settings");
}

function appearanceGroup() {
  const choices = () => segmented([["light", "Light"], ["dark", "Dark"]], appearance.current, (next) => {
    appearance.set(next);
    const control = row.querySelector(".setting-control");
    control.replaceChildren(choices());
    control.querySelector(".active").focus({ preventScroll: true });
  }, { label: "Appearance" });
  const row = settingRow("Appearance", choices());
  return h("div", { class: "group", id: "appearance-settings" }, row);
}

function settingsView() {
  const hubOffered = state.session?.direct !== false || state.session?.task_hub === false;
  const hubOn = state.session?.task_hub !== false;
  const hubUrl = state.session?.hub_url;
  const tab = settingsTab();
  const tabs = segmented(SETTINGS_TABS, tab, (next) => { state.settingsTab = next; paintMain(false); }, { tabs: true, label: "Settings" });
  tabs.id = "settings-tabs";
  const groups = {
    general: () => [
      nameGroup(),
      appearanceGroup(),
      repliesGroup(),
      homeGroup(),
      // On this device only.
      lockGroup(),
      alertsGroup(),
      // The demo stands in for everything here until it is left.
      state.session?.demo ? h("div", { class: "group", id: "demo-settings" },
        settingRow("Demo", h("button", { class: "btn", id: "leave-demo", "data-tip": "Back to this App's own machines", onClick: leaveDemo }, "Leave"))) : null,
    ],
    agents: () => [modelsGroup()],
    voice: () => [voiceGroup()],
    machines: () => [
      machinesGroup(),
      // An App that cannot reach machines directly has no use without the Task Hub, so it is not offered.
      hubOffered ? h("div", { class: "group", id: "hub-settings" },
        settingRow("Task Hub", taskHubSwitch()),
        hubOn ? hubAddressRow(hubUrl) : null) : null,
      versionsGroup(),
    ],
  };
  return h("main", { class: "page" }, phoneBar({ backTo: TAB_LABEL[state.tab], title: "Settings" }), h("div", { class: "narrow" },
    h("div", { class: "heading" }, h("h1", {}, "Settings"), tabs),
    h("div", { class: "settings", id: "settings", "data-tab": tab }, groups[tab]())));
}

/**
 * On a phone: whether a notification reaches it when an agent needs the user, with Turn on while they are
 * off, and why they cannot arrive when that is so. Alerts come through the Task Hub, so not while it is off.
 */
function alertsGroup() {
  if (!state.session?.mobile || state.session?.task_hub === false || !alerts.state) return null;
  const { alerts: now, error } = alerts.state;
  const shown = { on: "On", off: "Off", unavailable: "Not reaching this phone" }[now] ?? now;
  return h("div", { class: "group", id: "alert-settings" },
    settingRow("Notifications",
      h("span", { class: now === "on" ? "setting-value" : "state waiting", id: "alerts-state", "data-alerts": now }, shown),
      now === "off" ? h("button", { class: "btn primary", id: "alerts-turn-on", "data-tip": "Lets the App show a notification when an agent needs you", onClick: () => registerAlerts(true) }, "Turn on") : null),
    error ? h("div", { class: "setting-row" }, h("div", { class: "notice", id: "alerts-error", role: "alert" }, error)) : null);
}

/**
 * The name of the person using this App, kept on this device. Agents hear it before each message, as "Robin said: …",
 * so several people can talk in one conversation, and it is what rooms call them.
 */
function nameGroup() {
  const saved = state.session?.name ?? "";
  const field = nameField(saved, () => save());
  const error = h("div", { class: "notice", id: "name-error", hidden: true });
  // Saved as it is, so there is nothing to save until it changes.
  const button = h("button", { class: "btn primary", id: "save-name", disabled: true, "data-tip": "Agents hear it before each of your messages", onClick: () => save() }, "Save");
  field.addEventListener("input", () => { button.disabled = !field.value.trim() || field.value.trim() === saved; });
  const save = async () => {
    if (!field.value.trim() || field.value.trim() === saved) return;
    error.hidden = true;
    try {
      await saveName(field.value);
      field.blur();
      render();
    } catch (reason) {
      showNotice(error, reason);
    }
  };
  return h("div", { class: "group", id: "name-settings" },
    h("div", { class: "setting-row with-form" }, h("div", { class: "setting-label truncate" }, "Your name"), h("div", { class: "setting-control" }, field, button)),
    error);
}

/** The box a name is typed in, in Settings and in the sheet that asks for it. Enter saves. */
function nameField(value, save) {
  return h("input", {
    id: "your-name", value, placeholder: "Your name", autocomplete: "name", autocapitalize: "words", spellcheck: "false", maxlength: "40",
    "aria-label": "Your name", onKeydown: (event) => { if (event.key === "Enter") save(); },
  });
}

async function saveName(name) {
  await invoke("set_name", { name });
  state.session = await invoke("session_info");
}

/**
 * Asks once for the name of the person using this App, while none is kept: agents hear it before each message. Not
 * in the demo, and not again on this device once it was asked, saved or not; Settings keeps it.
 */
const NAME_ASKED = "unimatrix.name-asked";
function askName() {
  if (state.session?.name || state.session?.demo || document.querySelector(".scrim")) return;
  try { if (localStorage.getItem(NAME_ASKED)) return; localStorage.setItem(NAME_ASKED, "1"); } catch { return; }
  const error = h("div", { class: "notice", id: "ask-name-error", hidden: true });
  const save = async () => {
    if (!field.value.trim()) return;
    error.hidden = true;
    try {
      await saveName(field.value);
      closeSheet();
      render();
    } catch (reason) {
      showNotice(error, reason);
    }
  };
  const field = nameField("", save);
  openSheet("Your name", h("div", { class: "name-sheet", id: "ask-name" }, field, error),
    h("div", { class: "sheet-actions" },
      h("button", { class: "btn primary", id: "ask-name-save", "data-tip": "Agents hear it before each of your messages", onClick: save }, "Save")));
  setTimeout(() => field.focus(), 50);
}

/**
 * Which Task Hub the App uses: the hosted one unless another is entered. At another address the App
 * registers its key again, and tells it which machines it paired with.
 */
function hubAddressRow(hubUrl) {
  const saved = hubUrl || DEFAULT_HUB;
  const address = h("input", {
    id: "hub-url", value: saved, spellcheck: "false", inputmode: "url", autocapitalize: "off", autocomplete: "url",
    "aria-label": "Task Hub address", onKeydown: (event) => { if (event.key === "Enter") save(); },
    onInput: () => { button.disabled = address.value.trim() === saved; },
  });
  const error = h("div", { class: "notice", id: "hub-url-error", hidden: true });
  // Saved as it is, so there is nothing to save until it changes.
  const button = h("button", { class: "btn primary", id: "save-hub", disabled: true, "data-tip": "Your machines have to use the same Task Hub", onClick: () => save() }, "Save");
  const save = async () => {
    if (address.value.trim() === saved) return;
    error.hidden = true;
    try {
      await invoke("set_hub_url", { url: address.value });
      address.blur();
      state.session = await invoke("session_info");
      state.hubVersion = null;
      render();
      await loadAll();
    } catch (reason) {
      showNotice(error, reason);
    }
  };
  return h("div", { class: "setting-row address" }, h("div", { class: "pair-row" }, address, button), error);
}

/** Off, the App never calls the Task Hub: it reaches machines on this computer or Wi-Fi only. */
function taskHubSwitch() {
  const on = state.session?.task_hub !== false;
  return toggle({
    id: "task-hub", on, label: "Task Hub",
    tip: on ? "Reaches your machines from anywhere. Off, only those on this computer or Wi-Fi, and no alerts." : "Off. Only machines on this computer or Wi-Fi.",
    change: async (next) => {
      await invoke("set_task_hub", { on: next });
      state.session = await invoke("session_info");
      render();
      // Off, a newer version is no longer looked for or offered either.
      readUpdate();
      await loadAll();
    },
  });
}
