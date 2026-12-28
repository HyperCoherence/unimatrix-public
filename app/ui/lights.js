// Home connects the voice orb to each agent card. Desktop curves carry work highlights
// outward. Phone rows share gutter lanes and send pulses inward.
const SVG = "http://www.w3.org/2000/svg";
const ENTRANCE = { start: 160, step: 60, card: 820, lines: 1400 };
const FLIGHT_MS = 1100;
const PULSE_MS = 1500;
const PULSE_FRAME_MS = 33;

const lights = {
  svg: null,           // the layer, in Home's page, behind its content
  hub: null,           // the Home it was last drawn for
  lines: new Map(),    // project id → its line
  routes: new Map(),   // project id → { d, shown, card }, in the page's coordinates
  flights: [],         // light under way between the orb and a card
  pulses: [],          // small lights from agents at work
  trails: new Map(),
  nextPulse: new Map(),
  queued: false,
  loop: new FrameLoop((now) => tickLights(now)),   // the frame loop, which runs only while light moves
  get frame() { return this.loop.pending; },
  ticked: 0,           // when it last moved the light
  away: true,          // Home was not on screen at the last draw
  openedAt: 0,         // when Home last opened, for its entrance
  entered: new WeakSet(),
  sizes: null,
  pulseTimer: 0,
  enterTimer: 0,
};

const svgNode = (tag, attributes) => {
  const node = document.createElementNS(SVG, tag);
  for (const [name, value] of Object.entries(attributes)) node.setAttribute(name, value);
  return node;
};
const tenth = (value) => Math.round(value * 10) / 10;
const easeInOut = (t) => (t < 0.5 ? 4 * t * t * t : 1 - (-2 * t + 2) ** 3 / 2);

/** Redraws the lines at the next frame, however often it is asked for before then. */
function drawLights() {
  if (lights.queued) return;
  lights.queued = true;
  requestAnimationFrame(() => {
    lights.queued = false;
    layoutLights();
  });
}

/** The orb Home's light runs to: in the middle of Home, or on a phone in the tab bar's cradle. It is the one orb. */
const homeOrb = () => orbs.dock;

/**
 * Home's page and orb, with the layer the light is drawn in and a way to turn a point on screen into its coordinates.
 * On a desktop the layer is in the page, behind the cards, and scrolls with them. On a phone it lies over the whole
 * screen, tab bar included, so a line runs along the bar's top edge into the orb whatever rows pass under it.
 */
function lightsFrame() {
  const hub = document.querySelector(".hub");
  const page = hub?.closest(".hub-page");
  const button = homeOrb()?.button;
  // On a desktop the orb is Home's only while it is in Home's middle.
  if (!hub || !page || !button?.isConnected || (!state.phone && !hub.contains(button))) return null;
  const host = state.phone ? page.closest(".shell") ?? page : page;
  const box = host.getBoundingClientRect();
  const at = (x, y) => [x - box.left + host.scrollLeft, y - box.top + host.scrollTop];
  // The button may still be flying in from the bar. Its dock already stands at the destination.
  const orb = (state.phone ? button : homeOrb().root).getBoundingClientRect();
  const diameter = state.phone ? orb.width : button.offsetWidth;
  const screenX = orb.left + orb.width / 2;
  const screenY = orb.top + (state.phone ? orb.height : diameter) / 2;
  const [x, y] = at(screenX, screenY);
  // On a phone the lines reach the orb along the tab bar's top edge, and a row under the bar or the top bar is out of view.
  const bar = state.phone ? button.closest(".tabbar")?.getBoundingClientRect() : null;
  const floor = bar ? at(0, bar.top + 0.5)[1] : null;
  const top = state.phone ? page.querySelector(".phone-bar")?.getBoundingClientRect().bottom ?? box.top : box.top;
  return { hub, page, host, box, at, floor, top, bottom: bar?.top ?? box.bottom, orb: { x, y, diameter, r: diameter * 0.45, screenX, screenY } };
}

/** Where a card's line meets it: its edge toward the orb, or, in a row over or under the orb, the edge facing it. */
function portOf(card, frame) {
  const box = card.getBoundingClientRect();
  // A phone's row is reached up the gutter on its left, into its edge beside its name.
  if (card.classList.contains("home-row")) {
    const screenY = box.top + Math.min(box.height / 2, 27);
    const [x, y] = frame.at(box.left, screenY);
    return { x, y, gutter: true, shown: screenY > frame.top + 4 && screenY < frame.bottom - 10 };
  }
  if (card.closest(".free-cards")) {
    const { screenX, diameter } = frame.orb;
    const orb = { left: screenX - diameter / 2, right: screenX + diameter / 2 };
    if (box.right < orb.left - 24 || box.left > orb.right + 24) {
      const left = box.right < orb.left;
      const [x, y] = frame.at(left ? box.right : box.left, box.top + Math.min(box.height / 2, 46));
      return { x, y, left, shown: true };
    }
    const above = box.top + box.height / 2 < frame.orb.screenY;
    const [x, y] = frame.at(box.left + box.width / 2, above ? box.bottom : box.top);
    return { x, y, vertical: true, shown: true };
  }
  const column = card.closest(".side");
  if (!column) {
    const above = box.top + box.height / 2 < frame.orb.screenY;
    const [x, y] = frame.at(box.left + box.width / 2, above ? box.bottom : box.top);
    const row = card.closest(".top-row, .strip")?.getBoundingClientRect();
    const shown = !row || (box.right > row.left + 4 && box.left < row.right - 4);
    return { x, y, vertical: true, shown };
  }
  const left = box.left + box.width / 2 < frame.orb.screenX;
  const screenY = box.top + Math.min(box.height / 2, 46);
  const view = column.getBoundingClientRect();
  const top = Math.max(view.top, frame.box.top);
  const bottom = Math.min(view.bottom, frame.box.bottom);
  const [x, y] = frame.at(left ? box.right : box.left, screenY);
  return { x, y, left, shown: screenY > top - 4 && screenY < bottom + 4 };
}

/**
 * The line from the orb to a card. Of the cards on one side, the nearest leaves the orb highest and
 * runs furthest out, so their lines nest without crossing.
 */
function traceOf(orb, end, rank = 0, spacing = 9, count = 1) {
  const vertical = end.vertical;
  const dir = end.left ? -1 : 1;
  const angle = (end.y < orb.y ? -1 : 1) * (0.08 + rank * Math.min(0.1, 0.8 / Math.max(1, count)));
  const x = vertical ? orb.x : orb.x + dir * Math.cos(angle) * orb.r;
  const y = vertical ? orb.y + Math.sign(end.y - orb.y || 1) * orb.r : orb.y + Math.sin(angle) * orb.r;
  const gap = vertical ? end.y - y : end.x - x;
  const bend = gap / 2 - Math.sign(gap) * Math.min(Math.abs(gap) * 0.2, rank * spacing);
  const mid = vertical ? y + bend : x + bend;
  const controls = vertical ? [x, mid, end.x, mid] : [mid, y, mid, end.y];
  return `M${tenth(x)} ${tenth(y)} C${controls.map(tenth).join(" ")} ${tenth(end.x)} ${tenth(end.y)}`;
}

/**
 * A phone's line: out of the orb's left just over the tab bar, along it to the gutter, up the gutter and into
 * the row. `lane` 0 runs nearest the rows; a line to a row further up takes a lane further out and leaves the
 * orb a little lower, so the lines nest without crossing.
 */
function gutterTrace(orb, end, floor, lane = 0, spacing = 4, drop = 3) {
  const y0 = floor + lane * drop;
  const rise = Math.abs(orb.y - y0) < orb.r ? Math.sqrt(orb.r ** 2 - (orb.y - y0) ** 2) : 0;
  const start = [orb.x - (rise || orb.r), rise ? y0 : orb.y];
  const x = Math.max(3, end.x - 8 - lane * spacing);
  const r = Math.max(0, Math.min(10, (y0 - end.y) / 2, (start[0] - x) / 2));
  return [
    `M${tenth(start[0])} ${tenth(start[1])}`,
    `L${tenth(x + r)} ${tenth(y0)}`,
    `Q${tenth(x)} ${tenth(y0)} ${tenth(x)} ${tenth(y0 - r)}`,
    `L${tenth(x)} ${tenth(end.y + r)}`,
    `Q${tenth(x)} ${tenth(end.y)} ${tenth(x + r)} ${tenth(end.y)}`,
    `L${tenth(end.x)} ${tenth(end.y)}`,
  ].join(" ");
}

/** Whether a phone's row has its line drawn: while its agent works, as its live dot says, or speaks. Light still flies to any row. */
const rowLit = (card) => Boolean(card.querySelector(".dot.pulse")) || card.classList.contains("speaking");

/** Every card's line, ranked on each side above and below the orb. A row at the foot of a card has none of its own. */
function planRoutes(frame) {
  lights.routes.clear();
  const middle = state.phone ? null : frame.hub.querySelector(".presence")?.getBoundingClientRect();
  const sides = { left: [], right: [], strip: [], gutter: [] };
  for (const card of frame.hub.querySelectorAll(".project-card[data-agent]")) {
    const end = portOf(card, frame);
    sides[end.gutter ? "gutter" : end.vertical ? "strip" : end.left ? "left" : "right"].push({ card, id: card.dataset.agent, end });
  }
  // The lit rows nearest the orb take the inner lanes. The rest share the innermost, for light flying to them.
  const lit = sides.gutter.filter((item) => rowLit(item.card)).sort((a, b) => b.end.y - a.end.y);
  const spacing = Math.max(2, Math.min(4, 10 / Math.max(1, lit.length)));
  // However many agents work, the lines keep to the bar's top edge, clear of its words and badges.
  const drop = Math.min(3, 9 / Math.max(1, lit.length - 1));
  for (const item of sides.gutter) {
    const lane = Math.max(0, lit.indexOf(item));
    lights.routes.set(item.id, { d: gutterTrace(frame.orb, item.end, frame.floor, lane, spacing, drop), shown: item.end.shown, card: item.card });
  }
  for (const side of ["left", "right"]) {
    const list = sides[side];
    if (!list.length) continue;
    // The lines share the gap between the cards and the replies.
    const edge = list[0].card.getBoundingClientRect();
    const gap = middle?.width ? (side === "left" ? middle.left - edge.right : edge.left - middle.right) : 100;
    const below = list.filter((item) => item.end.y >= frame.orb.y).sort((a, b) => a.end.y - b.end.y);
    const above = list.filter((item) => item.end.y < frame.orb.y).sort((a, b) => b.end.y - a.end.y);
    for (const group of [below, above]) {
      const spacing = Math.max(3, Math.min(9, (gap - 44) / Math.max(1, group.length)));
      group.forEach((item, rank) => lights.routes.set(item.id, { d: traceOf(frame.orb, item.end, rank, spacing, group.length), shown: item.end.shown, card: item.card }));
    }
  }
  for (const item of sides.strip) lights.routes.set(item.id, { d: traceOf(frame.orb, item.end), shown: item.end.shown, card: item.card });
}

/** All coordinates inside this group are relative to the centre of the dial. */
function frameDial({ orb, at }) {
  let group = lights.svg.querySelector(".orb-guides");
  if (!group) {
    group = svgNode("g", { class: "orb-guides", "aria-hidden": true, "pointer-events": "none" });
    const gradient = svgNode("radialGradient", { id: "dial-fade" });
    gradient.append(svgNode("stop", { offset: 0 }), svgNode("stop", { offset: 1 }));
    const clip = svgNode("clipPath", { id: "dial-clear" });
    clip.append(svgNode("path", { "clip-rule": "evenodd" }));
    group.append(gradient, clip, svgNode("circle", { fill: "url(#dial-fade)" }));
    for (let i = 0; i < 3; i++) {
      const ring = svgNode("circle", { class: "guide", "clip-path": "url(#dial-clear)" });
      if (i === 1) ring.setAttribute("stroke-dasharray", "1 7");
      group.append(ring);
    }
    lights.svg.prepend(group);
  }
  group.setAttribute("transform", `translate(${orb.x} ${orb.y})`);
  const radii = [0.76, 0.48, 0.53, OUTER_GUIDE];
  group.querySelectorAll("circle").forEach((circle, i) => circle.setAttribute("r", orb.diameter * radii[i]));
  const boxes = captionBoxes().map(node => node.getBoundingClientRect());
  const cut = group.querySelector("path");
  const outside = "M-320 -320 H320 V320 H-320 Z";
  if (!boxes.length) { cut.setAttribute("d", outside); return; }
  const [left, top] = at(Math.min(...boxes.map(b => b.left)), Math.min(...boxes.map(b => b.top)));
  const [right, bottom] = at(Math.max(...boxes.map(b => b.right)), Math.max(...boxes.map(b => b.bottom)));
  const hole = ` M${left - orb.x - 5} ${top - orb.y - 2} h${right - left + 10} v${bottom - top + 4} H${left - orb.x - 5} Z`;
  cut.setAttribute("d", outside + hole);
}

/** Whether a card on Home is `mark`, "picked" or "speaking", or a row in it is. */
const cardHas = (card, mark) => card.classList.contains(mark) || Boolean(card.querySelector(`.child-row.${mark}`));

function layoutLights() {
  if (!state.phone) spreadCards();
  const frame = lightsFrame();
  if (!frame) { leaveHome(); return; }
  const { hub, page, host } = frame;
  if (lights.away) {
    lights.away = false;
    lights.openedAt = performance.now();
    lights.entered = new WeakSet();
    if (!lessMotion.matches) setTimeout(drawLights, ENTRANCE.lines + 50);
  }
  // A repaint makes the page again, so the layer moves to the new one with whatever light is under way.
  if (lights.svg?.parentNode !== host) {
    clearTrails();
    lights.svg?.remove();
    lights.svg = svgNode("svg", { class: "lights", "aria-hidden": "true" });
    lights.lines.clear();
    for (const flight of lights.flights) lights.svg.append(flight.comet, flight.head);
    for (const pulse of lights.pulses) lights.svg.append(pulse.dot);
    host.prepend(lights.svg);
  }
  if (!state.phone) {
    frameDial(frame);
    if (lessMotion.matches) {
      lights.openedAt = -Infinity;
      clearTimeout(lights.enterTimer);
      lights.enterTimer = 0;
    }
  }
  const elapsed = performance.now() - lights.openedAt;
  lights.svg.classList.toggle("dim", elapsed < ENTRANCE.lines && !lessMotion.matches);
  // While the cards come out of the orb their columns let them be seen on the way.
  const entranceLeft = ENTRANCE.start + hub.querySelectorAll(enteringNodes()).length * ENTRANCE.step + ENTRANCE.card - elapsed;
  hub.classList.toggle("entering", entranceLeft > 0 && !lessMotion.matches);
  if (entranceLeft > 0 && !lights.enterTimer) lights.enterTimer = setTimeout(() => { lights.enterTimer = 0; drawLights(); }, entranceLeft + 30);
  // The page around the orb takes its colour, and its light sits where the orb is.
  const orbState = homeOrb().button.dataset.state ?? "";
  if (page.dataset.orb !== orbState) page.dataset.orb = orbState;

  // The speaker's own card is lit, or its row alone when it is one in another agent's card. Only cardless audio, such as
  // a voice tried in a project's sheet, speaks for the whole project.
  const said = speaking() ? speech.said : null;
  for (const each of hub.querySelectorAll(".project-card, .child-row")) {
    each.classList.toggle("speaking", Boolean(said) && (said.cardId ? each.dataset.card === said.cardId : each.matches(".project-card") && each.dataset.projectId === said.projectId));
  }

  planRoutes(frame);
  const seen = new Set();
  for (const [id, route] of lights.routes) {
    const card = route.card;
    // A phone draws only the lines of rows at work or speaking, in the colour of what they do.
    if (state.phone && !rowLit(card)) continue;
    seen.add(id);
    let line = lights.lines.get(id);
    if (!line) {
      line = svgNode("path", {});
      lights.lines.set(id, line);
      const guides = lights.svg.querySelector(".orb-guides");
      if (guides) guides.after(line);
      else lights.svg.prepend(line);
    }
    if (line.getAttribute("d") !== route.d) line.setAttribute("d", route.d);
    // A card's line is green while the card or one of its rows speaks, and blue while one of them is picked.
    const kind = state.phone
      ? `line ${cardHas(card, "speaking") ? "speaking" : "working"}`
      : `line${card.matches(busyAgent) ? " working" : ""}${card.classList.contains("offline") ? " offline" : ""}${cardHas(card, "speaking") ? " speaking" : cardHas(card, "picked") ? " picked" : ""}`;
    if (line.getAttribute("class") !== kind) line.setAttribute("class", kind);
    line.style.display = route.shown ? "" : "none";
  }
  for (const [id, line] of lights.lines) if (!seen.has(id)) { line.remove(); lights.lines.delete(id); }

  watchHome(frame);
  enterHome(frame);
  keepPulsing();
  if (lights.flights.length || lights.pulses.length || lights.trails.size) runLights();
  // While cards glide clear of each other, their lines follow them.
  if (performance.now() < spread.until) drawLights();
}

/** Home is gone: what is under way lands at once. */
function leaveHome() {
  lights.away = true;
  clearTrails();
  lights.routes.clear();
  lights.loop.stop();
  clearTimeout(lights.enterTimer);
  lights.enterTimer = 0;
  // A phone's layer lies over the screen, which stays, so it goes with Home.
  lights.svg?.remove();
  lights.svg = null;
  lights.hub = null;
  lights.lines.clear();
  lights.sizes?.disconnect();
  for (const flight of lights.flights.splice(0)) arriveLight(flight);
  for (const pulse of lights.pulses.splice(0)) pulse.dot.remove();
  clearInterval(lights.pulseTimer);
  lights.pulseTimer = 0;
}

/** The lines follow the cards when the window, a card or a column changes, not every frame. */
function watchHome({ hub, page }) {
  if (!lights.sizes) {
    // app.js creates the shared media query after this script loads.
    lessMotion.addEventListener("change", updateLightMotion);
    lights.sizes = new ResizeObserver(() => drawLights());
    addEventListener("resize", drawLights);
  }
  if (lights.hub === hub) return;
  lights.hub = hub;
  lights.sizes.disconnect();
  for (const node of [page, ...hub.querySelectorAll(".side, .free-cards, .project-card, .presence, .orb-button, .orb-caption")]) lights.sizes.observe(node);
  for (const node of [page, hub, ...hub.querySelectorAll(".side, .top-row")]) node.addEventListener("scroll", drawLights, { passive: true });
}

/** A card made again in the place of another takes over its line, with the light on it, and is watched in its stead. */
function followCard(before, card) {
  for (const route of lights.routes.values()) if (route.card === before) route.card = card;
  if (lights.entered.has(before)) lights.entered.add(card);
  if (!lights.hub?.contains(card)) return;
  lights.sizes.unobserve(before);
  lights.sizes.observe(card);
}

/**
 * When Home opens, the cards come out of the orb one after another and the replies drop in. A card made
 * again by a repaint while that is under way joins in where the others are.
 */
/** What comes out of the orb when Home opens: the cards, or on a phone the groups of rows with their titles. */
const enteringNodes = () => (state.phone ? ".home-group" : ".section-head, .project-card");

function enterHome(frame) {
  if (lessMotion.matches) return;
  const elapsed = performance.now() - lights.openedAt;
  const nodes = [...frame.hub.querySelectorAll(enteringNodes())];
  if (elapsed > ENTRANCE.start + nodes.length * ENTRANCE.step + ENTRANCE.card) return;
  const easing = "cubic-bezier(0.2, 0.85, 0.25, 1)";
  nodes.forEach((node, index) => {
    if (lights.entered.has(node)) return;
    lights.entered.add(node);
    const box = node.getBoundingClientRect();
    const dx = frame.orb.screenX - (box.left + box.width / 2);
    const dy = frame.orb.screenY - (box.top + box.height / 2);
    node.animate([{ transform: `translate(${dx * 0.6}px, ${dy * 0.6}px) scale(0.4)`, opacity: 0 }, { transform: "none", opacity: 1 }],
      { id: "home-entrance", duration: ENTRANCE.card, delay: ENTRANCE.start + index * ENTRANCE.step - elapsed, easing, fill: "backwards" });
  });
}

function clearTrails() {
  for (const trail of lights.trails.values()) trail.path.remove();
  lights.trails.clear();
}

function syncTrails() {
  const active = new Set();
  if (!document.hidden && !lessMotion.matches && lights.svg?.isConnected) {
    for (const [id, route] of lights.routes) {
      if (!route.shown || !route.card.isConnected || !route.card.matches(busyAgent)) continue;
      let trail = lights.trails.get(id);
      if (!trail) {
        const path = svgNode("path", { opacity: 0 });
        lights.svg.append(path);
        trail = { path };
        lights.trails.set(id, trail);
      }
      trail.delay = active.size * 600;
      active.add(id);
      const kind = lights.lines.get(id).getAttribute("class").replace("line", "trail");
      if (trail.path.getAttribute("class") !== kind) trail.path.setAttribute("class", kind);
      if (trail.d !== route.d) {
        trail.d = route.d;
        trail.path.setAttribute("d", route.d);
        trail.length = trail.path.getTotalLength();
        trail.path.setAttribute("stroke-dasharray", `13 ${trail.length}`);
      }
    }
  }
  for (const [id, trail] of lights.trails) if (!active.has(id)) {
    trail.path.remove();
    lights.trails.delete(id);
  }
  if (lights.trails.size) runLights();
  else if (!lights.flights.length) lights.loop.stop();
}

function updateLightMotion() {
  if (state.phone || lights.away) return;
  if (document.hidden || lessMotion.matches) {
    clearTrails();
    lights.loop.stop();
    for (const flight of lights.flights.splice(0)) arriveLight(flight);
    if (lessMotion.matches) {
      for (const animation of lights.hub?.getAnimations({ subtree: true }) ?? []) {
        if (animation.id === "home-entrance" || animation.effect.target === homeOrb().button) animation.cancel();
      }
    }
  }
  if (!document.hidden) layoutLights();
}
document.addEventListener("visibilitychange", updateLightMotion);


function keepPulsing() {
  if (!state.phone) {
    clearInterval(lights.pulseTimer);
    lights.pulseTimer = 0;
    for (const pulse of lights.pulses.splice(0)) pulse.dot.remove();
    return syncTrails();
  }
  if (lights.pulseTimer || lessMotion.matches) return;
  lights.pulseTimer = setInterval(() => {
    if (!lights.svg?.isConnected) return;
    if (document.hidden) return;
    const now = performance.now();
    for (const [id, route] of lights.routes) {
      if (!route.card.isConnected || !(route.card.matches("[data-busy]") || route.card.querySelector(".dot.pulse")) || !lights.lines.has(id)) continue;
      if (!lights.nextPulse.has(id)) lights.nextPulse.set(id, now + Math.random() * 2400);
      if (lights.nextPulse.get(id) > now) continue;
      lights.nextPulse.set(id, now + 2600 + Math.random() * 2400);
      if (!route.shown) continue;
      const dot = svgNode("circle", { class: "pulse", r: "2.6" });
      lights.svg.append(dot);
      lights.pulses.push({ id, dot, at: now });
    }
    if (lights.pulses.length) runLights();
  }, 700);
}

/** Light from the orb to a card ("out") or back ("in"). Unseen, in a hidden window, it lands at once. */
function flyLight(card, kind) {
  const flight = { id: card.dataset.agent, kind, at: performance.now() };
  const still = lessMotion.matches || document.hidden;
  if (!still && !lights.svg?.isConnected) layoutLights();
  if (still || !lights.svg?.isConnected) { arriveLight(flight); return; }
  flight.comet = svgNode("path", { class: `comet ${kind}` });
  flight.head = svgNode("circle", { class: `head ${kind}`, r: "5" });
  lights.svg.append(flight.comet, flight.head);
  lights.flights.push(flight);
  runLights();
}

/**
 * Light from one agent's card to another's, through the orb, as one agent asks another in a room:
 * in along the asker's line, then out along the asked one's, in the colour of a question.
 */
function flyAcross(fromId, toId, fromCardId = null, toCardId = null) {
  // A conversation's own card, else the card its row is in, else its project's first.
  const find = (projectId, cardId) => (cardId && (document.querySelector(`.hub .project-card[data-card="${CSS.escape(cardId)}"]`)
      || document.querySelector(`.hub .child-row[data-card="${CSS.escape(cardId)}"]`)?.closest(".hub .project-card")))
    || document.querySelector(`.hub .project-card[data-project-id="${projectId}"]`);
  const from = find(fromId, fromCardId);
  const to = find(toId, toCardId);
  if (fromCardId && toCardId ? fromCardId === toCardId : fromId === toId) return;
  // A row and the card it is in, or two rows in one card, share one line: no light runs along it and back.
  if (from && from === to) return;
  // A card not on Home, put away or out of view, has its row in the sidebar light up instead.
  if (!from || !to) {
    if (!from) lightEntry(fromCardId ?? fromId);
    if (!to) lightEntry(toCardId ?? toId);
    return;
  }
  const flight = { id: to.dataset.agent, from: from.dataset.agent, kind: "across", at: performance.now() };
  const still = lessMotion.matches || document.hidden;
  if (!still && !lights.svg?.isConnected) layoutLights();
  if (still || !lights.svg?.isConnected) { arriveLight(flight); return; }
  flight.comet = svgNode("path", { class: "comet across" });
  flight.head = svgNode("circle", { class: "head across", r: "5" });
  lights.svg.append(flight.comet, flight.head);
  lights.flights.push(flight);
  runLights();
}

function arriveLight(flight) {
  flight.comet?.remove();
  flight.head?.remove();
  const card = document.querySelector(`.hub .project-card[data-agent="${CSS.escape(flight.id)}"]`);
  if (!card) return;
  if (flight.kind === "out" || flight.kind === "across") {
    card.classList.remove("received");
    void card.offsetWidth;
    card.classList.add("received");
  } else if (cardHas(card, "picked")) {
    // The orb ripples only for what comes from someone it talks to.
    currentOrb()?.orb.ping();
  }
}

/** Keeps the light moving. A new flight, which moves at every frame, ends a sleep between the frames of slower light. */
function runLights() {
  if (!lights.loop.pending) lights.loop.ask();
  else if (lights.flights.length) lights.loop.wake();
}

/**
 * One frame of the light under way. The lines are planned again, as the cards may move meanwhile. With only
 * pulses under way, small and faint along lines already planned, it moves them every other frame, sleeps through the
 * others and plans nothing.
 */
function tickLights(now) {
  if (!lights.flights.length && lights.svg?.isConnected) {
    // On a grid of the frame's own time, as the orb's, so both draw on the same frames.
    if (Math.floor(now / PULSE_FRAME_MS) !== Math.floor(lights.ticked / PULSE_FRAME_MS)) {
      lights.ticked = now;
      movePulses(now);
    }
    if (lights.pulses.length || lights.trails.size) lights.loop.ask(napAfter(now, PULSE_FRAME_MS));
    return;
  }
  lights.ticked = now;
  const frame = lightsFrame();
  if (!frame) { leaveHome(); return; }
  planRoutes(frame);
  for (let index = lights.flights.length - 1; index >= 0; index--) {
    const flight = lights.flights[index];
    // Across two cards it takes twice as long: in along the asker's line, out along the other's.
    const whole = Math.min(1, (now - flight.at) / (flight.kind === "across" ? FLIGHT_MS * 2 : FLIGHT_MS));
    const inward = flight.kind === "in" || (flight.kind === "across" && whole < 0.5);
    const route = lights.routes.get(flight.kind === "across" && whole < 0.5 ? flight.from : flight.id);
    const t = flight.kind === "across" ? (whole < 0.5 ? whole * 2 : whole * 2 - 1) : whole;
    if (!route || whole >= 1) {
      lights.flights.splice(index, 1);
      arriveLight(flight);
      continue;
    }
    flight.comet.setAttribute("d", route.d);
    const length = flight.comet.getTotalLength();
    const tail = Math.min(190, length * 0.5);
    const along = inward ? (1 - easeInOut(t)) * length : easeInOut(t) * length;
    flight.comet.setAttribute("stroke-dasharray", `${tenth(tail)} ${tenth(length + tail)}`);
    flight.comet.setAttribute("stroke-dashoffset", tenth(inward ? -along : tail - along));
    const point = flight.comet.getPointAtLength(along);
    flight.head.setAttribute("cx", tenth(point.x));
    flight.head.setAttribute("cy", tenth(point.y));
    flight.head.setAttribute("r", tenth(4 + Math.sin(Math.PI * t) * 3));
    const fade = String(Math.min(1, t * 7, (1 - t) * 7 + 0.25));
    flight.comet.style.opacity = fade;
    flight.head.style.opacity = fade;
  }
  movePulses(now);
  if (lights.flights.length || lights.pulses.length || lights.trails.size) runLights();
}

function movePulses(now) {
  for (const [id, trail] of lights.trails) {
    const card = lights.routes.get(id)?.card;
    if (!trail.path.isConnected || !card?.isConnected || !card.matches(busyAgent)) {
      trail.path.remove();
      lights.trails.delete(id);
      continue;
    }
    const t = ((now - trail.delay) / 3000 % 1 + 1) % 1;
    trail.path.setAttribute("stroke-dashoffset", -t * trail.length);
    trail.path.setAttribute("opacity", 0.85 * Math.min(1, t * 10, (1 - t) * 10));
  }
  for (let index = lights.pulses.length - 1; index >= 0; index--) {
    const pulse = lights.pulses[index];
    const line = lights.lines.get(pulse.id);
    const t = (now - pulse.at) / PULSE_MS;
    if (!line?.isConnected || t >= 1) {
      pulse.dot.remove();
      lights.pulses.splice(index, 1);
      continue;
    }
    const point = line.getPointAtLength(line.getTotalLength() * (1 - easeInOut(t)));
    pulse.dot.setAttribute("cx", tenth(point.x));
    pulse.dot.setAttribute("cy", tenth(point.y));
    pulse.dot.style.opacity = String(Math.min(1, t * 5, (1 - t) * 3) * 0.6);
  }
}
