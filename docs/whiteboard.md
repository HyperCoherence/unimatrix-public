# The whiteboard

Every conversation has a whiteboard, kept on its machine, a project's Director's too. The owner draws, writes and pastes on it in the App, and sends it to the agent with a message. The agent looks at it and draws back. Every picture the agent shows lands on the whiteboard with a number, and the conversation names the picture by that number. The App and the Bridge Service both need 0.7.0 for it. A machine on an older Bridge Service keeps the old picture strip.

## In the App

**Whiteboard** sits under Board in the side menu, and under **More** on a phone. It shows the board of the conversation the bar talks to. The picker in its heading picks another.

- **Pages:** a board has pages, numbered in the order they were made. **New**, at the right end of the heading, starts a blank one, or goes to the last page while that is blank. With two or more, `‹ 2 / 3 ›` beside it turns them. No page is deleted.
- **DELETE** empties the page on screen at once. One **Undo** brings everything back as it was, the agent's pieces too. The page stays, blank.
- **The page in front:** the machine keeps one page in front, where the agent looks and draws. A person brings a page to the front by starting it, drawing on it or sending it. Looking back only reads: it moves nothing for the agent or for another App. An App showing the page in front turns when another comes to the front, once no picture is open full screen; one turned to another page stays there.
- **Each page is its own:** its drawing, its Undo and Redo, and where it was scrolled to.
- **Tools:** select, pen, text, arrow, box, ellipse and eraser, four colours, a picture from a file, undo, redo and **Fit**. Each tool is a Lucide icon with a tooltip.
- **Moving around:** with the select tool a drag moves the board, wherever it begins, unless that is on something picked up. With any tool so do the wheel, two fingers, and a drag with the middle button or with Space held. A pinch zooms, and so does the wheel with Ctrl.
- **Picking something up:** holding a piece for 400 ms with the select tool picks it up, whoever drew it, and the same press can go on and move it. A tap does too on anything but a picture. A tap on the empty board, Escape, another tool or another page lets go.
  - **Picked up,** it has a dashed outline with a handle on each corner. A drag on it moves it, and a corner resizes it in its proportions. Delete takes it off, and a colour colours what a person drew.
  - **What lies on a picture belongs to it:** marks wholly on it, or outside it by at most 20 units or a sixteenth of its long side, whichever is more, move, scale and go with it. With several pictures there it is the topmost one's, and one a mark only lies beside comes after those it touches. `marksOn` in `whiteboard.js` alone decides this, by where they lie: nothing is kept of it.
  - **Covered:** what is laid where a picture over it would hide it comes to the top, with its marks.
  - One **Undo** takes back a move, a resize or a deletion, marks and all.
- **The eraser** rubs out marks and never a picture. A tap with it on a picture, where no mark is, takes the picture off with its marks.
- **Pasting and dropping:** text becomes words on the board, and a picture becomes a picture. A picture over 3 MB or 2400 px is made smaller as JPEG first, since the Task Hub carries 8 MB.
- **The agent's pieces** are violet, and its pictures carry their number on a violet badge.
- **Tapping a picture** with the select tool always opens it full screen, also when it is picked up, and previous and next go through the pictures on the page. Zooming in brings the original. A picture that is one of a choice also has **Pick**, which sends "Picked 3: caption".
- **Draw**, beside Pick in a picture's full-screen view, draws on that picture with the pen, an arrow or a box in the four colours. **Done** ends it.
  - **The marks on a picture** show there, the agent's too as they come. A stroke is as wide as on the board, but at least 2 px and at most 1/200 of the fitted picture's long side, however far one zooms in. Pictures opened from elsewhere, such as Files or the conversation, show no marks and have no Draw.
  - **While drawing,** one finger or the left button draws. Two fingers zoom and move, the wheel zooms, and a drag with the middle button or with Space held moves the picture. Nothing turns to another picture. On a phone the picture stays 28 px clear of both sides, where Android takes a swipe as Back. Points stay inside the picture, and an arrow or a box shorter than 12 px on screen is dropped.
  - **What is drawn** goes on the board at once as ordinary pieces, so the page goes with the next message. **Undo** there, or Ctrl+Z, takes back only what was drawn on the picture on screen since the view was opened. The board's own Undo and Redo hold these strokes too.
  - **Not there** on a board only to look at, with its machine offline, or once the picture has left the page.
- **Live updates:** while the page is open, it reads the board every 1.5 seconds. It asks with `since`, so an unchanged board answers with its revision alone, and the agent's pieces appear as it draws them.

**Sending.** Anything sent from the bar while the whiteboard is on screen takes the page on screen along when it changed since it last went, or isn't the page in front: a typed message, a recording, or Send with an empty box, which sends "Look at the whiteboard." A blank page never goes. The page that went is in front from then on. It is taken as it was when Send was pressed, and drawn once more offscreen, with the long side at most 1600 px. It is PNG, or JPEG 0.9 above 3 MB. It is kept on the machine as a snapshot, and the message signs the snapshot's SHA-256 in `attachment_sha256`.

**In the conversation:**
- A board sent shows as a **Whiteboard** tag on the owner's side.
- Each picture the agent showed shows as its number. Pictures shown one after another are one group.
- A number opens the whiteboard on the page that picture is on, with the picture in view and outlined, but not picked up. Numbers run on across all pages, through New and DELETE. A picture that is on no page any more opens by itself.
- **Whiteboard** in the conversation's header opens its board.
- The thumbnail strip is gone for conversations whose machine keeps whiteboards.

## On the machine

`bridge/core/src/whiteboard.rs` keeps each board as `<data>/whiteboards/<card>.json`. It has a `rev`, which rises with every change to any page, the last picture number `numbered`, the last 20 snapshots sent, each with its page, and the page in front: its number `page` of `pages`, and its `pieces`. Every other page is put by as `<card>.<page>.json`. Each file is written whole to a new one, then renamed over the old one.

- **A board from before pages** is page 1 of 1. An older Bridge Service reads the page in front as the whole board.
- **What was taken off** a page is kept with it as `removed`, so a piece an undo puts back by its id is whose it was, with its number. The oldest go first when the page has no room for them, so they never make it full.
- **At most 200 pages.** Past that, New is refused, and says to clear one.
- **A page that cannot be read** is an error, never a blank page.
- **Pieces** have an `id`, a `kind` and `by` (`you` or `agent`). Each kind has its own fields:
  - `ink`, `line`, `arrow`: points, at most 5,000 in one `ink`, after which the App goes on with a new one;
  - `box`, `ellipse`: `x`, `y`, `w`, `h`;
  - `text`: also `text`;
  - `picture`: also `image`, `number`, `caption`, `choice`;
  - `svg`: also `svg`, the agent's only, at most 256 KB.

  Every field is checked, and anything else is dropped.
- **The App's changes** are operations, `put` and `remove`, applied in order. The last change to a piece wins. If any operation is refused, none is kept.
- **What stays fixed:** a piece keeps its kind, who made it, and a picture's image, number and choice. The App cannot draw SVG or claim the agent drew something. The agent changes and removes only its own pieces.
- **The first read** makes the board from the pictures shown in the conversation so far, numbered in order.

| Route | |
|---|---|
| `GET /v1/cards/{card}/whiteboard` | A page: `{rev, page, pages, front, pieces}`. The one the body's `page` names, the one the picture numbered `picture` is on, or the one in front. `{rev}` alone when the body's `since` is the board's revision |
| `POST /v1/cards/{card}/whiteboard` | `{base, page, ops}`: the App's changes to a page, the one in front without `page`. `{new: true}`: a blank page. Both bring the page to the front and answer it |
| `POST /v1/cards/{card}/whiteboard/pictures` | `{media_type, data}`: a picture put on the board, at most 4 MB, kept with the conversation's images |
| `POST /v1/cards/{card}/whiteboard/snapshot` | The same for the page sent with a message, with its `page` and `rev`. Brings it to the front, and answers its `sha256` with `rev`, `page`, `pages` and `front` |

- **Answered apart:** the two uploads are answered on their own, like image fetches (`carries_image`), and the App waits up to three minutes for them.
- **Members:** whoever may talk in a conversation may draw on its board.
- **A Director started over:** after [Move to History](director.md#in-the-app), a Director's fresh conversation has an empty board. The old one's is kept with its conversation and can be read, but what would change it is refused with 409.
- **Older machines:** `/v1/about` says `"whiteboard": true`, and every conversation but a room's carries `whiteboard: true`. An App sends a board only to a conversation that says so. A Director's card says `whiteboard: true` too, but on a Bridge Service built before a Director had a whiteboard it says false, and the App's page tells the owner that machine needs a newer Bridge Service for a Director's whiteboard.
- **Machines from before pages:** their answer has no `pages`, so the App shows DELETE alone, and names no page in what it asks. An App from before pages names none either, so it sees and draws on the page in front.
- **Checking a sent board:** a message naming a board the machine does not keep is refused with 409. One that it keeps adds an `image` message with `whiteboard: true`, which Files leaves out. The agent gets one line before the listening note: "(The whiteboard went with this message: call whiteboard_look to see it.)" On a board of several pages it names the page.
- **Pictures pasted into a message** go the same way, and beside a board: a message is signed with at most five hashes, four pictures and a board. The App keeps each first with `POST /v1/cards/{card}/pictures` (`{media_type, data}`, at most 4 MB, answers `{id, sha256}`), which any conversation takes that carries `pictures: true`. The id is the first 16 bytes of the hash, so a hash that has a picture under its id is a picture, and any other is a board. It adds an `image` message with `whiteboard: true` and `pasted: true`, so whatever leaves a sent board out leaves it out too. The agent gets "(A picture went with this message: call picture_look with "<id>" to see it.)", one line for all of them, and `picture_look` answers with that one picture, from the agent's own conversation alone.
- **Text files sent with a message** go as pictures do, and count among the four. The App keeps each first with `POST /v1/cards/{card}/files` (`{name, data}`, the text in base64, at most 4 MB, answers `{id, sha256, name}`), which any conversation takes that carries `files: true`, and reads one back with `GET /v1/cards/{card}/files/{id}`. Both are answered apart, as the uploads above are. The hash is taken over the file's clean name, a line break and its content, so the name is signed too. It adds an `image` message with `whiteboard: true`, `file: true` and the file's name. The agent gets "(A file went with this message, "notes.txt": call file_read with "<id>" to read it.)", and `file_read` gives it in pages, or with `find` the lines that hold some words, from the agent's own conversation alone.

## The agent's tools

Three tools, answered by the Bridge Service itself:

- **`whiteboard_look`** gives the last snapshot sent, as an image, and the pieces on the board now as text: each one's id, kind, who drew it, where it is, its words or picture number, and for a mark the picture it is at. Every picture is listed, and the last 200 of the other pieces.

  A picture is too small to read in the snapshot. With `picture`, its number or its id in that list, the answer is that one picture instead, sharp, whichever page it is on. A pasted picture has no number, so its id opens it. It comes from the conversation's own images, and the board counts as it is now, not as last sent.
  - **The marks at it** are drawn on it by the Bridge Service, and listed with their places in the picture's pixels, all pen strokes in one line. Words, SVG drawings and a mark beside the picture are only listed.
  - **A mark is at a picture** when it lies over it and touches it, or the board around it by at most 20 units or a sixteenth of its long side, whichever is more, as in the App. A line or an arrow counts by its ends. `marked` in `whiteboard.rs` alone decides this.
  - **Size:** with nothing to draw and at most 2400 px, the kept file goes unchanged. Otherwise the picture is made at most 2400 px long and goes as PNG, or JPEG 0.9 above 3 MB.
  - **One that can't be decoded** goes as it is kept, with its marks only listed.
- **`whiteboard_edit`** has `add`, `change` and `remove`. `add` takes text, arrow or line (`from` and `to` are `[x, y]` or a piece's id), box, ellipse, ink, svg, or a picture from a file (`path`, `caption`), which is numbered. A piece goes `under` or `beside` another, or under everything.
- **`whiteboard_choices`** puts 2 to 8 pictures with captions in a row of their own, numbered, for **Pick**.

Each takes a `page`, the one in front without it. On a board of several pages, `whiteboard_look` says which page it shows, which is in front, and which was last sent when that is another. The agent never brings a page to the front. Pictures it shows go on the page in front, in rows of four, or under everything where the next place in the row is taken.

Text, captions and SVG pass through the secret masking. Each picture placed is also an `image` message with its `number`, so the conversation names it. `show_image` places its picture as the next number too.

**Where agents find them:**
- **The conversation's own server.** Every agent the Bridge Service runs finds them on its conversation's own MCP server, `unimatrix-bridge` at `/mcp/<conversation token>`, or at `/mcp` with the token as `Authorization: Bearer`. The token is on no command line, since anyone on the computer may read one.
  - **Claude Code** gets it from its MCP config file, one per conversation in the Bridge Service's data folder, which only its owner reads. Its `decide()` allows the tools before Proceed.
  - **Codex** gets it with `-c mcp_servers.unimatrix-bridge.url=…/mcp` and `bearer_token_env_var=UNIMATRIX_CONVERSATION_TOKEN`, a variable it leaves out of its shells. The values have no quotes, which `cmd.exe` could change when Codex is a `.cmd` shim; Codex takes a value that isn't TOML as a string. Its `mcpServer/elicitation/request` for the tools is accepted.
  - **Gemini** already takes the Bridge Service's tools from that server, named `unimatrix-bridge-<8 hex>`, its own per process ([Gemini](agy.md)), and its leave for these tools is given at once.
- **An agent in a terminal** finds them on the `unimatrix` server with a `folder` argument. Its conversation is found as a secret's is.

## Measured with each agent program

These were measured with an 800×500 test picture, then a full-size 1600×1000 PNG of 3.97 MB, by asking each program what it saw.

| Route | Program | Result |
|---|---|---|
| HTTP MCP tool returning image content | Claude Code 2.1.347, Opus | saw it; sends `server/discover` first, then `initialize` |
| The same, on `app-server` with `-c mcp_servers.<name>.url` | Codex 0.177.4 | saw it, after an `mcpServer/elicitation/request` with `_meta.codex_approval_kind = "mcp_tool_call"` |
| `dynamicTools` result with `inputImage` | Codex 0.177.4 | did not see it, twice |
| HTTP MCP through ACP `session/new` | Gemini `agy` 1.5.20 | saw it, after `session/request_permission` |

WebKit (WKWebView on macOS 27.2.1) drew a PNG and an SVG `data:` picture on a canvas without tainting it. `toDataURL` made a PNG in 13 ms, and a 1600×1000 board drew in 59 ms. WebP export falls back to PNG.

The live tests `live_claude_looks_at_and_writes_on_the_whiteboard`, `live_codex_…` and `live_gemini_…` (`cargo test -p unimatrix-bridge-core -- --ignored looks_at_and_writes`) send each program an all-red board. Each answered "Red" and wrote it on the board. `live_claude_director_looks_at_and_writes_on_the_whiteboard`, `live_codex_director_…` and `live_gemini_director_…` do the same with the project's Director, which also asks nothing and changes no file.

## What it doesn't do

- It takes pictures, not 3D models.
- **Pick** sends the agent a message. It is not a question the conversation waits on.
- The machine makes no picture of the board itself: the agent sees the last board sent, plus the pieces as text.
- Rooms have no whiteboard.
- An agent can't start a page, and nobody can delete one.
