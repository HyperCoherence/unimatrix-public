# People and project access

The Bridge Service keeps the access list for its machine. An owner can manage it in the Bridge window or from their App, including on a server with no window. Each pairing belongs to one device. Someone who pairs both a phone and a laptop has two entries.

In the Bridge window, **People** lists owners first, followed by members. Each project lines up with its role. Open a member to change their name or several roles together. **Remove** here unpairs the device from the whole machine.

Under **Projects**, the People column counts devices, including owners. Hover for names and roles or open the count to see the list. Codex projects show **Owners only**. Switch the agent and save the project before inviting anyone.

## Roles

A member has one role on each project they were given:

| Role | What they may do |
| --- | --- |
| Plan | Talk and plan with the agent, answer its questions, and add, note and move board cards. Nothing on the machine changes without the owner. |
| Proceed | Also approve plans and start the cards in Next. The work runs as the owner's own Proceed does. On a project set to Auto-approve, the agent's commands then run without asking. |
| Proceed and Allow | Also allow what the agent asks to run. Never a secret. |

Whatever their role, these stay with the owner: answering a secret request, trusting a [project's own start-up commands](security.md#a-projects-own-start-up-commands), a Director's [decisions](director.md#decisions), the [check on a card](director.md#which-cards-it-runs-on-its-own) that lets a Director run it, Always, Schedule, Pause and Run now, Auto-approve, the agent program and model, rooms, terminals and sessions, and people. The machine refuses all of them from a member's App, and the App leaves them out.

Only Plan is a wall. With Proceed, the work a member approves runs as the owner's own user on that machine.

## Inviting someone

For your own device, choose **People** then **Pair my App** in the Bridge window. Enter the code from Home or Settings in your App and choose **Pair as owner**. A phone can scan the **Owner QR code** instead. **Everything** gives that device owner access to all projects and machine controls.

For a member, choose **People** then **Invite**. Enter their App code, optionally give them a name, and choose a role for each project they need. Projects start at **None**. The name is what the agent and conversations call them. Leave it empty to use the name from their App.

In either program, open a project and choose **Invite** under **People**. Pick a member who already has another project on the machine, or use an App code for a new device. The initial role is **Plan**. Select a member's role to change it or remove them from just this project. Removing their last project unpairs their App. Owners have access to every project and have no per-project role to edit.

**Before you share a project that has a [Director](director.md):** its Director may send an agent into another repository on the same computer without your check of that card. A card that someone with Plan wrote or changed needs your check in any case. This is on purpose.

The machine remembers an App whose last project you removed, or that you removed whole: [what it can still do](security.md#removing-a-device). An App that is still a member and is invited again has to bring the keys it had. With others it is refused until you remove it.

The App sends changes to the project's Bridge. On a phone, inviting someone or saving a nonempty set of roles needs the owner's fingerprint or PIN.

On a server, run `unimatrix-bridge-server pair <code> --project <name>=plan|proceed|allow [--name <name>]`. The `apps` command lists each App's projects and roles.

## What the machine checks

The machine decides, never the App. Every request a member's App sends goes through `member_gate` (`bridge/core/src/people.rs`) before anything else reads it:

- A request is allowed only if it is on a fixed list. Everything else is refused.
- The project is never taken from the path. It is looked up from the card or the board card.
- Lists are cut to the member's projects. A list they are never shown, such as sessions, activity, secret uses, rooms and settled decisions, comes back empty, since the App reads it from every machine at once. The lines agents said aloud (`GET /v1/spoken`) are cut too: a member gets those of their projects, without a Director's or a room's.
- Each press is checked by `member_refusal`, and again by `refusal` in the engine. A press must be signed by the App that sent it, for that card and its project.
- A message from someone who can't approve work waits until the approved turn ends, rather than steering it. While the agent waits on the owner for a request to run something, it is refused with a 409, so that request stays the owner's to answer.
- A member can't write into a conversation that was given one of the owner's secrets: no message, no answer to its agent's question, no picture or file, nothing on its whiteboard, and no start of board cards that go on in it. They start a new conversation. They still read it, and Cancel, Proceed on its agent's plan and Allow stay as their role has them. Which conversations those are is kept for good in a table of its own (`secret_cards`), apart from the log of uses, which keeps its newest 1,000 rows. The member's App is told with `owner_writes` on the conversation.
- A member gets alerts only for their projects, and only for decisions they can make.
- A schedule runs only while the App that signed it is still an owner.
- A board card written or changed by someone with Plan—directly or through a conversation they steered—needs the owner's check before a project's Director can hand it out, in any turn, and a text change on a card in Next moves it back to To do.
- `owner_name`, and the names in prompts and briefs, come from owner Apps only.

## Shared projects

A project with at least one member is shared, as a whole, from its first member on:

- **Secrets.** Every secret is Ask me for its conversations. Grants and told secrets its conversations already had are cleared when it becomes shared.
- **Rooms.** A shared project can't be in a room, and its agent can't use the `ask` tool. What its agent said in a room before it was shared stays the owner's, in History too: no member lists or reads that conversation, its pictures or its files, and the project's agents don't get it from a board card.
- **Codex.** A project on Codex can't be shared, and a conversation on Codex can't take a member's message (see below).
- **Reading while planning.** Until Proceed, the agent reads only inside the project folder, with its reading tools and with commands. Links are followed, so one that leads out of the folder is refused, by a wildcard that matches it too. An `@` in a member's message or answer, or in a board card, that may name a file outside it reaches the agent with a space after it, so that no agent program attaches the file by itself; what the owner writes to the agent stays as it is.
- **Pictures.** Until Proceed, a picture the agent shows or puts on the whiteboard comes only from inside the project folder too, links followed. Of a path outside, the agent hears the same sentence whether a file is there, is too large or is no picture. After Proceed, pictures from elsewhere can be shown. An agent in a terminal has no Proceed, so on a shared project its whiteboard takes pictures only from the folder.
- **Briefs.** Only Claude Code writes them, without tools, from the notes alone.
- **Sessions.** Its agents can look up what was said in its conversations, but not what an agent did there, nor a terminal session that was not opened in the App.

## Measured: what each agent program reads while it plans

Measured in a throwaway project, with a file holding a token beside it. Each program was started the way the Bridge starts a plan turn, and every permission ask was denied.

| Program | Version | Outside the folder while planning | How a shared project holds it |
| --- | --- | --- | --- |
| Claude Code | 2.1.340 | Read, Grep and a PowerShell read all returned the token. No permission ask came. | A `PreToolUse` hook, registered in the SDK's initialize request (`hookCallbackIds`). Claude Code calls it before each tool with the tool's name and input, and obeys a `deny`. The Bridge allows only reads, searches and read-only commands inside the folder while it plans. Task and Agent are denied, since whether the hook covers subagents wasn't measured. |
| Gemini (`agy`) | 1.5.20 | Reads anywhere without asking. | The Bridge answers its permission requests. On a shared project, a step that reads or runs a command outside the folder is refused while it plans, whichever field or word names the path. |
| Codex | codex-cli 0.175.0 | Its read-only sandbox reads the whole disk, and has no folder limit. | It doesn't: a project on Codex can't be shared. |

For briefs, `claude -p ... --tools "" --strict-mcp-config` has no file tools at all (Claude Code 2.1.340), so on a shared project the brief is written from the card's notes alone.

## Storage

- `trusted_apps.owner` (1 for an owner's App) and `trusted_apps.given_name`.
- `app_projects(app_id, project_id, role)`, where role is `plan`, `proceed` or `allow`.
- `removed_apps(app_id, last_counter, at)`: the Apps that were removed, each with the number of the last message accepted from it.
- Any change of who reaches what bumps the Card store's revision, so no App keeps serving an old list.

## Routes

These are owner only, in `answer_from_machine`:

- `GET /v1/people`
- `GET /v1/people/pairing`
- `POST /v1/people` with `{code, name, projects}`
- `PUT /v1/people/{app}` with `{name, projects}`
- `DELETE /v1/people/{app}`

`/v1/about` says `"people": true`. Projects listed to a member carry `role` and `owner_name`.
