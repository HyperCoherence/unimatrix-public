# The Board

**Board**, in the sidebar after Decisions and in a phone's tab bar, holds each project's cards of work. Pick the project from the switcher at the top.

There are five columns:

- **Ideas** — raw notes only.
- **To do** — briefed work ready to schedule or run.
- **Next** — cards queued for the next task run.
- **In progress** — currently running.
- **Done** — completed work.

## How it works

- **Cards and notes:** **New card** creates a card in Ideas or To do with a title and first note. Open a card's sheet to add more notes—typed, or spoken with **Speak** (transcribed locally on the machine like voice messages).
- **Briefs:** pressing **Brief it** on an Idea asks the project's machine to write a structured brief from your notes and moves the card to **To do**.
  - The machine writes briefs read-only in the project folder using Opus 5.5 through Claude Code (leaving no session behind), falling back to Codex and then Gemini if an earlier agent is unavailable or out of usage. A timeout does not fall over, and failures explain why on the card.
  - In **To do** and **Next**, adding another note automatically updates the brief. The sheet shows *Writing the brief* while running.
- **Moving cards:** on desktop, drag cards between and within columns; on any device, use **Move to** inside a card's sheet.
  - **Next** accepts only cards that have a brief.
  - Dragging an Idea directly into **To do** triggers brief generation automatically.
  - **In progress** can only be entered via **Start** or by pressing **Proceed** on a conversation plan.
- **Proceed integration:** any plan you Proceed on in a conversation automatically appears as a card in **In progress** (named after the conversation, with the plan as its brief) linked back to the conversation, moving to **Done** or returning to **To do** with the outcome.
- **Start:** move one or more briefed cards into **Next** (by dragging or via **Add to Next**), then press **Start** at the top of Next.
  - All cards in **Next** launch together as one task in a single conversation, carrying out their briefs immediately without pausing for a second plan.
  - Cards move to **In progress** showing live agent activity. The agent moves each card to **Done** as it completes it; any remaining In progress cards move to **Done** together when the run finishes with file changes.
  - Cards added to **Next** while a run is active wait for the next **Start**. Each Start runs in its own conversation and modifies the folder in turn.
- **Starting once:** cards can only start once. The machine verifies the signed Start request and refuses duplicate starts from any App or agent, as well as any card whose brief changed or was added to Next after you pressed Start. If a run fails, is stopped, or is refused, its cards return to **To do** with the reason; starting them again resumes the same conversation. **Open** jumps straight to the conversation.
- **Later:** inside a conversation, pressing **Later** beside Cancel and Proceed saves the plan as a **To do** card (named after the plan's first line) and notifies the agent.

## Card history and session linkage

Deleting a card or clearing **Done** archives it into card history instead of erasing it, preserving its title, brief, notes, whether it was completed or deleted, when that happened, and every UniMatrix conversation and agent session that executed it.

- Open **History** in the sidebar (or under **More** on a phone) and switch to **Cards** to browse completed and deleted cards across projects, jump straight to their executing conversations with **Open**, **Restore** a card back to the board, or **Delete permanently**.
- Conversations started from **Next**, **Proceed**, or **Scheduled** automatically link to their cards. When an agent finishes a card using `board_update` with `lane: "done"` (or `link_session: true`), its executing conversation and session are recorded on the card as well.

## Agent board tools

Every conversation run by the Bridge Service has built-in board tools: `board_list`, `board_history`, `board_read`, `board_add`, `board_update`, and `board_start`.

- `board_history` lists completed and archived cards for the project newest first (filterable by `status` — `completed`, `deleted`, or `all` — and text `query`), with completion timestamps and executing conversation/session links.
- `board_read` reads active or archived cards, including timestamps, linked executing sessions, the latest outcome summary, and (with `messages: true`) the executing conversation's messages.
- `board_add` and `board_update` modify only the board, never the project files, so agents can use them immediately—including during read-only planning. Notes added by an agent trigger brief generation just like yours.
- `board_start` always prompts you with a one-time confirmation (never *Always*). Your signed **Allow** starts the exact cards shown.
- Terminal sessions (Claude Code, Codex, and Gemini) get the exact same tools once the `unimatrix` MCP server is added (see [Agents in a terminal](secrets.md#agents-in-a-terminal)). Each call uses the session's working folder (matching the deepest registered project folder; unregistered or ambiguous folders are refused). From a terminal, `board_start` posts a confirmation to the session's conversation and waits up to 5 minutes for your **Allow**, then starts the cards in a Bridge-managed conversation.

## Where the board lives

Each project's board is stored on that project's own machine alongside its conversations (`/v1/projects/<project>/tasks`). The Task Hub never sees your cards or briefs.
