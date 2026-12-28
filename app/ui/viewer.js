// ---- a picture, full screen ------------------------------------------------------------------
// The one viewer of every picture in the App, on a phone and a desktop alike: the picture fills the whole App, on black,
// and the controls over it fade. Previous and next go through the pictures of the place it was opened from.
//
// It is a `.scrim` on the body, as an open sheet is, so Escape, Back, the page behind it and the whiteboard's keys treat it
// as one. Turning changes the picture in place, so one Back always leaves.

/** How long the controls stay without a touch, a movement of the mouse or a key. */
const VIEWER_RESTS_MS = 3000;
/** How long a tap waits for a second one, which makes it a double tap. */
const VIEWER_TAP_MS = 250;
/** The black between a picture and the one that takes its place, in pixels. */
const VIEWER_GAP = 24;
const VIEWER_SLIDE = { duration: 280, easing: "cubic-bezier(0.2, 0.8, 0.2, 1)" };
// A picture's copies, the better ones later, and the long side a machine cuts the first two to.
const COPY_RANK = ["thumb", "display", "original"];
const COPY_SIDE = { thumb: 256, display: 1600 };
/** How wide a stroke on a picture is on screen, in pixels: at least this, and at most this part of the fitted picture's long side. */
const VIEWER_STROKE = { least: 2, part: 1 / 200 };
/** How long an arrow or a box is at least, and how far a picture one draws on stays clear of the controls, in pixels. */
const VIEWER_SHORTEST = 12;
const VIEWER_CLEAR = 10;
/** How far it stays clear of both sides of a phone, in pixels: Android takes a stroke begun there as Back. */
const VIEWER_SIDE = 28;

/** What one draws with here, as it was last chosen, apart from the whiteboard's own choice. */
const viewerInk = { tool: "pen", color: WB_INKS[2] };

/** The viewer that is open, or null. */
let viewer = null;

/**
 * Opens a picture over the whole App. `among` is the pictures of the place it was opened from, in the order shown there;
 * one that isn't among them, or is the only one, has nothing to turn to. From Files it also leads to the conversation it
 * was shown in.
 *
 * A picture's copies are read by its `id` and `card_id`, or it brings itself as `source`, as one does that waits in a
 * message box. One of a choice on a whiteboard brings its own `pick`, which is what Pick does. One on a whiteboard says
 * what it is there, `on`: the id of its `piece`, and the page, `at`. What is drawn on it shows, and one can draw on it.
 */
function openImage(image, { among = [], fromFiles = false } = {}) {
  if (viewer) leaveViewer(viewer);
  // One picture can be on a whiteboard twice, each with its own marks.
  const own = (one) => one.on?.piece ?? one.id;
  const listed = [...new Map(among.map((one) => [own(one), one])).values()];
  const found = listed.findIndex((one) => own(one) === own(image));
  const items = (found < 0 ? [image] : listed).map((one) => ({
    image: one, copy: null, img: null, size: null, failed: null, reading: null, asking: false,
    slide: h("div", { class: "image-slide" }), frame: h("div", { class: "image-frame" }),
    marks: one.on ? h("canvas", { class: "image-marks", "aria-hidden": "true" }) : null,
  }));
  const several = items.length > 1;
  const turner = (id, glyph, label, step) => h("button", { class: "viewer-button", id, "aria-label": label, "data-tip": label, onClick: () => turnViewer(v, step) }, icon(glyph, 22));
  const conversation = fromFiles ? h("button", {
    class: "viewer-button word", id: "image-conversation",
    onClick: async () => {
      conversation.disabled = true;
      await openCard(onViewer(v).image.card_id, { failed: (error) => { if (!v.gone) showNotice(v.notice, error); }, opening: closeSheet });
      conversation.disabled = false;
    },
  }, "Conversation") : null;
  const v = viewer = {
    items, at: Math.max(0, found), conversation,
    view: h("div", { class: "image-view", id: "image-view" }),
    notice: h("div", { class: "notice", id: "image-notice", role: "alert", hidden: true }),
    name: h("div", { class: "viewer-text truncate", id: "image-name" }),
    pick: h("span", { class: "viewer-pick" }),
    caption: h("div", { class: "viewer-caption", id: "image-caption" }, h("span")),
    previous: several ? turner("image-previous", "back", "Previous picture", -1) : null,
    place: several ? h("span", { class: "viewer-text", id: "image-place", role: "status" }) : null,
    next: several ? turner("image-next", "forward", "Next picture", 1) : null,
    // The screen, the room there is on it for the picture, and how it lies in it: how many times its fitted size it is, and
    // how far its middle is from the middle of the room.
    surface: [0, 0], room: { top: 0, width: 0, height: 0 }, zoom: { scale: 1, x: 0, y: 0 }, zoomedAt: 0,
    // On a whiteboard: Draw, its tools and its Undo, whether one draws now, and the stroke in hand. What was drawn since
    // the viewer opened, each with the picture it is on. Whether Space is held, and the next frame that paints the marks.
    draw: null, tools: null, undo: null, drawing: false, stroke: null, drawn: [], space: false, painting: null,
    // The pointers on the picture, what one of them or two do there, and a tap that waits for a second one.
    pointers: new Map(), hand: null, pinch: null, tap: null,
    // Every finger that is down, on a control too. Whether the mouse was used last, and where it was.
    fingers: new Set(), mouse: matchMedia("(hover: hover)").matches, mouseAt: null, opened: performance.now(), pressed: false,
    // The pictures beside the one on screen while it turns, and their motion.
    beside: [], slides: [], resting: 0, gone: false, events: new AbortController(), sizes: null, leaves: null,
  };
  if (items.some(({ marks }) => marks)) makeDrawing(v);
  v.top = h("div", { class: "viewer-top" },
    h("button", { class: "viewer-button", id: "image-close", "aria-label": "Close", "data-tip": "Close", onClick: closeSheet }, icon("close", 22)),
    v.name, h("div", { class: "viewer-end" }, conversation, v.pick, v.draw));
  v.foot = h("div", { class: "viewer-foot" }, v.caption, several ? h("div", { class: "viewer-turns", role: "group", "aria-label": "Pictures" }, v.previous, v.place, v.next) : null);
  v.root = h("div", { class: "scrim", id: "image-viewer", role: "dialog", "aria-modal": "true", tabindex: "-1", "data-count": items.length },
    v.view, v.notice, v.top, v.foot, v.tools);
  openLayer(v.root);
  v.root.focus({ preventScroll: true });
  v.surface = [v.root.clientWidth, v.root.clientHeight];
  measureRoom(v);
  followViewer(v);
  // Back and another sheet take it off the page without a word, so its leaving is seen on the page itself.
  v.leaves = new MutationObserver(() => { if (!v.root.isConnected) leaveViewer(v); });
  v.leaves.observe(document.body, { childList: true });
  // Turned, or in a window of another size, the same picture is there at its fitted size.
  v.sizes = new ResizeObserver(() => {
    const surface = [v.root.clientWidth, v.root.clientHeight];
    if (!v.root.isConnected || surface.join() === v.surface.join()) return;
    v.surface = surface;
    measureRoom(v);
    restPicture(v);
    layPicture(v, onViewer(v));
  });
  v.sizes.observe(v.root);
  showPicture(v, v.at);
  wakeViewer(v);
}

/** Lets go of all the viewer held once it has left the page, whichever way it left. */
function leaveViewer(v) {
  if (v.gone) return;
  v.gone = true;
  clearTimeout(v.resting);
  clearTimeout(v.tap?.timer);
  v.events.abort();
  v.leaves.disconnect();
  v.sizes.disconnect();
  if (viewer === v) viewer = null;
  // Left behind the lock, whose bars are back already, it held the layout alone.
  if (!wholeScreen.page) followLayout();
}

/** The picture on screen. */
const onViewer = (v) => v.items[v.at];
const copyRank = (copy) => COPY_RANK.indexOf(copy);
/** Whether a picture is there to be looked at: a copy better than its thumbnail. */
const pictureShown = (item) => copyRank(item.copy) >= copyRank("display");
/** Whether the copy on screen was cut to size, so the picture itself may have more pixels than it. */
const cutCopy = ({ copy, img }) => copy !== "original" && Math.max(img.naturalWidth, img.naturalHeight) >= COPY_SIDE[copy];

// ---- the pictures ------------------------------------------------------------------------------

/** Puts the picture at `at` on screen, at its fitted size. With `step` it slides in from that side, from where a finger left it. */
function showPicture(v, at, { step = 0, from = 0 } = {}) {
  const left = step ? onViewer(v) : null;
  restPicture(v);
  v.at = at;
  const item = onViewer(v);
  for (const { marks } of v.items) marks?.removeAttribute("id");
  if (item.marks) item.marks.id = "image-marks";
  // Only the ones beside it are kept ready. The others are read again from what this run of the App holds.
  v.items.forEach((one, index) => {
    if (Math.abs(index - at) < 2) return;
    Object.assign(one, { copy: null, img: null, size: null, failed: null });
    if (one.marks) Object.assign(one.marks, { width: 0, height: 0 });
    replace(one.slide);
  });
  item.failed = null;
  replace(v.view, item.slide);
  layPicture(v, item);
  showNotice(v.notice, "");
  nameViewer(v);
  if (left && !lessMotion.matches) {
    const away = step * (v.surface[0] + VIEWER_GAP);
    slideViewer(v, [{ node: v.view, from: from + away, to: 0 }, { node: besideViewer(v, left), from, to: -away }]);
  }
  const neighbours = () => [v.items[at + 1], v.items[at - 1]].filter(Boolean);
  for (const one of [item, ...neighbours()]) beginPicture(v, one);
  readViewed(v, item).then(() => {
    if (v.gone || onViewer(v) !== item) return;
    if (item.failed) {
      placePicture(v, { scale: 1, x: 0, y: 0 });
      showNotice(v.notice, item.failed);
      paintDrawing(v);
      wakeViewer(v);
    } else restViewer(v);
    for (const one of neighbours()) readViewed(v, one);
  });
}

/** Turns to the previous picture or the next, if there is one. */
function turnViewer(v, step, from = 0) {
  if (v.items[v.at + step]) showPicture(v, v.at + step, { step, from });
}

/** The words over the picture, and what can be done with it. */
function nameViewer(v) {
  const { image } = onViewer(v);
  const name = image.number ? `Picture ${image.number}` : image.name || "Image";
  v.name.textContent = name;
  v.root.setAttribute("aria-label", name);
  v.root.dataset.at = v.at + 1;
  v.caption.firstChild.textContent = image.caption ?? "";
  v.caption.hidden = !image.caption;
  replace(v.pick, image.pick ? h("button", { class: "viewer-button word primary", id: "wb-pick", onClick: image.pick }, "Pick") : null);
  if (v.conversation) {
    for (const name of ["data-tip", "aria-description"]) {
      if (image.conversation) v.conversation.setAttribute(name, image.conversation); else v.conversation.removeAttribute(name);
    }
  }
  if (v.place) {
    v.place.textContent = `${v.at + 1} / ${v.items.length}`;
    v.place.setAttribute("aria-label", `${v.at + 1} of ${v.items.length}`);
    v.previous.disabled = v.at === 0;
    v.next.disabled = v.at === v.items.length - 1;
  }
  paintDrawing(v);
  // A control that had the focus may be off now, or gone.
  const active = document.activeElement;
  if (active?.disabled || !v.root.contains(active)) v.root.focus({ preventScroll: true });
}

/** Shows what is here of a picture already, until its display copy is: its thumbnail, else that it is on its way. */
function beginPicture(v, item) {
  const { id, source } = item.image;
  if (item.img || source || imagesSeen.has(`${id}:display`)) return;
  const thumb = imagesSeen.get(`${id}:thumb`);
  if (thumb) takeCopy(v, item, thumb.original ? "original" : "thumb", thumb.source).catch(() => {});
  else replace(item.slide, h("span", { class: "state muted loading", role: "status" }, "Loading"));
}

/** Reads a picture's display copy. Done once it is there, or `failed` says why it can't be. */
function readViewed(v, item) {
  if (pictureShown(item)) return Promise.resolve();
  const read = async () => {
    const { image } = item;
    item.failed = null;
    try {
      const shown = image.source ? { source: image.source, original: true } : await imageSource(image, "display");
      await takeCopy(v, item, shown.original ? "original" : "display", shown.source);
      // A thumbnail that could not be shown before can be now.
      const thumb = document.getElementById(`image-thumb-${image.id}`);
      if (thumb?.classList.contains("failed")) showThumb(thumb, shown.source, image);
    } catch (error) {
      if (item.copy === "original") return;
      Object.assign(item, { failed: error, copy: null, img: null, size: null });
      replace(item.slide);
    }
  };
  item.reading ??= read().finally(() => { item.reading = null; });
  return item.reading;
}

/** Zooming in brings the original, in the place of the copy on screen. When it can't be read that copy stays, and the next zoom tries again. */
async function readOriginal(v, item) {
  if (item.copy === "original" || item.asking) return;
  item.asking = true;
  try {
    await takeCopy(v, item, "original", (await imageSource(item.image, "original")).source);
  } catch {} finally { item.asking = false; }
}

/** Puts a copy of a picture in its place once it can be drawn, unless a better one is there by then. */
async function takeCopy(v, item, copy, source) {
  const img = await loadedImage(source);
  if (v.gone || copyRank(copy) <= copyRank(item.copy)) return;
  Object.assign(img, { alt: item.image.caption || item.image.name || "Image", draggable: false, decoding: "sync" });
  img.dataset.copy = copy;
  Object.assign(item, { copy, img, failed: null });
  replace(item.frame, img);
  replace(item.slide, item.frame, item.marks);
  layPicture(v, item);
  if (item === onViewer(v)) paintDrawing(v);
}

/** Gives a picture its fitted size: the whole of it, as large as there is room for, and a small one at most twice its pixels. */
function layPicture(v, item) {
  if (!item.img) return;
  const { naturalWidth, naturalHeight } = item.img;
  const { top, width, height } = v.room;
  // A thumbnail says nothing of how large the picture is, only that it is larger.
  const most = item.copy === "thumb" && cutCopy(item) ? Infinity : 2;
  const by = Math.min(width / naturalWidth, height / naturalHeight, most);
  const before = item.size;
  const size = item.size = { width: naturalWidth * by, height: naturalHeight * by };
  Object.assign(item.frame.style, {
    width: `${size.width}px`, height: `${size.height}px`, left: `${(v.surface[0] - size.width) / 2}px`, top: `${top + (height - size.height) / 2}px`, transform: "",
  });
  followMarks(v);
  if (item !== onViewer(v)) return;
  // Another copy came while it is zoomed: it stays as large on screen as it was.
  if (before && v.zoom.scale !== 1) for (const zoom of [v.zoom, v.pinch?.zoom]) if (zoom) zoom.scale *= before.width / size.width;
  placePicture(v, v.zoom, v.view.classList.contains("glide"));
}

// ---- turning -----------------------------------------------------------------------------------

/** Puts a picture beside the one on screen, for as long as it turns. */
function besideViewer(v, item) {
  const node = h("div", { class: "image-view", "aria-hidden": "true" }, item.slide);
  v.view.after(node);
  v.beside.push(node);
  return node;
}

/** Slides the picture on screen and those beside it to where they end, and leaves the one on screen alone there. */
function slideViewer(v, parts) {
  v.slides = parts.map(({ node, from, to }) => {
    node.style.transform = `translateX(${to}px)`;
    return node.animate([{ transform: `translateX(${from}px)` }, { transform: `translateX(${to}px)` }], VIEWER_SLIDE);
  });
  v.slides[0].onfinish = () => stopTurning(v);
}

/** The picture on screen in its place, with none beside it. */
function stopTurning(v) {
  for (const slide of v.slides) slide.cancel();
  for (const node of v.beside) node.remove();
  Object.assign(v, { slides: [], beside: [] });
  v.view.style.transform = "";
}

/** The picture on screen in its place, at its fitted size and in nobody's hand. */
function restPicture(v) {
  stopTurning(v);
  dropViewerHand(v);
  placePicture(v, { scale: 1, x: 0, y: 0 });
}

/** Lets go of whatever the pointers have in hand. A stroke that isn't finished is gone. */
function dropViewerHand(v) {
  v.pointers.clear();
  Object.assign(v, { hand: null, pinch: null, stroke: null });
}

/** A finger begins to turn: the pictures on either side come in beside the one on screen. */
function startSwipe(v, hand) {
  hand.sides = [-1, 1].filter((step) => v.items[v.at + step]).map((step) => {
    const item = v.items[v.at + step];
    layPicture(v, item);
    return { node: besideViewer(v, item), from: step * (v.surface[0] + VIEWER_GAP) };
  });
}

/** The pictures follow the finger. With none on that side the one on screen gives a little. */
function swipeViewer(v, hand, moved) {
  hand.off = v.items[v.at - Math.sign(moved)] ? moved : moved / 4;
  v.view.style.transform = `translateX(${hand.off}px)`;
  for (const { node, from } of hand.sides) node.style.transform = `translateX(${from + hand.off}px)`;
}

/** The finger lets go: past a fifth of the width or on a quick flick it turns, else everything springs back. */
function endSwipe(v, hand, event) {
  const off = hand.off ?? 0;
  const step = -Math.sign(off);
  // How fast it moved in the end, in pixels a millisecond, toward the side it went to.
  const [first] = hand.trail.filter(([at]) => event.timeStamp - at < 100);
  const last = hand.trail.at(-1);
  const speed = first && last[0] > first[0] ? -step * (last[1] - first[1]) / (last[0] - first[0]) : 0;
  const turns = event.type !== "pointercancel" && speed > -0.4 && (Math.abs(off) > v.surface[0] / 5 || speed > 0.5);
  if (turns && v.items[v.at + step]) { turnViewer(v, step, off); return; }
  if (lessMotion.matches) { stopTurning(v); return; }
  slideViewer(v, [{ node: v.view, from: off, to: 0 }, ...hand.sides.map(({ node, from }) => ({ node, from: from + off, to: from }))]);
}

// ---- zooming -----------------------------------------------------------------------------------

/** The room for the picture: the whole screen, or what the controls leave of it while one draws, so all of it can be reached. */
function measureRoom(v) {
  const top = v.drawing ? v.top.getBoundingClientRect().bottom + VIEWER_CLEAR : 0;
  const end = v.drawing ? v.tools.getBoundingClientRect().top - VIEWER_CLEAR : v.surface[1];
  const side = v.drawing && state.session?.mobile ? VIEWER_SIDE : 0;
  v.room = { top, width: Math.max(1, v.surface[0] - side * 2), height: Math.max(1, end - top) };
}

const roomMiddle = ({ room }) => room.top + room.height / 2;
/** Where a pointer is, from the middle of the picture's room. */
const viewerSpot = (v, event) => [event.clientX - v.surface[0] / 2, event.clientY - roomMiddle(v)];

/** Lays the picture on screen as `zoom` says, held at its edges. With `glide` it moves there. */
function placePicture(v, zoom, glide = false) {
  const { size, frame } = onViewer(v);
  const held = (way, length, room) => {
    const most = Math.max(0, (length * zoom.scale - room) / 2);
    return Math.max(-most, Math.min(most, way));
  };
  v.zoom = { scale: zoom.scale, x: held(zoom.x, size?.width ?? 0, v.room.width), y: held(zoom.y, size?.height ?? 0, v.room.height) };
  v.root.classList.toggle("zoomed", v.zoom.scale > 1);
  v.view.classList.toggle("glide", glide);
  frame.style.transform = v.zoom.scale === 1 ? "" : `translate(${v.zoom.x}px, ${v.zoom.y}px) scale(${v.zoom.scale})`;
  followMarks(v);
}

/** The width of the whole screen, in times the fitted size: what a long screenshot is read at. */
const fullWidth = (v, item) => v.surface[0] / item.size.width;

/** Zooms so that what lay under `about`, when the picture lay as `from` says, is under `to`. */
function zoomViewer(v, scale, { about, to = about, from = v.zoom, least = 1, glide = false }) {
  const item = onViewer(v);
  if (!item.img) return;
  // Four times fitted or twice its pixels, whichever is more. How many it has a cut copy can't say. It may be larger already
  // when its room became smaller, and stays so.
  const most = Math.max(4, 2 * item.img.naturalWidth / item.size.width, cutCopy(item) ? fullWidth(v, item) : 0, from.scale);
  const next = Math.max(least, Math.min(most, scale));
  const by = next / from.scale;
  placePicture(v, { scale: next, x: to[0] - (about[0] - from.x) * by, y: to[1] - (about[1] - from.y) * by }, glide);
  if (next <= 1) return;
  // The steps of one pinch, or of one turn of the wheel, are one zoom.
  const now = performance.now();
  if (now - v.zoomedAt > 400) readOriginal(v, item);
  v.zoomedAt = now;
}

/** A double tap or a double-click: large about that point, and back again. */
function toggleZoom(v, about) {
  const item = onViewer(v);
  if (!item.img) return;
  if (v.zoom.scale > 1) placePicture(v, { scale: 1, x: 0, y: 0 }, true);
  else zoomViewer(v, Math.max(2.5, fullWidth(v, item)), { about, glide: true });
}

/** How far apart the two fingers are, and the middle between them. */
function pinchOf(v) {
  const [[ax, ay], [bx, by]] = [...v.pointers.values()];
  return { distance: Math.hypot(ax - bx, ay - by) || 1, middle: [(ax + bx) / 2, (ay + by) / 2] };
}

// ---- fingers, the mouse and keys ------------------------------------------------------------------

/** Listens for as long as the viewer is open. What ends or leaves the picture is heard on the whole window. */
function followViewer(v) {
  const { root } = v;
  const { signal } = v.events;
  const onControl = (event) => Boolean(event.target.closest?.("button, #image-tools"));
  root.addEventListener("pointerdown", (event) => viewerDown(v, event, onControl(event)));
  addEventListener("pointermove", (event) => viewerMove(v, event), { signal });
  addEventListener("pointerup", (event) => viewerUp(v, event), { signal });
  addEventListener("pointercancel", (event) => viewerUp(v, event), { signal });
  root.addEventListener("dblclick", (event) => { if (v.mouse && !v.drawing && !onControl(event)) toggleZoom(v, viewerSpot(v, event)); });
  root.addEventListener("wheel", (event) => {
    event.preventDefault();
    // A trackpad's pinch comes as the wheel with Ctrl, in small steps.
    const step = Math.max(-0.25, Math.min(0.25, -event.deltaY * (event.ctrlKey ? 0.01 : 0.002)));
    zoomViewer(v, v.zoom.scale * Math.exp(step), { about: viewerSpot(v, event), glide: !event.ctrlKey && Math.abs(event.deltaY) >= 50 });
  }, { passive: false });
  // A Mac's web view tells of a trackpad's pinch in its own way. Fingers on a screen are pointers already.
  let pinched = 1;
  root.addEventListener("gesturestart", (event) => { event.preventDefault(); pinched = v.zoom.scale; });
  root.addEventListener("gesturechange", (event) => {
    event.preventDefault();
    if (!v.fingers.size) zoomViewer(v, pinched * event.scale, { about: viewerSpot(v, event) });
  });
  // The web view's own menu takes the release of the button with it. A finger held still while one draws gets none.
  root.addEventListener("contextmenu", (event) => {
    if (v.drawing) event.preventDefault();
    else if (v.mouse) dropViewerHand(v);
  });
  // A press leaves the focus on the viewer itself, so the controls fade and the arrow keys turn.
  root.addEventListener("mousedown", (event) => { event.preventDefault(); root.focus({ preventScroll: true }); });
  // The tap that opened it, such as on the whiteboard, ends in a click where a control may be by now.
  root.addEventListener("click", (event) => {
    if (!event.detail || v.pressed || performance.now() - v.opened > 700) return;
    event.preventDefault();
    event.stopPropagation();
  }, true);
  // Before Tab is taken to a control, which has to be there by then.
  addEventListener("keydown", (event) => {
    wakeViewer(v);
    if (v.drawing) { drawingKey(v, event); return; }
    const step = { ArrowLeft: -1, ArrowRight: 1 }[event.key];
    if (!step || event.ctrlKey || event.metaKey || event.altKey || event.shiftKey) return;
    event.preventDefault();
    turnViewer(v, step);
  }, { capture: true, signal });
  addEventListener("keyup", (event) => { if (event.code === "Space") v.space = false; }, { signal });
}

function viewerDown(v, event, onControl) {
  v.pressed = true;
  v.mouse = event.pointerType === "mouse";
  if (!v.mouse) { v.fingers.add(event.pointerId); restViewer(v); }
  // While one draws, the middle button moves the picture, and so does any drag with Space held.
  const moves = v.drawing && (event.button === 1 || (event.button === 0 && v.space));
  if (onControl || (event.button !== 0 && !moves) || v.pointers.size > 1) return;
  // A pointer the system has already let go of cannot be held.
  try { v.root.setPointerCapture(event.pointerId); } catch {}
  stopTurning(v);
  const at = viewerSpot(v, event);
  v.pointers.set(event.pointerId, at);
  const { tap } = v;
  clearTimeout(tap?.timer);
  v.tap = null;
  if (v.pointers.size === 2) {
    Object.assign(v, { hand: null, stroke: null, pinch: { ...pinchOf(v), zoom: { ...v.zoom } } });
    followMarks(v);
    return;
  }
  if (v.drawing && !moves) { beginStroke(v, event); return; }
  const second = Boolean(tap) && Math.hypot(at[0] - tap.at[0], at[1] - tap.at[1]) < 48;
  v.hand = { at, zoom: { ...v.zoom }, does: null, second, began: event.timeStamp, trail: [] };
}

function viewerMove(v, event) {
  const mouse = event.pointerType === "mouse";
  if (mouse) {
    // The web view also tells of a mouse that lies still, when the page changes under it.
    const was = v.mouseAt;
    v.mouseAt = [event.clientX, event.clientY];
    if (was ? was.join() !== v.mouseAt.join() : event.movementX || event.movementY) { v.mouse = true; wakeViewer(v); }
  }
  if (!v.pointers.has(event.pointerId)) return;
  if (mouse && !event.buttons) { viewerUp(v, event); return; }
  const at = viewerSpot(v, event);
  v.pointers.set(event.pointerId, at);
  if (v.pinch) {
    const { distance, middle, zoom } = v.pinch;
    const now = pinchOf(v);
    zoomViewer(v, zoom.scale * now.distance / distance, { about: middle, to: now.middle, from: zoom, least: 0.6 });
    return;
  }
  if (v.stroke) { carryStroke(v, event); return; }
  const { hand } = v;
  if (!hand) return;
  let [x, y] = [at[0] - hand.at[0], at[1] - hand.at[1]];
  if (!hand.does) {
    if (Math.hypot(x, y) < (mouse ? 3 : 9)) return;
    hand.does = v.zoom.scale > 1 ? "drag" : !mouse && !v.drawing && Math.abs(x) > Math.abs(y) ? "swipe" : "nothing";
    // It sets out from here, so nothing jumps.
    hand.at = at;
    [x, y] = [0, 0];
    if (hand.does === "swipe") startSwipe(v, hand);
  }
  if (hand.does === "drag") placePicture(v, { scale: v.zoom.scale, x: hand.zoom.x + x, y: hand.zoom.y + y });
  if (hand.does === "swipe") {
    hand.trail.push([event.timeStamp, x]);
    swipeViewer(v, hand, x);
  }
}

function viewerUp(v, event) {
  if (v.fingers.delete(event.pointerId)) restViewer(v);
  if (!v.pointers.delete(event.pointerId)) return;
  if (v.pinch) {
    v.pinch = null;
    if (v.zoom.scale < 1.02) placePicture(v, { scale: 1, x: 0, y: 0 }, true);
    // The finger that stays drags the picture on.
    const [at] = v.pointers.values();
    v.hand = at ? { at, zoom: { ...v.zoom }, does: v.zoom.scale > 1 ? "drag" : "nothing" } : null;
    return;
  }
  if (v.stroke) { endStroke(v, event); return; }
  const { hand } = v;
  v.hand = null;
  if (hand?.does === "swipe") endSwipe(v, hand, event);
  if (!hand || hand.does || v.drawing || event.type !== "pointerup" || event.pointerType === "mouse" || event.timeStamp - hand.began > 500) return;
  if (hand.second) { toggleZoom(v, hand.at); return; }
  v.tap = { at: hand.at, timer: setTimeout(() => { v.tap = null; tapViewer(v); }, VIEWER_TAP_MS) };
}

// ---- drawing on a picture of the whiteboard ---------------------------------------------------------
// What is drawn here are pieces of the board as any other, on the page the picture is on. So they are there once the
// viewer is left, the agent's marks show here as they come, and the page goes with the next message.

/** A picture's piece on its page of the whiteboard as it is now, or null once it has left the page, and for a picture from elsewhere. */
function pieceOf({ image: { on } }) {
  return (on && on.at.pieces.find((piece) => piece.id === on.piece)) || null;
}

/** Whether a picture can be drawn on: it is on its page still, its machine answers, and the board isn't only to look at. */
function drawable(item) {
  if (!pieceOf(item)) return false;
  const { card: id } = item.image.on.at;
  const card = state.cards.find((one) => one.id === id);
  return Boolean(card) && machineOnline(card.machine_id) && !wbClosed(id);
}

/** Draw, and the tools that take the foot's place while one draws: some of the board's own. */
function makeDrawing(v) {
  const choose = (change) => () => { Object.assign(viewerInk, change); paintDrawing(v); };
  const tools = WB_TOOLS.filter(([name]) => ["pen", "arrow", "box"].includes(name)).map(([name, glyph, tip]) => h("button", {
    class: "wb-tool", id: `image-${name}`, "data-tool": name, "aria-label": tip, "data-tip": tip, onClick: choose({ tool: name }),
  }, icon(glyph, 20)));
  const inks = WB_INKS.map((color, index) => h("button", {
    class: "wb-ink", id: `image-ink-${index}`, "data-ink": color, "aria-label": WB_INK_NAMES[index], "data-tip": WB_INK_NAMES[index], style: `--ink: ${color}`, onClick: choose({ color }),
  }));
  v.draw = h("button", { class: "viewer-button word", id: "image-draw", hidden: true, onClick: () => drawOnViewer(v, !v.drawing) }, "Draw");
  v.undo = h("button", { class: "wb-tool", id: "image-undo", "aria-label": "Undo", "data-tip": "Undo", onClick: () => undoDrawn(v) }, icon("undo", 20));
  v.tools = h("div", { class: "viewer-foot", hidden: true },
    h("div", { class: "wb-tools", id: "image-tools", role: "toolbar", "aria-label": "Drawing tools" }, tools, h("span", { class: "wb-rule" }), inks, h("span", { class: "wb-rule" }), v.undo));
}

/** Draw and its tools as they are now. A picture that can't be drawn on any more is one to look at again. */
function paintDrawing(v) {
  if (!v.draw) return;
  const item = onViewer(v);
  const open = drawable(item);
  if (v.drawing && !(open && item.img)) { drawOnViewer(v, false); return; }
  const tip = v.drawing ? "Done drawing" : "Draw on the picture";
  Object.assign(v.draw, { hidden: !open, disabled: !item.img, textContent: v.drawing ? "Done" : "Draw" });
  v.draw.classList.toggle("primary", v.drawing);
  for (const name of ["aria-label", "data-tip"]) v.draw.setAttribute(name, tip);
  v.pick.hidden = v.drawing;
  v.undo.disabled = !drawnHere(v).length;
  for (const node of v.tools.querySelectorAll("[data-tool], [data-ink]")) {
    const on = node.dataset.tool === viewerInk.tool || node.dataset.ink === viewerInk.color;
    node.classList.toggle("active", on);
    node.setAttribute("aria-pressed", String(on));
  }
  // One of these may have had the focus. What has it outside the viewer, such as the App's lock, keeps it.
  const active = document.activeElement;
  if (v.root.contains(active) && (active.disabled || active.closest("[hidden]"))) v.root.focus({ preventScroll: true });
}

/** Begins to draw, or is done with it. A zoomed picture stays as it lies on screen, and one at its fitted size gets the room there is now. */
function drawOnViewer(v, on) {
  stopTurning(v);
  dropViewerHand(v);
  Object.assign(v, { drawing: on, space: false });
  v.root.classList.toggle("drawing", on);
  v.foot.hidden = on;
  v.tools.hidden = !on;
  paintDrawing(v);
  const middle = roomMiddle(v);
  measureRoom(v);
  v.zoom.y += middle - roomMiddle(v);
  v.view.classList.remove("glide");
  layPicture(v, onViewer(v));
  if (v.zoom.scale < 1) placePicture(v, { scale: 1, x: 0, y: 0 });
  wakeViewer(v);
}

/** The whiteboard changed, or its machine came or went, which an open picture follows. */
function refreshDrawing() {
  if (!viewer) return;
  paintDrawing(viewer);
  followMarks(viewer);
}

/** Paints the marks with the next frame, and with every one after it for as long as the picture glides. */
function followMarks(v) {
  v.painting ??= requestAnimationFrame(() => {
    v.painting = null;
    if (v.gone) return;
    const shown = v.items.filter(({ marks }) => marks?.isConnected);
    for (const item of shown) paintMarks(v, item);
    if (shown.some(({ frame }) => frame.getAnimations().length)) followMarks(v);
  });
}

/**
 * Paints what belongs to a picture where it lies on screen now, and the stroke in hand. The canvas is as large as the
 * screen and not as the picture, so a mark is as sharp zoomed in, and no wider.
 */
function paintMarks(v, { image, img, size, frame, marks }) {
  const room = marks.getBoundingClientRect();
  const ratio = window.devicePixelRatio || 1;
  const [width, height] = [Math.round(room.width * ratio), Math.round(room.height * ratio)];
  if (marks.width !== width || marks.height !== height) Object.assign(marks, { width, height });
  const g = marks.getContext("2d");
  g.setTransform(1, 0, 0, 1, 0, 0);
  g.clearRect(0, 0, width, height);
  const picture = img && pieceOf({ image });
  if (!picture) return;
  const box = frame.getBoundingClientRect();
  const across = box.width / picture.w, down = box.height / picture.h;
  g.setTransform(across * ratio, 0, 0, down * ratio, (box.left - room.left - picture.x * across) * ratio, (box.top - room.top - picture.y * down) * ratio);
  const most = Math.max(size.width, size.height) * VIEWER_STROKE.part;
  // On screen a stroke is as wide as on the board, by the fitted size, within these bounds.
  const wide = (piece) => Math.max(VIEWER_STROKE.least, Math.min(most, (piece.size || 3) * size.width / picture.w));
  const pieces = marksOn(picture, image.on.at.pieces);
  if (v.stroke && image === onViewer(v).image) pieces.push(v.stroke.piece);
  for (const piece of pieces) drawPiece(g, ["text", "svg"].includes(piece.kind) ? piece : { ...piece, size: wide(piece) / across }, across);
}

/** Where a pointer is on a picture, by its place on the board and held inside it, and whether it is `inside` by itself. */
function spotOn(v, picture, event) {
  const box = onViewer(v).frame.getBoundingClientRect();
  const parts = [(event.clientX - box.left) / box.width, (event.clientY - box.top) / box.height];
  const [across, down] = parts.map((part) => Math.max(0, Math.min(1, part)));
  return { point: [round1(picture.x + across * picture.w), round1(picture.y + down * picture.h)], inside: across === parts[0] && down === parts[1] };
}

/** How far apart two points of a picture are on screen, in pixels. */
function apartOn(v, picture, [ax, ay], [bx, by]) {
  const box = onViewer(v).frame.getBoundingClientRect();
  return Math.hypot((bx - ax) * box.width / picture.w, (by - ay) * box.height / picture.h);
}

function beginStroke(v, event) {
  const picture = pieceOf(onViewer(v));
  if (!picture) return;
  const { point, inside } = spotOn(v, picture, event);
  const piece = { id: wbId(), kind: viewerInk.tool === "pen" ? "ink" : viewerInk.tool, by: "you", color: viewerInk.color, size: 3 };
  if (piece.kind === "box") Object.assign(piece, { x: point[0], y: point[1], w: 0, h: 0 });
  else piece.points = piece.kind === "ink" ? [point] : [point, point];
  v.stroke = { piece, from: point, to: point, inside };
  followMarks(v);
}

function carryStroke(v, event) {
  const { stroke } = v;
  const { piece, from } = stroke;
  const picture = pieceOf(onViewer(v));
  if (!picture) return;
  const { point, inside } = spotOn(v, picture, event);
  stroke.inside ||= inside;
  if (piece.kind === "ink") {
    if (apartOn(v, picture, piece.points.at(-1), point) < 1.5) return;
    stroke.piece = inkTo(piece, point, (full) => { if (stroke.inside) keepStroke(v, full); });
  } else if (piece.kind === "arrow") piece.points[1] = point;
  else {
    const [x, y] = from.map((one, index) => Math.min(one, point[index]));
    Object.assign(piece, { x, y, w: round1(Math.abs(point[0] - from[0])), h: round1(Math.abs(point[1] - from[1])) });
  }
  stroke.to = point;
  followMarks(v);
}

/** A finished stroke goes on the board at once. One that never came onto the picture, or is hardly one, is dropped. */
function endStroke(v, event) {
  const { piece, from, to, inside } = v.stroke;
  v.stroke = null;
  followMarks(v);
  const item = onViewer(v);
  const picture = pieceOf(item);
  if (event.type === "pointercancel" || !picture || !inside) return;
  if (piece.kind !== "ink" && apartOn(v, picture, from, to) < VIEWER_SHORTEST) return;
  keepStroke(v, piece);
}

function keepStroke(v, piece) {
  const { on } = onViewer(v).image;
  v.drawn.push({ on, id: piece.id });
  changeWb([{ op: "put", piece }], { at: on.at });
}

/** What was drawn on the picture on screen since the viewer opened and is there still, the last one last. */
function drawnHere(v) {
  const { on } = onViewer(v).image;
  return v.drawn.filter((one) => one.on === on && on.at.pieces.some((piece) => piece.id === one.id));
}

function undoDrawn(v) {
  const last = drawnHere(v).at(-1);
  if (!last) return;
  const { at } = last.on;
  takeBackWb(at, at.undo.find((step) => step.ops.some((op) => op.piece?.id === last.id)));
}

/** While one draws, Space held moves the picture, and Ctrl+Z is Undo. A control with the focus keeps its Space. */
function drawingKey(v, event) {
  if (event.code === "Space" && !document.activeElement?.closest("button")) {
    event.preventDefault();
    v.space = true;
  } else if ((event.ctrlKey || event.metaKey) && !event.shiftKey && event.key.toLowerCase() === "z") {
    event.preventDefault();
    undoDrawn(v);
  }
}

// ---- the controls, and their fading ----------------------------------------------------------------

/** Shows the controls, which rest again after a while. */
function wakeViewer(v) {
  v.root.classList.remove("still");
  restViewer(v);
}

/** Hides the controls once nothing has happened for `wait` ms, or as soon after that as nothing holds them. */
function restViewer(v, wait = VIEWER_RESTS_MS) {
  clearTimeout(v.resting);
  if (v.gone) return;
  v.resting = setTimeout(() => { if (viewerHeld(v)) restViewer(v, 400); else stillViewer(v); }, wait);
}

function stillViewer(v) {
  clearTimeout(v.resting);
  v.root.classList.add("still");
  hideTip();
}

/** A tap on the picture. */
function tapViewer(v) {
  if (v.root.classList.contains("still")) wakeViewer(v); else if (!viewerHeld(v)) stillViewer(v);
}

/** What keeps the controls there: drawing, a finger, the keyboard's focus or the mouse on one, or no picture to look at yet. */
function viewerHeld(v) {
  return v.drawing || v.fingers.size > 0 || !pictureShown(onViewer(v)) || Boolean(v.root.querySelector("button:focus-visible"))
    || (v.mouse && Boolean(document.querySelector("#image-viewer button:hover, #root .win-controls button:hover")));
}

// ---- the whole screen of a phone --------------------------------------------------------------------
// While a picture is open, Android's system bars are gone. The page grows by their room, so the one behind the picture keeps
// its size until they are back: a list read at its end would lose its place, and sideways a phone could get the desktop's layout.

/** How long the page behind is held after the bars were called back, if the window never tells by its size that they are. */
const BARS_BACK_MS = 500;

/**
 * What the phone was last told, and whether its answer is still on its way. `page` is there from before the bars go until they
 * are back: how the phone stood when the page behind was given its size, and the timer that lets go of it once they are called back.
 */
const wholeScreen = { told: null, asking: false, page: null };

const viewerOnPhone = () => Boolean(state.session?.mobile && viewer?.root.isConnected);
/** Whether the layout stays as it is for now, whatever size the window has. */
const layoutHeld = () => viewerOnPhone() || Boolean(wholeScreen.page);
/** Whether the phone stands upright, by its screen: a nearly square window can change its shape as the bars go. */
const upright = () => screen.orientation?.type.startsWith("portrait") ?? innerHeight >= innerWidth;

/**
 * Follows the viewer and the App's lock from here on, once the App knows what it runs on. The first call always goes out, as
 * off, so a page loaded again under an open picture never stays without bars.
 */
function watchWholeScreen() {
  new MutationObserver(fillScreen).observe(document.body, { childList: true });
  addEventListener("resize", followBars);
  screen.orientation?.addEventListener("change", followBars);
  fillScreen();
}

/** Has the bars go while a picture is open and the App isn't locked. One call at a time, as they can overtake each other on their way. */
function fillScreen() {
  const on = viewerOnPhone() && !isLocked();
  if (wholeScreen.asking || on === wholeScreen.told) return;
  if (on) holdPage();
  wholeScreen.asking = true;
  invoke("full_screen", { on }).catch(() => {}).then(() => {
    Object.assign(wholeScreen, { told: on, asking: false });
    if (!on && wholeScreen.page) wholeScreen.page.ending = setTimeout(freePage, BARS_BACK_MS);
    // What is wanted may have changed meanwhile.
    fillScreen();
  });
}

/** Gives the page behind the size it has now, unless it is held already. With the keyboard up its height changes anyway. */
function holdPage() {
  if (wholeScreen.page) {
    clearTimeout(wholeScreen.page.ending);
    wholeScreen.page.ending = null;
    return;
  }
  wholeScreen.page = { upright: upright(), ending: null };
  if (document.documentElement.classList.contains("keyboard")) return;
  const { width, height } = root.getBoundingClientRect();
  Object.assign(root.style, { width: `${width}px`, height: `${height}px` });
}

/** The window has another size, or the phone was turned: the bars are back, or the size the page is held at is no longer its own. */
function followBars() {
  const { page } = wholeScreen;
  if (page?.ending) freePage();
  else if (page && page.upright !== upright()) {
    page.upright = upright();
    Object.assign(root.style, { width: "", height: "" });
  }
}

function freePage() {
  clearTimeout(wholeScreen.page.ending);
  wholeScreen.page = null;
  Object.assign(root.style, { width: "", height: "" });
  followLayout();
}
