# Security, Pairing, and Networking

## Reporting a weakness

Please don't open a public issue for a weakness in UniMatrix. Use **Report a vulnerability** on the repository's **Security** tab instead, which reaches the maintainers in private. Say which version you have, what you did and what happened.

## No accounts

The Task Hub has **no accounts**: no name, email, or password—nothing to sign in to, reset, or phish.

- **Keys instead:** each device generates and registers its own cryptographic keypair (`POST /v1/machine/register`, `POST /v1/app/register`) by signing its device ID and timestamp in exchange for a bearer token. A device that loses its token simply re-registers with the same key under the same ID. The Android App's keys are left out of backups and of transfers to a new phone, so a new phone is paired anew.
- **Limits:** registrations, pairing, waiting messages and alerts are limited per network address (IPv6 by `/64` and `/48`, held in memory only—never logged or stored) and in all, so a flood can't fill the Task Hub. The App and the Bridge Service wait and try again when it says "too many". Unpaired devices are removed after 7 days (keeping devices with a link seen in the last 90 days) and re-register automatically under the same key if they return.
- **Mutual trust from pairing:** every machine reports the Apps it trusts (and its room peer machines) on every check-in, and every App reports the machines it paired with (`PUT /v1/app/machines`). The Task Hub relays sealed payloads **only** between two devices that mutually name each other (or between two machines paired with the same App). Nobody can send messages to an unpaired device or wake its phone, and an App sees a machine's online status and version only while trusted by that machine.
- **End-to-end sealing & signing:** all messages, plans, voice recordings, and alerts are sealed end-to-end; the Task Hub cannot read them. Every user action (Proceed, Allow, Start, model choice) is cryptographically signed by the App's private key and verified by the Bridge Service before execution.
- **Live updates** are sealed like other messages and go only to the owner's Apps watching activity on screen. The Task Hub sees their timing and size but cannot read them. It keeps only the newest update per machine and App for up to 3 seconds and forgets it on delivery.

## Pairing with a short code or QR code

On first launch (or in **Settings** for additional machines), the App displays an 8-character Crockford base32 code with no look-alike characters, such as `D4S1-DFR4`:

- The first 3 characters name a temporary slot on the Task Hub; the remaining 5 characters are a secret generated on the App that the Task Hub never sees.
- The full code acts as the password for a **SPAKE2** password-authenticated key exchange (RustCrypto's `spake2` crate, like Magic Wormhole), running either through the Task Hub slot or directly on the local network (`/v1/direct/pairing`) when the Task Hub is disabled.
- The Bridge Service proves knowledge of the code first via an HMAC keyed by the exchange; only then does the App reply, and both sides exchange and prove their public keys (`crates/protocol/src/pairing.rs`).
- **One-shot protection:** a wrong code fails immediately at the App and rotates to a fresh code, giving the Task Hub or any eavesdropper at most one guess per code. Slots allow a single joiner, expire after 5 minutes, live only in Task Hub memory, and are rate-limited over 10-minute windows per device and per network address (including IPv6 `/48` open, join, and missed-join limits) alongside a hub-wide live slot cap (`hub/src/pairing.rs`).
- **Owner QR code:** phones can alternatively scan the **Owner QR code** displayed in the Bridge Service under **People → Pair my App**, which embeds the machine's key fingerprint (`/v1/pairing/claim` or `/v1/direct/pair`).
- **An ID keeps its keys:** a computer that states the ID of one the App is already paired with, under other keys, is refused, and the one already there stays as it is. If it really is the same computer, remove it in the App first, then pair again. A member's App that is invited again has to bring the same keys too.
- **Each conversation stays with its computer:** the App keeps a conversation and a project with the computer it first learned them from, for as long as that one is paired. What you send there goes to no other paired computer.

### Removing a device

- Press **Remove** beside a machine in App **Settings** to forget it and stop naming it (the machine retains its local projects and Cards).
- Remove a lost phone or laptop from each Bridge Service under **People**, or on a headless server with `unimatrix-bridge-server app remove <app>`.
- **A removed App stays removed.** The computer remembers it: the App posts in no room there any more, also not through another computer that is still paired with it. Paired again, it may post again, but nothing it sent before is accepted a second time. Apps removed before this was added were not recorded, so this doesn't hold for them.

### Upgrading from legacy account builds

A Task Hub upgraded from an older account-based version automatically drops all account tables and vacuums its database so no email addresses or password hashes remain, while preserving machine trust lists and phone push tokens. Upgraded Apps drop their old sign-in and register their key under the ID their machines already trust, keeping existing pairings intact.

## Reaching a machine directly

When an App and a machine are on the **same computer** or the **same Wi-Fi / LAN**, they communicate directly without routing through the Task Hub—giving instant responses that keep working even if the Task Hub or internet is unreachable. Direct connections use the exact same end-to-end sealing and verification as the Task Hub, so nobody on the LAN can read, tamper with, or replay traffic.

- **Same computer:** the Bridge Service writes its local port to `%LOCALAPPDATA%\UniMatrix\direct` (user-writable only), which the App reads directly.
- **Same local network:** the Bridge Service advertises `_unimatrix._tcp` via mDNS using a fresh random name on every start (revealing neither your name nor the machine's name across networks). Android asks once for local network permission (Android 17+) and listens while on screen. **iPhone uses the Task Hub only**, because mDNS discovery requires Apple's multicast entitlement.
- **Windows firewall:** allow the Bridge Service on private networks when Windows prompts (the Windows installer configures this automatically) so phones on Wi-Fi can reach it directly.
- **Strangers:** anyone on the network can reach the port, but a message counts only from an App or a computer the machine knows. Any other is refused.
- **Rooms:** room machines likewise exchange sealed posts directly on the same computer or LAN before falling back to the Task Hub.
- **Automatic fallback:** if a direct connection fails, the App seamlessly falls back to the Task Hub and retries directly after 30 seconds. To accommodate out-of-order arrivals across paths, machines accept each message sequence number once within a 30-second window of the newest and reject older replays.

## Without the Task Hub

You can disable the Task Hub on either or both sides to keep all traffic strictly on your own network:

- **Bridge Service → Settings:**
  - Turn **Task Hub** off so the machine never contacts any hub (reachable only from this computer or LAN).
  - Turn **Local network** off so it binds to localhost only without mDNS advertisement (reachable only from the App on the same machine; existing LAN connections are dropped).
  - With both off, this is all that still leaves the computer: the download of the voice models while [Voice](voice.md) is on, **Install** and **Sign in** for an [agent program](#installing-an-agent-program) when you press them, requests through a [**Proxy only** secret](secrets.md#modes-and-permissions), and what the agent programs themselves exchange with their makers.
- **App → Settings:** turn **Task Hub** off to reach only machines on the same computer or Wi-Fi (phone push alerts are inactive while off; not offered on iPhone).
- **Direct pairing:** when either side has Task Hub off, short-code pairing broadcasts to machines on the same computer and LAN, and QR codes connect directly to the named machine. Enabling Task Hub later connects both sides automatically without re-pairing.

## What the fingerprint protects

On a phone, the App asks for your fingerprint, your face or the screen lock before it signs what starts work or lets someone in:

- **Proceed**, **Allow** and **Always**, for a secret too, and **Trust** for a [project's own start-up commands](#a-projects-own-start-up-commands)
- switching **Auto-approve** on
- **Schedule** and **Run now**
- inviting someone, and saving the projects and roles a person has

It protects a phone that is unlocked in somebody else's hands. A phone without a screen lock can send none of these. A computer asks for nothing.

Everything else goes without it: messages, answers, a Director's decisions, **Cancel**, **Deny**, **Stop**, switching Auto-approve off and removing someone. So do two things that weigh more, on purpose: **checking a card**, so that the [Director](#a-projects-director) may run it, and **changing a project's agent program**.

## Checking for updates

On Windows, the App and the Bridge Service each look for a newer version when they start and every four hours after that. Nothing downloads or installs by itself.

- **What is sent:** one plain GET for a public file, `https://unimatrix-cdn.hypercoherence.com/releases/latest.json`, with `UniMatrix` as its user agent. It carries no version, no name, no ID and no cookie. The file is served by Cloudflare, which sees your IP address as any web server does.
- **What is trusted:** the file is signed (Ed25519), and each program holds the one public key it accepts. The signature is checked before anything in the file is read, and an older version or the same one is never offered.
- **The download:** a press on **Download** brings the installer into your Downloads folder, from the release's own folder on the same server. It is kept only if its size and SHA-256 are the signed ones. They are compared again before **Install** opens it, and from then until Windows has started it no other program can change, replace or delete the file. Windows asks for permission as it does for any installer.
- **What this does not hold:**
  - Whoever can write to the server's files can keep a release from you, by leaving an older file in place. They cannot offer you one of their own.
  - Whoever has the signing key can sign anything, and your computer would offer it.
  - Windows still names no publisher when it asks, because the installer has no Windows code signature.
- **The switch:** **Check for updates** in **Settings**, in the App under **Machines**, is one for both programs on the computer. Off, neither asks.
- **Without the Task Hub:** a program whose **Task Hub** is off doesn't look for updates either.

## Installing an agent program

**Install** and **Sign in** for Claude Code, Codex and Gemini are in the Bridge Service's own window ([where](install.md#agent-programs)).

- **Only a press there starts them.** No App, member, agent or command of `unimatrix-bridge-server` can, and nothing is installed, updated or repaired by itself.
- **Only fixed commands run.** The addresses of the makers' installers and pages are written into the Bridge Service (`bridge/core/src/setup.rs`). Nothing typed, received or read from a file goes into a command.
- **As your user.** Nothing asks for administrator rights.
- **The maker's script is trusted.** It is fetched over HTTPS from the maker and run, as pasting the maker's command into a terminal would. The Bridge Service does not check what is in it, so whoever controls the maker's address decides what runs.
- **The sign-in stays the program's.** The program opens your browser and keeps what comes of it. The Bridge Service learns only whether it is signed in, and neither keeps nor logs what the program says about the account.

## What runs before Proceed

Until Proceed, an agent only reads. What holds it to that depends on its program:

| Program | What holds it |
| --- | --- |
| Claude Code | Its own plan mode. What it asks leave for is refused, but for UniMatrix's own tools. On a shared project the list below holds it too, inside the project's folder. |
| Gemini | The list below, on every project, and inside the folder on a shared one. It runs on settings UniMatrix writes for it. Where those can't be written, it doesn't start, and the conversation says why. |
| Codex | Its sandbox, which only reads. Every request for more is refused. It doesn't run on a shared project. |

A Director is held this way at all times: by the list on Claude Code and Gemini, by the sandbox on Codex.

- **The list** (`bridge/core/src/read_only.rs`) names programs that only read, and for each the options that do. Anything else is refused. A command refused only for how it is written is told how to write it.
- **Inside the folder:** every word of a command that may name a file is followed as a path, an option's value too, through links and wildcards, and one that leads outside is refused. What is searched for, and a format, a date or a person's name given to git, is no path, unless the shell may put file names in its place. [Shared projects](people.md#shared-projects) says what else holds there.
- **Another computer's folder:** on Windows, opening one makes the computer sign in there by itself. So a command that names one isn't on the list, and [a picture](#pictures-an-agent-shows) there isn't shown, on any project. Only the share the project itself lies on passes.

## A project's own start-up commands

A repository can bring commands that an agent program runs by itself as it starts, before any Proceed. So the Bridge Service looks for them each time a program is about to start in a project (`bridge/core/src/startup.rs`), and they wait until the owner trusts them.

**What it looks for,** in the project's folder and each one above it, up to the top of the repository:

| Program | Where | Until they are trusted |
| --- | --- | --- |
| Claude Code | `.claude/settings.json` and `.claude/settings.local.json`: hooks, environment variables and every other setting but a few known to start nothing. The servers in `.mcp.json`. Hooks and servers in the header of a skill, an agent or a command under `.claude`. | It starts without the project's settings, servers and skills (`--setting-sources user`), and is told to read `CLAUDE.md` and `AGENTS.md` itself first. |
| Gemini | In `.agents`, `.agent`, `_agents` and `_agent`: `hooks.json`, `mcp_config.json`, the same two in each plugin, and the plugin folders a `plugins.json` names. | It doesn't start, and says why. No switch of its own leaves them out. |
| Codex | Nothing: it keeps such things off by itself. | It starts as ever. |

- **One question for a project.** It shows the commands themselves, whole, with **Trust** and **Leave off**. A file that can't be read as JSON is shown as its text, invisible characters are written out, and a secret from the vault is hidden. The answer is signed over exactly the text shown. Commands too long to show whole, over 32 KB, stay off without a question, and the log says so.
- **Only the owner answers**, in the App. A member's answer is refused whatever their role. Neither the Bridge window nor `unimatrix-bridge-server` can trust them.
- **What is left off isn't asked about again**, unless the owner writes to Gemini there. Removing the project and adding it again asks afresh.
- **When the files change,** only commands that are new ask, whoever brought them: a pull, a merge, an unpacked download or the owner's own editor. Work goes on meanwhile as in the table.
- **The one exception is approved work with Full access.** Its agent may run any command anyway, so what it writes itself is trusted without a question, as long as git shows that nothing came from elsewhere during that work. With **Edit this folder** it asks.
- **Projects from before** this was added were trusted as they were at the first start of that version.
- **Briefs** too are written without the project's settings until then.
- **A session opened in a terminal from the App** goes by the same rule. A program you start in a terminal yourself goes by its own.

What this does not hold:

- A script that a trusted command names is not followed. When only the script changes, nothing asks.
- `permissions` rules in a project's settings are not counted. They start nothing by themselves, and Claude Code's documentation says it ignores a project's allow rules until the folder is trusted in Claude Code itself.
- Files pulled while an agent is at work are looked at when its turn ends or at its next message.
- Codex's own protection is relied on.

## Pictures an agent shows

A picture an agent shows or puts on the whiteboard is copied into the conversation, where everyone the project is shared with sees it.

- **Shared projects:** until Proceed, a picture comes only from inside the project's folder ([which rule](people.md#shared-projects)).
- **Another computer's folder:** on Windows, a picture there is refused on every project, as [a command](#what-runs-before-proceed) that names one is.

## Files for the agent programs

On Linux, and for a service that runs as root on a Mac, every account can write to the computer's temp folder, and so put something there first where a program will look. So the Bridge Service uses nothing there under a name anyone could know beforehand:

- **What it gives an agent program**, such as the file with a conversation's address on this machine, lies in a folder inside the data folder (`unimatrix-run`), which is closed to other accounts. It is emptied each time the Bridge Service starts.
- **A program asked something outside every project**, such as its models, what is left of its plan or whether it is signed in, starts in an empty folder there. It would take settings from the folder it starts in.
- **Its own git commands** for a Director's commits, merges and worktrees run no hooks, neither the repository's nor any other.
- **Open in terminal**, on Windows, starts only the installed program, never one of its name in the project's folder.

Known, and left as it is: two files still go to the temp folder, each under a random name and only until it is read. One is Codex's answer when it writes a brief. The other is a copy of git's index, from which the Bridge Service tells what an agent changed. It names the project's files, without what is in them. On Linux, other accounts may be able to read both while they exist.

## Earlier sessions

An agent can look up what its project's other sessions said and did with `sessions_list` and `session_read`. Both only read. Every call is checked on the machine:

- **Its own project, on this machine.** The id of another project's session gets the same answer as an id there never was.
- **Shared projects:** only the messages of conversations, as a member's App shows them. No session file is opened, so there are no steps and no terminal sessions that are not a conversation, and nothing of a Director's.
- **Rooms:** a room's agent does not have these tools, and rooms' conversations are neither listed nor read.
- **A Director's conversations** are listed and read by the project's current Director alone, those before it too.
- **Secrets** the vault keeps are replaced by their names, and this machine's own agent addresses by `[token]`, in everything returned. A search looks through that text, so it cannot spell a secret out. Only values kept in the vault are hidden: one typed into a terminal is not.
- **Information, never an approval.** Every answer starts by saying so, and no Proceed or Allow in an earlier session holds. An agent can still be misled by what it reads there, as by any file.

## A project's Director

A project's [Director](director.md) leads its work for the owner: it hands cards to agents of its own, which change the project with no Proceed for each card. Switching it on is the owner's standing approval. The Bridge Service holds it, rather than what it is told:

- **Owner only.** It is switched only in the Bridge window on the machine, and every App's press is refused. That it was switched on there is recorded with every card it hands out. What was said in its conversation stays the owner's: no member of a shared project lists, reads or writes in it, in History either.
- **It changes nothing itself.** On every step, on Claude Code, Codex and Gemini alike, its rule lets through reading, the web, helpers, commands that only read and the Bridge Service's tools, and refuses anything that changes the project. [What runs before Proceed](#what-runs-before-proceed) says which commands count as reading. That holds for the helpers it starts too. Nothing approves a change by a Director itself: a Proceed or a Start for its conversation is refused where it is stored, where it is handed over and in the session.
- **Work only from the owner's turns.** `hand_out`, `review`, `answer_agent`, `tell_agent` and `check` are served only in a turn the owner's words started, or one in which the Bridge Service reports on the Director's own work. Once another agent's message is part of a turn, they are refused for the rest of it, and so is every change to a card. The owner's answer to a decision put there changes none of that: it reaches the Director in a turn of its own, as a report does, since another agent may have steered the question.
- **A decision is the owner's answer to one question.** A Director puts [decisions](director.md#decisions) to the owner, and each stays until it is settled.
  - **Whose words settle it:** the owner's signed press, or the Director in a turn that has the owner's own words in it and no other agent's. The Bridge Service goes by what it sent into that turn. What a report, a nudge or another agent says of the owner settles nothing, and a member's press is refused.
  - **What it stands for:** that question alone. It is never an Allow, a Proceed, leave for a secret or the check on a card, whatever the option says. The Director is told that a push, a deploy or a release counts as asked for only where the answer names it.
  - **Who asked** is named by the Bridge Service's own record when another agent's message brought the question.
- **A card another agent asks for is the owner's to add.** The Bridge Service asks the owner itself, outside that agent's turn. The question names who asks by the Bridge Service's own record and shows the title and the note word for word.
  - **A button** is a signed press. It adds exactly the title, note and column shown, once, and no agent carries it out. **Put it on the board and run it** also checks the card, so it approves a brief not yet written, as the ring on a card without a brief does, but not one from an agent the Director didn't start: that takes the check off.
  - **The owner's own words** instead of a button add nothing by themselves. They start a turn of the owner's, in which the Director may add the card itself, in its own words, and hand it out.
- **On its own, only its cards and the checked ones.** In a turn its own work started, `hand_out` takes only cards the Director wrote and cards the owner checked.
  - **No longer its own:** a card of the Director's whose title, brief or notes an agent changed that it didn't start. If it still waits in Next, it goes back to To do. A card added by the owner's button isn't the Director's either.
  - **Written or changed by someone with Plan,** or by an agent they steered: such a card needs the owner's check in every turn, the owner's too, whoever wrote it first.
  - **The check** is a signed instruction from the owner's App, kept with the fingerprints of the card's title and brief, so a card changed since reads as unchecked. No member's App and no agent's board tools can set or clear it.
- **Secrets stay the owner's.** An agent's ask for a secret goes to the owner, never to the Director. An ask the Director does not answer, passes on, or leaves when it is switched off or the owner steps in, goes to the owner too.
- **One grant per card.** Each card handed out is recorded with its brief's fingerprint, its agent program and model, two fix rounds for reviews and merge conflicts, three more for a check's findings, and an expiry. A card whose brief changed after it was handed out does not start.
- **Worktrees are as closed as the data folder.** The copies of a repository its agents work in lie in the Bridge Service's data folder, or where you chose in its Settings: in a folder of its own at the root of the repository's drive, on Windows, or in a folder you picked ([where](director.md#batches)). That folder of its own gets the data folder's access rights before anything goes in, and none from what is around it: the root of a drive usually lets every account on the computer read and change what is in it. So the same accounts get in as in the data folder: usually yours, the system and administrators. On a Mac and on Linux only the account the Bridge Service runs as gets in. Where the rights can't be given, a folder you pick is refused, and the worktrees stay in the data folder.
- **In sight and stoppable.** Every hand-out, start and verdict shows in its conversation and on the board. A message or Stop to one of its agents makes that card the owner's. Switching it off starts nothing more, and gives the owner every card at work.
- **A new session gets its own conversation, and no approval with it.** One that starts new, as after a move to another agent program, is given words from the Director's own conversation only, with the vault's secrets and this machine's agent addresses hidden as in [earlier sessions](#earlier-sessions). It is told that no Proceed or Allow in them holds, and the turn it takes over in hands nothing out.
- **Other agents' words are data.** What another agent asks a Director, and an agent's report on its work, is marked as that agent's. A note written in such a turn cannot change one the owner's turn wrote.

What this does not hold:

- **A report carries the agent's own words,** and so does another agent's answer to a question of the Director's. What an agent read on the web or in a file can be among them, and it reaches a turn in which the Director may write and hand out cards. A Director misled that way can write cards of its own and start them, work the owner did not ask for, under the project's access setting. The owner's unchecked cards it cannot start in such a turn. The hand-outs are in sight and one switch stops them, but nothing asks the owner first.
- **Other repositories, on a shared project too.** A shared project's Director may send an agent into another repository on the same computer without the owner's check of that card. A card that someone with Plan wrote or changed needs the check in any case. This is on purpose, so weigh it before you share a project that has a Director.
- **What the owner meant is the Director's reading.** The Bridge Service holds that the owner spoke in the turn, not that their words settled the question. What is recorded shows in the conversation, and the owner can change it.
- **It answers its agents' asks.** On Edit this folder the Director allows or refuses the steps its agents ask leave for. A misled Director could allow a harmful one in the folder, such as one that deletes files. It is told to pass the owner whatever reaches outside the machine, such as a push, but that is its judgement, not a rule the Bridge Service holds.
- **It proceeds its agents' plans.** A plan one of its agents presents, also once that agent's card is done, goes to the Director, whose yes has it carried out under the project's access setting with no Proceed from the owner. Such work waits its turn for the folder, shows *Proceeded by* the Director in its conversation, is on the board in In progress, and a message or Stop from the owner, or switching the Director off, stops one that has not started. The owner's own agents' plans never reach it.
- **Pushes, deploys and releases** are held only as far as the project's access setting holds them, and the Director answers what that setting asks. On a project with Auto-approve, the Director's agents run commands without asking.
- **It reads everything in the folder,** a `.env` among it, and can put what it read into a brief or a question to another agent.
