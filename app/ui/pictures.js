// ---- pictures and files in a message -----------------------------------------------------------
// A picture or a text file picked with a message box's +, pasted into it or dropped on it waits in it as a small preview
// and goes with the message. It is kept on the conversation's machine first and its hash is signed with the words, as
// the whiteboard's is.
//
// Both wait in one list, in the order they came, so everything here that speaks of pictures covers files too. What has a
// `name` is a file.
//
// The boxes are made again whenever something about them changes, so what waits in one is kept here, beside the words
// typed in it: by its conversation, by its room, or under one name for the bar's own box, whose pictures go to whoever is
// picked at Send.

const TALK_BOX = "talk";
const ROOM_BOX = "room:";
/** What a room's box is kept by. */
const roomBox = (room) => `${ROOM_BOX}${room.id}`;
/** The most pictures and files one message takes, together. */
const PICTURES_MOST = 4;
// How a pasted picture is sent. Claude refuses a side over 2000 px once a session holds more than 20 pictures, and 3 MB
// fits the 4 MB a machine keeps and the 8 MB the Task Hub carries. What is redrawn stays PNG, so the words in a screenshot
// stay sharp, unless that is larger still.
const PASTED = { side: 2000, types: ["image/png", "image/jpeg"], png: true };

// A text file is at most what a machine keeps and the Task Hub carries, counted in UTF-8, which it is sent as.
const FILE_BYTES = 4 * 1024 * 1024;
// The control characters no text file has: all but the tab, the line feed, the form feed, the carriage return and the
// escape of a coloured log. A machine checks the same.
const NOT_TEXT = /[\u0000-\u0008\u000b\u000e-\u001a\u001c-\u001f\u007f-\u009f]/;
/** The most of a file its sheet shows, in characters. */
const FILE_SHOWN = 200_000;

const boxPictures = new Map();
let picturesPasted = 0;

/** What a box is kept by: a new conversation's goes on as the box of the one it became. */
const boxOf = (box) => madeFrom.get(box) ?? box;
/** The pictures and files waiting in a box, oldest first. Each has its `url` once it is read, and `ready` is done by then. */
const picturesIn = (box) => boxPictures.get(boxOf(box)) ?? [];

function setPictures(box, pictures) {
  if (pictures.length) boxPictures.set(boxOf(box), pictures); else boxPictures.delete(boxOf(box));
  paintPictures(box);
}

/** A box's pictures go on in another, as its words do. */
function movePictures(from, to) {
  const waiting = boxPictures.get(from);
  if (!waiting) return;
  boxPictures.delete(from);
  boxPictures.set(to, [...(boxPictures.get(to) ?? []), ...waiting].slice(0, PICTURES_MOST));
}

/** Pictures waiting in boxes that are gone. `here` says whether a conversation still is. */
function dropGonePictures(here) {
  const stays = (box) => box === TALK_BOX || (box.startsWith(ROOM_BOX) ? !rooms.list || rooms.list.some((room) => roomBox(room) === box) : here(box));
  for (const box of boxPictures.keys()) if (!stays(box)) boxPictures.delete(box);
}

/** The row of what waits in a box, above the words. It is painted alone, so typing is never disturbed. */
function picturesRow(box) {
  const row = h("div", { class: "box-pictures", role: "group", "aria-label": "Pictures and files", "data-box": box });
  fillPictures(row);
  return row;
}

function fillPictures(row) {
  const { box } = row.dataset;
  const pictures = picturesIn(box);
  row.hidden = !pictures.length;
  const remove = (picture) => h("button", {
    class: "box-picture-remove", "aria-label": `Remove ${picture.name ?? "picture"}`,
    onClick: () => {
      setPictures(box, picturesIn(box).filter((one) => one !== picture));
      backToWords(row.closest(".chatbar"));
    },
  }, icon("close", 12));
  // One still being read has nothing to show yet, so it can't be opened.
  const preview = (picture) => (picture.url ? h("button", {
    class: "box-picture-open", "data-action": "open-waiting", "aria-label": "Open picture",
    onClick: () => openImage(waitingImage(picture), { among: picturesIn(box).filter((one) => !one.name && one.url).map(waitingImage) }),
  }, h("img", { src: picture.url, alt: "", draggable: "false" })) : null);
  replace(row, pictures.map((picture) => (picture.name
    ? h("div", { class: `box-file ${picture.url ? "" : "loading"}`, "data-picture": picture.id, "data-tip": picture.name }, h("span", { class: "box-file-name truncate" }, picture.name), remove(picture))
    : h("div", { class: `box-picture ${picture.url ? "" : "loading"}`, "data-picture": picture.id }, preview(picture), remove(picture)))));
}

/** A picture that waits in a box, for the viewer: no machine has it yet, so it brings itself. */
const waitingImage = (picture) => ({ id: `waiting-${picture.id}`, source: picture.url, name: "Picture" });

/** The next words, and the next paste, are for the box again. On a phone that would only bring the keyboard up. */
function backToWords(bar) {
  if (!state.phone) bar?.querySelector("textarea")?.focus({ preventScroll: true });
}

/** The rows of what waits in a box, wherever that box is on the page. */
const rowsOf = (box) => (box === TALK_BOX ? [talk.pictures] : [...document.querySelectorAll(".box-pictures")].filter((row) => boxOf(row.dataset.box) === boxOf(box))).filter(Boolean);

function paintPictures(box) {
  for (const row of rowsOf(box)) {
    fillPictures(row);
    const bar = row.closest(".chatbar");
    if (bar && box !== TALK_BOX) bar.classList.toggle("ready", hasToSend(box, bar.querySelector("textarea").value));
  }
  if (box === TALK_BOX) paintWbSend();
}

/** Whether a box has something to send: words, or pictures and files alone. */
const hasToSend = (box, words) => Boolean(words.trim()) || picturesIn(box).length > 0;

/** The words of a message that is pictures or files alone, or none when it has neither. */
function pictureWords(pictures) {
  const files = pictures.filter((picture) => picture.name).length;
  if (files && files < pictures.length) return "Look at these files.";
  const [one, several] = files ? ["Read this file.", "Read these files."] : ["Look at this picture.", "Look at these pictures."];
  return ["", one][pictures.length] ?? several;
}

/** Why "pictures", or "files", can't go to these conversations: the machine of one of them is from before them. A new
 *  conversation is asked once it is made. */
function picturesTooNewFor(cards, what = "pictures") {
  const older = cards.map((card) => cardNow(card.id) ?? card).find((card) => !isFresh(card.id) && !card[what]);
  return older ? needsNewerForPictures(targetOf(older).machineName, what) : null;
}

const needsNewerForPictures = (machineName, what = "pictures") => `${machineName} needs a newer Bridge Service for ${what}`;

/** Which of "pictures" and "files" are among these. */
const kindsOf = (pictures) => ["pictures", "files"].filter((what) => pictures.some((picture) => Boolean(picture.name) === (what === "files")));

/** Says so, before anything is sent, when what waits in a box can't go to all of these conversations. */
function picturesRefused(box, cards) {
  const why = kindsOf(picturesIn(box)).map((what) => picturesTooNewFor(cards, what)).find(Boolean);
  if (why) showError(why);
  return Boolean(why);
}

// ---- into a box: the +, a paste and a drop -------------------------------------------------------

/** Whether a file goes as a picture. Anything else is read as text, whatever its name says: an SVG is one to an agent. */
const isPicture = (file) => file.type.startsWith("image/") && file.type !== "image/svg+xml";

/**
 * Puts files into a box, however they came: pictures and text files, up to four in all. One that can't go is left out,
 * and the App says why. `cards` gives the conversations the box talks to, none for a room, whose machines are asked at
 * Send.
 */
function attach(box, files, cards) {
  const to = cards();
  const good = files.filter((file) => {
    const why = isPicture(file) ? picturesTooNewFor(to) : picturesTooNewFor(to, "files") ?? wrongSize(file);
    if (why) showError(why);
    return !why;
  });
  const room = PICTURES_MOST - picturesIn(box).length;
  if (good.length > room) showError(`At most ${PICTURES_MOST} pictures and files go with a message`);
  if (good.length && room > 0) setPictures(box, [...picturesIn(box), ...good.slice(0, room).map((file) => (isPicture(file) ? readPicture(file) : readFile(file)))]);
}

// One input opens the system's picker for every box. The boxes are made again while it is open, so whose + was pressed
// is kept here. It names no types: Android's picker would leave out what the system knows none for, such as source code.
let attaching = null;
const attachInput = h("input", {
  type: "file", id: "attach-input", multiple: "", hidden: true,
  onChange: () => {
    const files = [...attachInput.files];
    if (!attaching || !files.length) return;
    attach(attaching.box, files, attaching.cards);
    backToWords(rowsOf(attaching.box)[0]?.closest(".chatbar"));
  },
});
document.body.append(attachInput);

/** Left of the words: opens the system's picker at once. It is off while a recording is turned into text, as Replies is. */
function attachButton(box, cards, off = false) {
  return h("button", {
    class: "attach", "data-action": "attach", "aria-label": "Add pictures and files", "data-tip": "Pictures and files", disabled: off,
    onClick: () => {
      attaching = { box, cards };
      // The same file can be picked again.
      attachInput.value = "";
      attachInput.click();
    },
  }, icon("plus", 20));
}

/**
 * Ctrl+V in a message box. Words on the clipboard are pasted as ever, also when a picture lies beside them, as from a
 * table. Files alone wait in the box.
 */
function pastePictures(event, box, cards) {
  const clipboard = event.clipboardData;
  if (!clipboard || [...clipboard.types].includes("text/plain")) return;
  const files = [...clipboard.items].filter((item) => item.kind === "file").map((item) => item.getAsFile()).filter(Boolean);
  if (!files.length) return;
  event.preventDefault();
  attach(box, files, cards);
}

const dragsFiles = (event) => [...(event.dataTransfer?.types ?? [])].includes("Files");

/** Files dropped on a box's bar go into the box, and the bar has its ring while they are over it. Gives the bar. */
function takesDrops(bar, box, cards) {
  bar.addEventListener("dragover", (event) => {
    if (!dragsFiles(event)) return;
    event.preventDefault();
    event.dataTransfer.dropEffect = "copy";
    bar.classList.add("dropping");
  });
  bar.addEventListener("dragleave", (event) => { if (!bar.contains(event.relatedTarget)) bar.classList.remove("dropping"); });
  bar.addEventListener("drop", (event) => {
    bar.classList.remove("dropping");
    if (!dragsFiles(event)) return;
    event.preventDefault();
    attach(box, [...event.dataTransfer.files], cards);
    backToWords(bar);
  });
  return bar;
}

// A file dropped where nothing takes it does nothing: the web view would open it in place of the App.
document.addEventListener("dragover", (event) => {
  if (!dragsFiles(event) || event.defaultPrevented) return;
  event.preventDefault();
  event.dataTransfer.dropEffect = "none";
});
document.addEventListener("drop", (event) => { if (dragsFiles(event)) event.preventDefault(); });

/** What is on its way into a box: there at once, and shown when `read` gives its data URL, or gone from it with why not. */
function onItsWay(picture, read) {
  // Its box may be another's by the time it is read, or it may have gone with its message.
  const itsBox = () => [...boxPictures].find(([, pictures]) => pictures.includes(picture))?.[0];
  picture.ready = read.then((url) => {
    picture.url = url;
    if (itsBox()) paintPictures(itsBox());
  }, (error) => {
    picture.failed = error;
    const box = itsBox();
    if (!box) return;
    setPictures(box, picturesIn(box).filter((one) => one !== picture));
    showError(error);
  });
  return picture;
}

/** A picture on its way into a box, made to fit. */
const readPicture = (file) => onItsWay({ id: ++picturesPasted, url: null, failed: null }, fittedPicture(file, PASTED).then(({ url }) => url));

/** A text file on its way into a box, by its name. */
const readFile = (file) => onItsWay({ id: ++picturesPasted, name: file.name || "file", url: null, failed: null }, textUrl(file));

/** Why a file can't go for its size, or null. `size` is what it has as text, once that is known. */
function wrongSize(file, size = file.size) {
  if (size > FILE_BYTES) return `${file.name} is larger than 4 MB.`;
  return size ? null : `${file.name} is empty.`;
}

/** A file as a data URL of its text in UTF-8, or why it can't be one. */
async function textUrl(file) {
  const unread = `${file.name} could not be read.`;
  const text = textOf(new Uint8Array(await file.arrayBuffer().catch(() => { throw unread; })));
  if (text === null) throw `${file.name} can't be sent. Pictures and text files can.`;
  const utf8 = new Blob([text], { type: "text/plain" });
  const why = wrongSize(file, utf8.size);
  if (why) throw why;
  return new Promise((done, fail) => {
    const reader = new FileReader();
    reader.onload = () => done(reader.result);
    reader.onerror = () => fail(unread);
    reader.readAsDataURL(utf8);
  });
}

/** The text a file's bytes are, or null when they are none. Older Windows programs, and Excel for its CSV, write it in
 *  Windows' own letters and don't say so. */
function textOf(bytes) {
  const decoded = (encoding, fatal = false) => new TextDecoder(encoding, { fatal }).decode(bytes);
  let text;
  if (bytes[0] === 0xff && bytes[1] === 0xfe) text = decoded("utf-16le");
  else if (bytes[0] === 0xfe && bytes[1] === 0xff) text = decoded("utf-16be");
  else if (bytes.includes(0) || String.fromCharCode(...bytes.subarray(0, 5)) === "%PDF-") return null;
  else {
    try { text = decoded("utf-8", true); } catch { text = decoded("windows-1252"); }
  }
  return NOT_TEXT.test(text) ? null : text;
}

// ---- with a message ------------------------------------------------------------------------------

/** Takes what waits in a box out of it, to go with a message. */
function takePictures(box) {
  const pictures = picturesIn(box);
  if (pictures.length) setPictures(box, []);
  return pictures;
}

/** Pictures whose message could not be sent wait in the box again, before any pasted since. */
function putPicturesBack(box, pictures) {
  const good = pictures.filter((picture) => !picture.failed);
  if (good.length) setPictures(box, [...good, ...picturesIn(box)].slice(0, PICTURES_MOST));
}

// One upload at a time to each machine, however many of its agents a message goes to: the Task Hub holds 32 MB waiting
// for one.
const uploading = new Map();

function oneUpload(machineId, upload) {
  const mine = (uploading.get(machineId) ?? Promise.resolve()).then(upload);
  uploading.set(machineId, mine.catch(() => {}));
  return mine;
}

/** Done once a message's pictures are all read, or throws why one can't be. */
async function picturesRead(pictures) {
  await Promise.all(pictures.map((picture) => picture.ready));
  const failed = pictures.find((picture) => picture.failed);
  if (failed) throw failed.failed;
}

/** A file as a machine takes it. */
const fileData = (file) => ({ name: file.name, data: file.url.slice(file.url.indexOf(",") + 1) });

/** A picture as a machine takes it. */
function pictureData(picture) {
  const [head, data] = picture.url.split(",");
  return { media_type: head.slice(5).split(";")[0], data };
}

/** Remembers a picture just sent as this device's own, so it is not fetched back to be shown. */
function ownPicture(id, picture) {
  for (const which of ["thumb", "display", "original"]) imagesSeen.set(`${id}:${which}`, { source: picture.url, original: true });
}

/** Keeps a message's pictures and files on its conversation's machine, once they are read, and gives the hashes it is signed with. */
async function picturesKept(card, pictures) {
  if (!pictures.length) return [];
  const missing = kindsOf(pictures).find((what) => !card[what]);
  if (missing) throw needsNewerForPictures(targetOf(card).machineName, missing);
  await picturesRead(pictures);
  return oneUpload(card.machine_id, async () => {
    const hashes = [];
    for (const picture of pictures) hashes.push((await keptPicture(`/v1/cards/${card.id}`, picture)).sha256);
    return hashes;
  });
}

/** Sends one picture or file to be kept with the conversation at `path`. The machine works its hash out. */
async function keptPicture(path, picture) {
  if (picture.name) return api("POST", `${path}/files`, fileData(picture));
  const kept = await api("POST", `${path}/pictures`, pictureData(picture));
  ownPicture(kept.id, picture);
  return kept;
}

// ---- in a conversation and in a room -------------------------------------------------------------

/** A picture on its way. */
const sendingThumb = (picture) => h("div", { class: `image-thumb ${picture.url ? "" : "loading"}` }, picture.url ? h("img", { src: picture.url, alt: "", draggable: "false" }) : null);

/** A picture that was sent: small, and full screen once pressed, among those `among` gives. `wanted` says whether it is still on screen. */
function sentThumb(image, wanted, among) {
  const thumb = imageThumb(image, among, null);
  waitForThumbs([{ image, thumb, wanted }]);
  return thumb;
}

/** Pictures and files of a message on its way, under its words, grey as they are until its machine has it. */
const sendingPictures = (pictures) => pictures.map((picture) => h("div", { class: `message image you ${picture.name ? "" : "pasted"} follows sending`, "data-role": "image", role: "group", "aria-label": "You", "aria-busy": "true" },
  picture.name ? fileTag(picture) : sendingThumb(picture)));

/** A picture the user sent with a message, on their side. */
const pastedImage = (image, wanted, among) => h("div", { class: "message image you pasted follows", "data-role": "image", role: "group", "aria-label": "You" }, sentThumb(image, wanted, among));

/** A file the user sent, as its name. A press opens one that is on its machine, which has the id of who it is kept with. */
function fileTag(file) {
  const name = h("span", { class: "image-name truncate" }, file.name);
  return file.card_id
    ? h("button", { class: "image-tag file", "data-action": "open-file", "data-file": file.id, "data-tip": file.name, "aria-label": `Open ${file.name}`, onClick: () => openFile(file) }, name)
    : h("div", { class: "image-tag file" }, name);
}

/** A file the user sent with a message, on their side. */
const sentFile = (file) => h("div", { class: "message image you follows", "data-role": "image", role: "group", "aria-label": "You" }, fileTag(file));

/** What a file kept on a machine says. One that went with a room's post is asked for by the room's id. */
async function fileText(file) {
  const { data } = await invoke("sent_file_get", { card: file.card_id, id: file.id });
  return new TextDecoder().decode(Uint8Array.from(atob(data), (letter) => letter.charCodeAt(0)));
}

/** Shows a file the user sent, as the text it is and nothing else. */
async function openFile(file) {
  const view = h("div", { class: "file-sheet" }, h("span", { class: "state muted loading", role: "status" }, "Loading"));
  const notice = h("div", { class: "notice", id: "file-notice", role: "alert", hidden: true });
  openSheet(file.name, view, notice, h("div", { class: "sheet-actions" }, h("button", { class: "btn", id: "file-close", onClick: closeSheet }, "Close")));
  try {
    const text = await fileText(file);
    replace(view, h("pre", { id: "file-view", class: "selectable" }, text.slice(0, FILE_SHOWN)),
      text.length > FILE_SHOWN ? h("p", { class: "muted small" }, "Only the beginning is shown") : null);
  } catch (error) {
    replace(view);
    showNotice(notice, error);
  }
}

/** The pictures that went with a room's post, by the room's id: any machine of the room may have them. */
const picturesOf = (room, post) => (post.pictures ?? []).map((id) => ({ id, card_id: room.id, name: "Picture", pasted: true }));

/** The pictures of a room's post, under its words, and then its files. */
function postPictures(room, post) {
  const onScreen = () => shownRoom()?.id === room.id;
  const among = () => (room.posts ?? []).flatMap((one) => picturesOf(room, one));
  const going = post.going ?? [];
  const shown = post.sending
    ? [...going.filter((one) => !one.name).map(sendingThumb), ...going.filter((one) => one.name).map(fileTag)]
    : [...picturesOf(room, post).map((image) => sentThumb(image, onScreen, among)),
      ...(post.files ?? []).map(({ id, name }) => fileTag({ id, name, card_id: room.id }))];
  return shown.length ? h("div", { class: "room-pictures", role: "group", "aria-label": "Pictures and files" }, shown) : null;
}
