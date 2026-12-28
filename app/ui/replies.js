// ---- saved replies ---------------------------------------------------------------------
// Words the user sends often, kept on this device and picked from beside Send in every message box.
// A pick puts them in the box, after anything already typed, and the user sends them as they would
// their own. Settings adds, changes and removes them.

const REPLIES_STORE = "unimatrix.replies";

const DEFAULT_REPLIES = [{
  id: "go-deeper",
  title: "Go deeper",
  text: "I want a deeper version of this task, not a bigger one. Before rewriting it: (1) say what a top professional in this field would do here that I’m not asking for; (2) name the rawest material they would start from instead of what has already been digested for me; (3) name the specific methods and tools they would use; (4) say what, other than you or me, would show the result is right. Then rewrite my prompt to ask for exactly that.",
}];

/** The replies kept on this device. Until the list is first changed, the built-in ones; a list emptied stays empty. */
function savedReplies() {
  try {
    const kept = localStorage.getItem(REPLIES_STORE);
    if (kept === null) return DEFAULT_REPLIES;
    const list = JSON.parse(kept);
    return Array.isArray(list) ? list.filter((reply) => reply && reply.id && reply.title && typeof reply.text === "string") : DEFAULT_REPLIES;
  } catch {
    return DEFAULT_REPLIES;
  }
}

function keepReplies(list) {
  try { localStorage.setItem(REPLIES_STORE, JSON.stringify(list)); } catch (error) { toast(error); }
}

/** Beside Send: the saved replies, to put one in `box`. */
function repliesButton(box, id) {
  const button = h("button", {
    class: "replies", id, "aria-label": "Saved replies", "aria-haspopup": "menu", disabled: box.readOnly,
    onClick: () => openReplies(button, box),
  }, "Replies");
  return button;
}

function openReplies(button, box) {
  openMenu(button, [
    ...savedReplies().map((reply) => ({
      label: reply.title, id: `reply-${reply.id}`, attributes: { "data-reply": reply.id, "data-tip": reply.text },
      onSelect: () => insertReply(box, reply.text),
    })),
    { label: "Edit replies", id: "edit-replies", action: true, onSelect: editReplies },
  ], { label: "Saved replies" });
}

/**
 * Puts a reply in the box, after what is typed there, as typing would: the box's own handler keeps the
 * draft, fits its height and readies Send. A box made again while the menu was open is found by its id.
 * On a phone the box is not focused, so the keyboard stays down and Send is one press away.
 */
function insertReply(box, text) {
  const target = box.isConnected ? box : document.getElementById(box.id) ?? box;
  if (target.readOnly) return;
  const typed = target.value.replace(/\s+$/, "");
  target.value = typed ? `${typed}\n\n${text}` : text;
  target.dispatchEvent(new Event("input", { bubbles: true }));
  const end = target.value.length;
  target.setSelectionRange(end, end);
  target.scrollTop = target.scrollHeight;
  if (!state.phone) target.focus({ preventScroll: true });
}

function editReplies() {
  showSettings("general");
  requestAnimationFrame(() => document.getElementById("reply-settings")?.scrollIntoView({ block: "center" }));
}

/** In Settings: each reply by its title, to change or remove, and Add. */
function repliesGroup() {
  return h("div", { class: "group", id: "reply-settings" },
    settingRow("Replies", h("button", { class: "btn", id: "add-reply", onClick: () => openReply() }, "Add")),
    savedReplies().map((reply) => namedRow(reply.title, { "data-reply": reply.id, "data-tip": reply.text },
      h("button", { class: "btn", "data-action": "edit", "aria-label": `Edit ${reply.title}`, onClick: () => openReply(reply) }, "Edit"),
      h("button", {
        class: "link-btn remove", "data-action": "remove", "aria-label": `Remove ${reply.title}`,
        onClick: () => confirmSheet({
          title: `Remove “${reply.title}”?`, confirm: "Remove", id: "remove-reply",
          onConfirm: () => { keepReplies(savedReplies().filter((kept) => kept.id !== reply.id)); paintMain(false); },
        }),
      }, "Remove"))));
}

/** A reply to write, or one to change: its title, as the menu shows it, and the words it puts in the box. */
function openReply(reply = null) {
  const ready = () => { save.disabled = !title.value.trim() || !text.value.trim(); };
  const title = h("input", { id: "reply-title", value: reply?.title ?? "", placeholder: "Title", "aria-label": "Title", maxlength: "60", onInput: ready });
  const text = h("textarea", { id: "reply-text", rows: "8", value: reply?.text ?? "", placeholder: "Reply", "aria-label": "Reply", onInput: ready });
  const save = h("button", {
    class: "btn primary", id: "save-reply", disabled: !reply,
    onClick: () => {
      if (save.disabled) return;
      const entry = { id: reply?.id ?? `reply-${Date.now().toString(36)}`, title: title.value.trim(), text: text.value.trim() };
      const list = savedReplies();
      keepReplies(reply ? list.map((kept) => kept.id === reply.id ? entry : kept) : [...list, entry]);
      closeSheet();
      paintMain(false);
    },
  }, "Save");
  openSheet(reply ? reply.title : "New reply", h("div", { class: "reply-form" }, title, text),
    h("div", { class: "sheet-actions" },
      h("button", { class: "btn", id: "reply-cancel", onClick: closeSheet }, "Cancel"),
      save));
}
