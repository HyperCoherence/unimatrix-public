// Cards on Home keep clear of each other. Where each stands is worked out from where it belongs, never from where it
// was nudged to, so cards go back once there is room.

// The gap between cards, what a move sideways and a placed or the newest card's travel count, how far the newest may be
// moved and still hold its place, and a glide's time.
const SPREAD = { gap: 12, sideways: 1.5, placed: 3, newest: 10, holds: 12, glide: 280 };
const spread = { hub: null, scene: "", room: "", until: 0, asked: "", answer: null };

const overlapping = (a, b) => a.x < b.x + b.w && b.x < a.x + a.w && a.y < b.y + b.h && b.y < a.y + a.h;

/** The free place nearest to where a card belongs: there, or against an edge of something taken or of the room. */
function nearestFree(card, taken, room) {
  const [right, foot] = [room.w - card.w, room.h - card.h];
  if (right < 0 || foot < 0) return null;
  const along = (at, most, edges) => [Math.max(0, Math.min(most, at)), ...edges, most, 0].filter((edge) => edge >= 0 && edge <= most);
  for (const gap of [SPREAD.gap, 0]) {
    // Down before up and right before left, so a tie always goes the same way.
    const ys = along(card.y, foot, [...taken.map((t) => t.y + t.h + gap), ...taken.map((t) => t.y - gap - card.h)]);
    const xs = along(card.x, right, [...taken.map((t) => t.x + t.w + gap), ...taken.map((t) => t.x - gap - card.w)]);
    let best = null;
    for (const y of ys) for (const x of xs) {
      const far = Math.hypot((x - card.x) * SPREAD.sideways, y - card.y);
      if (best && far >= best.far) continue;
      if (!taken.some((t) => overlapping({ ...card, x, y }, t))) best = { x, y, far };
    }
    if (best) return { ...card, x: best.x, y: best.y };
  }
  return null;
}

/** A column's cards and the placed ones in it, in order, each near its own height, from `top` down. Placed ones hold unless the room ends. */
function stackColumn(cards, height, top) {
  const middle = (card) => card.y + card.h / 2;
  const runs = [];
  let above = 0;
  let last = null;
  for (const card of [...cards].sort((a, b) => middle(a) - middle(b) || Number(b.held) - Number(a.held))) {
    // Two placed cards may touch, as the owner can drop them so.
    if (last) above += last.h + (last.held && card.held ? 0 : SPREAD.gap);
    last = card;
    // Cards that meet form a run and move as one.
    let run = { at: card.y - above, weight: card.held ? 1e6 : 1, cards: [{ card, above }] };
    while (runs.length && runs.at(-1).at > run.at) {
      const over = runs.pop();
      const weight = over.weight + run.weight;
      run = { at: (over.at * over.weight + run.at * run.weight) / weight, weight, cards: [...over.cards, ...run.cards] };
    }
    runs.push(run);
  }
  const most = height - above - (last?.h ?? 0);
  if (most < top) return null;
  return runs.flatMap((run) => run.cards.map(({ card, above }) => ({ ...card, y: Math.round(Math.max(top, Math.min(most, run.at)) + above) })));
}

/**
 * Where every card stands: `spots` by key, and `homeless`, the placed ones with no room. Each column is tried with all
 * the placed cards reaching into it, then with ever fewer, the oldest leaving first. The fewest without room win, then
 * those that leave the newest where it was put, however far the others go for it, then the least movement.
 */
function spreadOut({ room, fixed, placed, columns, tops }) {
  const inColumn = (card, cards) => card.x < cards[0].x + cards[0].w && cards[0].x < card.x + card.w;
  const tall = (cards) => cards.reduce((sum, card) => sum + card.h, 0);
  const members = columns.map((cards) => placed.filter((card) => inColumn(card, cards)));
  let best = null;
  const weigh = (stay) => {
    if (columns.some((cards, i) => stay[i] && tall(cards) + tall(members[i].slice(0, stay[i])) > room.h - tops[i])) return;
    const leaves = new Set(members.flatMap((cards, i) => cards.slice(stay[i])));
    const spots = new Map();
    const homeless = [];
    const put = (card, taken) => {
      const spot = nearestFree({ ...card, held: true }, [...taken, ...spots.values()], room);
      if (spot) spots.set(card.key, spot); else homeless.push(card.key);
    };
    const still = columns.flatMap((cards, i) => (stay[i] ? [] : cards));
    for (const card of placed) if (!leaves.has(card)) put(card, [...fixed, ...still]);
    for (const [i, cards] of columns.entries()) {
      const stacked = stay[i] ? stackColumn([...cards, ...[...spots.values()].filter((card) => card.held && inColumn(card, cards))], room.h, tops[i]) : cards;
      if (!stacked) return;
      for (const card of stacked) spots.set(card.key, card);
    }
    for (const card of placed) if (leaves.has(card)) put(card, fixed);
    const all = [...spots.values()];
    if (all.some((a, i) => fixed.some((t) => overlapping(a, t)) || all.slice(i + 1).some((b) => overlapping(a, b)))) return;
    const travel = (card, weight) => { const spot = spots.get(card.key); return spot ? weight * Math.hypot((spot.x - card.x) * SPREAD.sideways, spot.y - card.y) : 0; };
    const cost = placed.reduce((sum, card, i) => sum + travel(card, i ? SPREAD.placed : SPREAD.newest), 0) + columns.flat().reduce((sum, card) => sum + travel(card, 1), 0);
    const [newest] = placed;
    const at = spots.get(newest?.key);
    const holds = Boolean(at) && Math.hypot(at.x - newest.x, at.y - newest.y) <= SPREAD.holds;
    const rank = best && (homeless.length - best.homeless.length || Number(best.holds) - Number(holds));
    if (!best || rank < 0 || (rank === 0 && cost < best.cost - 0.5)) best = { spots, homeless, holds, cost };
  };
  const tries = (stay) => {
    if (stay.length === columns.length) return weigh(stay);
    for (let n = members[stay.length].length; n >= 0; n--) tries([...stay, n]);
  };
  tries([]);
  return best;
}

/** Where something on Home is laid out, in the placed cards' layer, whatever moves it on screen. */
function layerBox(layer, node) {
  let [x, y] = [-layer.offsetLeft, -layer.offsetTop];
  for (let at = node; at && at !== layer.offsetParent; at = at.offsetParent) [x, y] = [x + at.offsetLeft, y + at.offsetTop];
  return { x, y, w: node.offsetWidth, h: node.offsetHeight };
}

const OUTER_GUIDE = 0.58;

function captionBoxes() {
  const caption = orbs.dock.root.querySelector(".orb-caption");
  return [caption, ...caption.children].filter(node => node.offsetWidth && node.offsetHeight);
}

/** Reserve the whole dial and any controls extending below the caption. */
function orbZone(layer) {
  const { x, y, w, h } = layerBox(layer, orbs.dock.button);
  const r = OUTER_GUIDE * w + 10;
  const boxes = captionBoxes().map(node => layerBox(layer, node));
  const left = Math.floor(Math.min(x + w / 2 - r, ...boxes.map(b => b.x)));
  const top = Math.floor(Math.min(y + h / 2 - r, ...boxes.map(b => b.y)));
  const right = Math.ceil(Math.max(x + w / 2 + r, ...boxes.map(b => b.x + b.w)));
  const bottom = Math.ceil(Math.max(y + h / 2 + r, ...boxes.map(b => b.y + b.h)));
  return { x: left, y: top, w: right - left, h: bottom - top };
}

const cardKey = (node) => node.dataset.agent ?? machineKey(node.dataset.machineId);

/** Every card where it belongs, the placed ones newest first, without one in the owner's hand. */
function homeScene(hub, layer) {
  const card = (node) => ({ key: cardKey(node), node, ...layerBox(layer, node) });
  const fixed = [orbZone(layer), ...[...hub.querySelectorAll(".top-row")].map((row) => layerBox(layer, row))];
  const columns = [];
  // Where each column starts. The right one does below the window's own buttons, and no placed card goes over its start.
  const tops = [];
  for (const side of hub.querySelectorAll(".side")) {
    const cards = [...side.querySelectorAll(".agents > .agent")];
    const box = layerBox(layer, side);
    const top = box.y + parseFloat(getComputedStyle(side).paddingTop);
    if (top > 0) fixed.push({ x: box.x, y: 0, w: box.w, h: top });
    if (side.scrollHeight > side.clientHeight + 1) fixed.push(box);
    else if (cards.length) { columns.push(cards.map(card)); tops.push(top); }
  }
  const order = Object.keys(cardPlaces());
  const placed = [...layer.querySelectorAll(":scope > .project-card:not(.lifted)")].map(card).sort((a, b) => order.indexOf(b.key) - order.indexOf(a.key));
  return { room: { w: layer.offsetWidth, h: layer.offsetHeight }, fixed, columns, tops, placed };
}
const sceneText = (scene) => JSON.stringify(scene, (name, value) => (name === "node" ? undefined : value));

/** Where every card is on screen now, for the next layout to glide from. */
function cardSpots() {
  const layer = document.getElementById("free-cards");
  const hub = layer?.closest(".hub");
  if (!hub || hub.classList.contains("entering")) return null;
  const from = layer.getBoundingClientRect();
  return new Map([...hub.querySelectorAll(".agent")].map((node) => {
    const box = node.getBoundingClientRect();
    return [cardKey(node), { x: box.left - from.left, y: box.top - from.top }];
  }));
}

/** Moves the cards clear of each other, if anything changed. `from` is where they were before Home was made again. */
function spreadCards(from = null) {
  const layer = document.getElementById("free-cards");
  const hub = layer?.closest(".hub");
  if (!hub || !orbs.dock?.root.classList.contains("large")) return;
  const guests = [...hub.querySelectorAll("[data-guest]")];
  if (!guests.length && !layer.querySelector(".project-card")) { spread.hub = null; return; }
  // Nothing moves while a name is typed on a card.
  if (spread.hub === hub && (sceneText(homeScene(hub, layer)) === spread.scene || (isTyping() && hub.contains(document.activeElement)))) return;
  const before = from ?? (spread.hub === hub ? cardSpots() : null);
  for (const node of guests) { delete node.dataset.guest; layer.append(node); }
  let scene;
  for (;;) {
    scene = homeScene(hub, layer);
    const asked = sceneText(scene);
    if (asked !== spread.asked) Object.assign(spread, { asked, answer: spreadOut(scene) });
    const homeless = spread.answer?.homeless ?? scene.placed.map(card => card.key);
    if (!homeless.length) break;
    // No room for these: they show in their machine's column, and the rest is worked out again.
    for (const { key, node } of scene.placed) {
      if (!homeless.includes(key)) continue;
      node.dataset.guest = "";
      (hub.querySelector(`[data-column="${node.dataset.side ?? "left"}"] .agents`) ?? hub.querySelector(".side .agents")).append(node);
    }
  }
  // A window changing size moves them at once: a glide would trail behind it.
  const room = `${scene.room.w}x${scene.room.h}`;
  const glides = before && spread.room === room && !lessMotion.matches;
  for (const node of hub.querySelectorAll(".agent:not(.lifted)")) node.style.translate = "";
  for (const { key, node, x, y } of [...scene.placed, ...scene.columns.flat()]) {
    const spot = spread.answer?.spots.get(key) ?? { x, y };
    const [dx, dy] = Math.abs(spot.x - x) + Math.abs(spot.y - y) < 2 ? [0, 0] : [spot.x - x, spot.y - y];
    node.style.translate = dx || dy ? `${dx}px ${dy}px` : "";
    const was = glides ? before.get(key) : null;
    if (!was || Math.hypot(was.x - x - dx, was.y - y - dy) < 2) continue;
    node.animate([{ translate: `${was.x - x}px ${was.y - y}px` }, { translate: `${dx}px ${dy}px` }], { duration: SPREAD.glide, easing: "cubic-bezier(0.2, 0.85, 0.25, 1)" });
    spread.until = performance.now() + SPREAD.glide + 50;
  }
  Object.assign(spread, { hub, room, scene: sceneText(homeScene(hub, layer)) });
}
