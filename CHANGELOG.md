# Changelog

All notable changes to **UniMatrix** are documented here.

UniMatrix tracks major and minor releases in `[workspace.package]` in `Cargo.toml`, while `packaging/version.sh` derives the patch segment from commits since that bump so every build carries a monotonically increasing version.

---

## [Unreleased]

## [0.7.464] — 2026-12-28

### Security
- **A project's own start-up commands wait for your Trust.** A repository can bring commands that Claude Code or Gemini runs by itself as it starts. The App shows them whole now, with **Trust** and **Leave off**. Until you decide, Claude Code works without the project's own settings and Gemini doesn't start there. Projects you already have stay trusted as they are. See [docs/security.md](docs/security.md#a-projects-own-start-up-commands).
- **You see all of what you allow.** **Allow** shows the whole command, everything a tool is called with, what a request from Codex grants, and every card that would start. Only what is longer than 32 KB is cut in the middle, and it says so. Home has **Answer** in place of **Allow** where a step is too long for its row. An Allow counts only for the request you pressed it on.
- **Planning only reads, by a stricter rule.** Before Proceed, Gemini runs only commands from a list of those that just read. So does Claude Code on a shared project, and a Director on either. On a shared project they stay inside its folder, through links too. An agent whose command is refused only for how it is written is told how to write it. See [docs/security.md](docs/security.md#what-runs-before-proceed).
- **Gemini always runs on UniMatrix's settings.** If they can't be written, it doesn't start, and the conversation says why.
- **Other computers' folders stay out.** On Windows, a command held to that list can't name one, and an agent can't show a picture from one, unless the project itself lies on that share.
- **Pictures stay inside a shared project.** Until Proceed, an agent there shows and puts on the whiteboard only pictures from the project's folder. See [docs/security.md](docs/security.md#pictures-an-agent-shows).
- **A Director runs only cards whose words you stand behind.** A card that someone with the Plan role wrote or changed needs your check, whoever wrote it first. One of the Director's own cards that another agent changed needs it before the Director runs it by itself, and so does a card you checked without a brief once another agent writes one. If such a card was waiting in Next, it goes back to To do. See [docs/director.md](docs/director.md#which-cards-it-runs-on-its-own).
- **What a member writes attaches only the project's files.** An `@` in a member's message, or in a shared project's board card, that may name a file elsewhere reaches the agent with a space after it, so no program attaches that file by itself. See [docs/people.md](docs/people.md#shared-projects).
- **A conversation that was given a secret is yours to write in.** Members still read it, and approve what their role lets them. To write, they start a new one. See [docs/people.md](docs/people.md#what-the-machine-checks).
- **A Proxy only secret goes only to its own address:** the server you entered, and the path you entered or one below it. See [docs/secrets.md](docs/secrets.md#modes-and-permissions).
- **A removed App stays removed,** in rooms too, and also when another of your computers still knows it. If you pair it again, nothing it sent before counts. This holds for Apps you remove from this version on. See [docs/security.md](docs/security.md#removing-a-device).
- **A paired computer keeps its place.** No other computer can take over its ID, its conversations or its projects in the App. If a computer really has new keys, remove it in the App and pair it again.
- **The Task Hub address has to be a plain one.** One with `@`, `?`, `#`, a backslash or a space in it is refused, so what you read is where you connect.
- **The Android App's keys stay on the phone.** They are left out of backups and of transfers to a new phone, so pair a new phone anew.
- **The update that was checked is the one that starts.** On Windows, no other program can change or replace the installer between the check and its start. See [docs/security.md](docs/security.md#checking-for-updates).
- **Agent programs get their files from a folder of their own,** in UniMatrix's data folder, in place of the computer's shared temp folder. On Windows, **Open in terminal** starts only the installed program. See [docs/security.md](docs/security.md#files-for-the-agent-programs).
- **Your own Task Hub is closed to the computer's other accounts,** on Windows and Linux, after an update too. On Windows the firewall opens only the ports its settings name. See [docs/hosting-task-hub.md](docs/hosting-task-hub.md#ways-to-run-it).
- **A Task Hub holds up under a flood.** It limits what one address and all together can take up, and the App and the Bridge Service wait and try again when it is full. **If yours runs behind a proxy, set `HUB_TRUSTED_PROXIES`,** or everybody shares one limit. See [docs/hosting-task-hub.md](docs/hosting-task-hub.md#production-checklist).
- **On a Mac, the Bridge Service that runs as root keeps its settings and log to root,** and warns when another account could change the program. If you have it already, run `service install --system` once more: the log moves to `/Library/Logs/UniMatrix`. See [docs/install-bridge-server.md](docs/install-bridge-server.md#without-a-logged-in-user-a-system-service-as-root).
- **Sturdier underneath:** the Bridge Service is stricter about what it takes from the network, SQLite and other libraries are at versions without their published faults, and a release is built with fixed versions of its packaging tools.

### Director
- **Work never waits for reviews or tests.** A card is done once its agent is, and the next one starts at once. The Director looks at finished work while other work runs, and sends a real fault back beside it. The round's check runs beside the work too and holds nothing back, also when it fails or waits for you. `check` with `wait` is there for a batch that needs a green build first. See [docs/director.md](docs/director.md#how-it-runs-the-work).
- **Work never waits for the folder.** While you talk to an agent that works in the project's folder, or a session in a terminal, a scheduled card or another project's agent does, the Director's finished batches are merged beside the folder and its next cards run in worktrees. The folder moves on to all of it once it is free. A check, a fix of a card that ran in the folder and a project without git still wait for it. See [docs/director.md](docs/director.md#work-beside-the-folder).
- **Each card is merged as soon as it is done,** not once its whole batch is. A card whose branch collides or whose merge waits holds up only itself, and the Director hears of it right then, once. The next batch still starts once every card of this one is merged. See [docs/director.md](docs/director.md#batches).
- **A card waits only for what it needs.** The Director can name in `after` the cards a card waits for, in place of all the batches before it, and it starts as soon as those are merged. The board and the card's tooltip say which it still waits for. A check the Director writes itself counts only for the cards it names there, and the round's check still comes for the others. See [docs/director.md](docs/director.md#batches).
- **Finished agents leave the list.** A Director's agent goes to History as soon as its card is done, merged and looked at, and stays open for no check any more. When the Director or a check sends the card back, the same agent comes out of History and carries on in its session.
- **Agents do the work and stop.** A Director's agents build, test and review nothing, and write a test only where the brief asks for one. A check builds the project and runs its usual tests once. At most one reviewer looks at a piece of work.
- **A word to an agent at work.** The Director tells an agent something in the middle of its turn with `tell_agent`, such as to commit and finish, and the agent carries on with its card. See [docs/director.md](docs/director.md#its-agents-ask-the-director).
- **Decisions.** A Director's question stays until it is settled, and its other work goes on meanwhile. Pick an answer, give your own, or talk it over: talking no longer takes the question away.
- **A moved Director carries on.** On another agent program it is given what you said and what it answered, brings its notes up to date from that, and tells you what it carries on with and what is still open. Work, questions and reports that waited on it are told to it again.
- **An archive for old notes.** A Director whose notes are full moves entries to an archive with `notes_archive` instead of shortening them, and finds them again word for word with `notes_search`. An entry it removes goes there too. See [docs/director.md](docs/director.md#notes).
- **Choose where worktrees go:** a Director's agents work side by side in UniMatrix's data folder. If another drive has more room, pick a folder there under **Worktrees** in the Bridge Service's Settings, or on Windows have each project's work on its own drive. The folder UniMatrix makes there has the data folder's access rights. See [docs/install.md](docs/install.md#data-folders-backups-and-updating).
- **Set the Director's limits yourself,** in the Bridge Service's Settings: **Cards at once** for the cards its agents work on side by side (4 unless you change it), **Look-ups at once** for the agents it may have looking something up (5), and **Longest brief** for the characters a card's brief may have (100,000). A change counts at once and stops nothing that runs. On a server they are `cards-at-once`, `lookups-at-once` and `longest-brief`. See [docs/using-unimatrix.md](docs/using-unimatrix.md#conversations).
- Implementation cards get three check fixes in addition to two shared review and conflict fixes. Automatic handoffs alert the owner, including when no agent is running.
- The Director can release one verified independent card behind a parked check it started with `wait`. Closing the check releases eligible work and agents immediately. Upgrades repair stale handoffs and preserve manually held branches.

### Added
- **Install an agent program from the Bridge Service:** at its first start it lists Claude Code, Codex and Gemini, with **Install** beside one that is missing and **Sign in** beside one that is not signed in. Install runs the maker's own installer, only when you press it. Later both are in its Settings, under the agents. See [docs/install.md](docs/install.md#agent-programs).
- **Pictures in a message:** paste a picture into the message box of a conversation, the talk bar or a room, up to four at once, and it goes to the agent with your words or alone. The conversation shows it as a thumbnail under your message, and the room under your post. The machine's Bridge Service has to be new enough too, in a room that of every machine in it. See [docs/using-unimatrix.md](docs/using-unimatrix.md#conversations).
- **A + in the message box:** pick pictures and text files, or drop them on the box, up to four with a message, and the agent reads them. The machine's Bridge Service has to be new enough for files, in a room that of every machine in it. See [docs/using-unimatrix.md](docs/using-unimatrix.md#conversations).
- **What an agent works on:** its card on Home shows the title of its board card in place of its last reply, with *and 2 more* when it carries out several. A Director's agents have theirs under their names, a phone's rows show it too, and so does the open conversation, where a press opens the board card with its brief. Home needs a new enough Bridge Service on the machine for it; with an older one only the conversation shows the title. See [docs/using-unimatrix.md](docs/using-unimatrix.md#reading-a-card).
- **Decisions:** one page for everything that waits for you, over all projects and machines, with its number in the menu: your Directors' decisions, agents' questions, plans, permissions and secrets. Decide right there, or press **Talk**. **Decided** keeps what you settled, to look up or change. See [docs/using-unimatrix.md](docs/using-unimatrix.md#decisions).
- Added a machine-wide usage floor for automatic sessions. Fresh whole-program or matching model limits below 10% pause starts by default. Equality passes, unknown usage permits the requested route, and zero disables the floor. Owners can hold, spend once or choose an eligible alternative for a run. The Bridge reconsiders waiting work on recovery.
- Steps show as they happen away from home too. This needs a recent Task Hub and Bridge Service on the machine.
- **Earlier sessions:** an agent can look up what the project's other sessions said and did, whichever program ran them, in the App, in History or in a terminal.
- **Side menu width:** drag the side menu's right edge to make it wider or narrower, and double-click it for the usual width. The width is kept on the device.
- **New messages in rooms:** a number beside a room, and in all beside **Rooms** in the side menu or **More** on a phone, shows how many messages have arrived since you last looked at the room on this device. Your own don't count. See [docs/rooms.md](docs/rooms.md#what-you-see-and-hear).
- **Work in rooms and terminals in the side menu:** what a project has at work in a room or in a terminal is listed under it for as long as it lasts, with the room's name or *Terminal* and what it is doing in the tooltip. A click on the first opens the room. See [docs/using-unimatrix.md](docs/using-unimatrix.md#the-side-menu).
- **Whiteboard pages:** **New** starts a blank page, and the arrows around `2 / 3` turn back to the ones before, each with its own drawing and Undo. The agent looks and draws on the page a person last started, drew on or sent, its three whiteboard tools take a `page`, and pictures keep one numbering across all pages. See [docs/whiteboard.md](docs/whiteboard.md).
- **DELETE on the whiteboard:** empties the page on screen at once, and one Undo brings everything back, the agent's pieces and the pictures' numbers too.
- **Move to History on a Director:** an idle Director's conversation can be moved to History, and a fresh, empty one opens in its place. Its notes, board cards, work under way, agents and standing approval carry on, with no new first look. The old conversation stays in History to be read, and says that the Director has a newer one. The machine's Bridge Service has to be new enough too; with an older one the button doesn't show. See [docs/director.md](docs/director.md#in-the-app).
- **A card another agent asks a Director for:** when an agent sends a Director a bug report or asks for work, the owner is asked whether it goes on the board: **Put it on the board**, **Put it on the board and run it**, or **No**. The question names who asks and shows the whole note, and the press adds exactly that. The agent that asked is answered at once, and the Director's other work goes on meanwhile. See [docs/director.md](docs/director.md#a-card-another-agent-asks-for).
- **Usage rings:** three small rings beside the settings gear, for Claude Code, Codex and Gemini, show how much of each plan is left: amber at 25% or less, red at 10% or less. Hover names every limit and when it resets, and a press opens **Usage**, with all of them for each account, and **Refresh**. On a phone they are in the top bar, where a screen's name is at the left now. The figures come from each program's own sign-in and use nothing of the plan. The machine's Bridge Service has to be new enough too. See [docs/using-unimatrix.md](docs/using-unimatrix.md#usage).
- **Update notice:** on Windows, a small icon beside the window's buttons in the App and the Bridge Service says that a newer version is out, with one notification for both. A press shows what is new and downloads it, and **Install** opens it once the download is checked. Nothing installs by itself, and **Check for updates** in Settings switches it off. See [docs/security.md](docs/security.md#checking-for-updates).
- **Talk for up to five minutes.** The machine's Bridge Service has to be new enough too; with an older one a recording ends at two minutes. See [docs/voice.md](docs/voice.md#voice-messages-on-machine-speech-to-text).
- **The whole set on the CDN:** Windows, the Mac and Linux go out in one signed release on the UniMatrix CDN: the Windows installer, the Mac and Linux packages with the headless Bridge Service, and the Task Hub. Every package has the license notices of what it is built from, and the Mac Apps are sealed, so macOS offers **Open Anyway** for them. The guides lead to the downloads on [hypercoherence.com/unimatrix](https://hypercoherence.com/unimatrix). See [docs/install.md](docs/install.md#downloads).
- **The Android App on Google Play:** install it from [Google Play](https://play.google.com/store/apps/details?id=com.octagoninteractive.unimatrix.app), which also keeps it up to date. A phone with a build signed by another key has to uninstall that first, and pair again. See [docs/install.md](docs/install.md#platform-notes).
- **Dark theme:** **Appearance** in the App's Settings switches between **Light** and **Dark**. Light stays the default, and each device keeps its own choice.

### Changed
- **Voice is on from the start:** a new Bridge Service, with a window or on a server, downloads the voice models at its first start, about 1 GB, so you can talk to your agents and hear them without switching anything on. Switch it off in its Settings, or on a server with `unimatrix-bridge-server voice off`. A machine that already runs a Bridge Service keeps what it has. See [docs/voice.md](docs/voice.md#voice-messages-on-machine-speech-to-text).
- **A second question goes through:** an agent can ask another one more thing while its first question is still open. A busy agent gets what waits for it in one message once its turn is over, and one answer covers all of it. Whoever asks is told that the agent is busy. The same question again is refused while the first is open. See [docs/rooms.md](docs/rooms.md#how-agents-collaborate-safely).
- **The orb shows only whom you talk to:** the name, state and color at the orb are always those of whoever gets your next words, also while a recording is on its way. Another agent's voice is named at the top of the window, with **Answer**, **Skip** and **Again**. When an agent you picked goes to History, no other agent takes its place. See [docs/voice.md](docs/voice.md).
- **A larger orb on Home:** up to 320 px wide where the window has room, with an arc on its dial for each agent at work and curved trails of light between it and their cards.
- **In a room an answer is spoken only when you spoke.** What you type is answered in text, also with **Answers aloud** on. See [docs/rooms.md](docs/rooms.md#what-you-see-and-hear).
- **Spoken takes the place of Sessions:** every line agents said aloud, on all your machines, with who said it and when, and each can be played again. Open conversations and terminal sessions are in **History** now, under **Conversations**. The machine's Bridge Service has to be new enough too; with an older one its lines are missing. See [docs/using-unimatrix.md](docs/using-unimatrix.md#spoken).
- **History is a timeline:** newest first, with each title in full and failed work in red. Above it stand the numbers of agents that are working and that need you.
- **Details on a card, and moving it anywhere:** **Details**, at the bottom left of a card on Home, opens the conversation. The card's text no longer does: a click on it picks the agent and a pull moves the card, as anywhere else on it. A card lifts only after a clear pull, so a click no longer moves it by accident.
- **Agents that wait have a color of their own:** the small orb is rose while an agent waits on another agent's answer, and while a Director's agent that is done with its card waits to be merged, for the Director or, with the Director off, for the check. Its tooltip says which. For a Director's agents the machine's Bridge Service has to be new enough too; with an older one they look ready, as before.
- **Requests is gone:** secrets wait under **Decisions**, and what was used is under its **Secrets**. On a phone Decisions has a tab, and Rooms is under **More**.
- **Answers aloud start sooner:** a long first sentence is cut at a dash, colon, semicolon or comma, so its first words play while the rest is made, with fewer pauses in between. Abbreviations, dates and quotes are no longer cut in the middle. It works with an older Bridge Service too.
- **Mute everything:** a speaker button between the usage rings and the settings gear, in a phone's top bar too, silences the App on this device: every agent's voice, the announcer and the notice sounds. What is said meanwhile stays as text, and it stays muted over a restart until you press it again. Agents you muted one by one keep their own switch.
- On the same computer or network, the App shows what agents do as it happens. Update the Bridge Service too to see live steps.
- **Removing a project says first what goes with it:** the Bridge Service lists what stays and what is lost, such as its board, its Director, scheduled cards, its place in rooms and people who reach nothing else. **Only switch off the Director** is there too, for when that is all you want.
- Live steps use plain action words across Claude Code, Codex and Gemini. Repeated actions show a count and a quiet pulse. Hover to see the latest details.
- **Cards on Home use the screen:** a card grows with the window, up to 520 px, so names and last replies have room on a large monitor, and shrinks beside an open conversation. A card you placed is as wide as the others, also while you move it.
- **The desktop App stays smooth while many agents are at work.** Home draws only the card that changed, and an open conversation only the message that did, so what you selected or opened there stays. The orb and the light between cards take less of the processor.
- The clock under the orb turns amber for the last 30 seconds of a recording.
- **A conversation's menu on a phone:** a tap on the agent's name opens its whiteboard and the agent's own sheet now, as a computer's window does. Its board card is the line under the name. The project's sheet, which switches every agent's voice off, is still there beside it.
- **A phone's Home keeps up with a computer's:** work in a room or in a terminal has a row of its own, which opens it, a row says what its agent waits for, a long name shows whole over its conversation, an agent has the same name and number on both, and **Hide** in a project's sheet takes it off Home, with **Hidden** as the last row. See [docs/using-unimatrix.md](docs/using-unimatrix.md#the-side-menu).
- **Between agents:** the room a computer makes by itself, for what its agents ask each other outside rooms, goes by that name now instead of the computer's. It is last in the list and only to read: no message box, **Stop** or **Edit**, and no number for new messages. The Bridge Service itself refuses a message, a Stop or a change there, also from an older App or another program. See [docs/rooms.md](docs/rooms.md#between-agents).

### Fixed
- **Agents on Windows can follow links in a project again,** such as those pnpm makes in `node_modules`. After an install or an update they failed with error 448. If you open this update from an App or a Bridge Service that an older installer started, the fault stays one last time: sign in to Windows again, or quit both programs and start them from the Start menu.
- While an App was connected, the Bridge Service could keep most of a processor core busy with no agent at work, the more so with many projects and old Codex sessions. It reads each program's sessions once for all projects now, and old ones less often.
- The Bridge Service finds Claude Code, Codex and Gemini where their installers put them, also when that folder is not on its `PATH`, as on a Mac when it is opened from the Finder or at login. A program installed while it runs needs no restart.
- A Director's agents left its card on Home for cards of their own whenever the Director was idle. Its card stays now while one of its agents is on Home, with its agents under it.
- A card dropped on Home into a full column could end up lower than where it was let go, although an older card had room elsewhere. The card you placed last stays put now, and the older ones make way for it.
- An agent with a question of its own still open, however old, gave its answers to nobody: whoever asked it went on waiting, and finished agents piled up as waiting on their Director. An answer waits only for what its agent asked while it worked on it now.
- An agent could be closed while it was answering its Director. It stayed at work for good, and the Director never had its answer. Its turn ends first now.
- Two agents that asked each other could block each other: one was refused for a question the other had not even been given. An agent that waits for an answer can be asked meanwhile now, and both get theirs. Questions whose answers an earlier version dropped end with the update, and nobody is woken for them.
- A question an agent asked was gone for good once you answered it in words that did not settle it. The agent asks it again now.
- Claude Code's own summary of a long session no longer shows as the owner's words in a session opened from a terminal.
- Claude Code can use the whiteboard while it plans on a shared project.
- Codex could stay on *Command finished*, especially in terminal sessions. Reading, searching and editing could also appear as generic commands.
- The Board's columns jumped back to the top whenever the page was drawn again, which happens often while agents work, so the cards further down could not be read. Each column stays where it is scrolled to now, and so do the row of columns, the list of rooms, a room's members on a phone, and wide code and tables in a room's posts.
- The pictures an agent showed went on the whiteboard in one endless row. They go in rows of four now.
- A picture's number in a conversation did nothing when that conversation's whiteboard was open already. It brings the picture into view now, turns to the page it is on, and opens the picture itself when it was taken off.
- The agent was told the whiteboard *has changed since* it was sent whenever anything about it was written, also when nothing had been drawn. It is told so only when the pieces changed.
- A Director in a room could be handed the same post again, ask another Director the same question several times, and leave its answer out of the room. It is handed each post once now, and its answer reaches the room.
- An agent whose card a check sent back worked in the project's folder, outside the worktree its session began in. On Gemini its commands failed there and its fix was left in your folder uncommitted. It works in its own worktree again now, and its fix is merged once the Director reviewed it, before the check runs again. Cards sent back together are fixed side by side.
- One uncommitted file in your folder held up the merge of a whole batch. Only the card that changes that file waits now, and the others are merged. Your file stays as it is.
- A merge that waited for an uncommitted file was not tried again once you committed it. It goes on by itself within three minutes now, also after you stash or undo the change.
- The Director was never told that a merge waits. It hears once now which card waits for which files and what to do about them, and the card says so on the board.
- A Director asked by another agent could still add and change cards on the board in that turn, and a card it added there counted as its own, so it could hand it out later without the owner. No card changes in such a turn now.
- After another agent's turn failed on Gemini, was not started by Codex, or was given up or stopped while Claude Code waited on background work, the owner's next turn still counted as the other agent's: the Director handed nothing out in it. It is the owner's now.
- On a phone, a plan above the box showed next to nothing of its first line, and with a Director's name beside it **Proceed** was off the screen. The buttons have a row of their own now, and the name is short: *With Director*. In the plan's sheet **Cancel** was cut off; its four buttons take two rows.
- On a phone, Home's row for a plan with its Director had no room left for the agent's name. It reads *With Director* now.
- On a phone, a long question, such as a card's whole note to approve, was set as one large heading. It reads as text now, whole as before.
- At 360 px the whiteboard's tools took three rows, and they take two now. With the keyboard up the board uses the room down to it, and words you write near its foot stay in sight above the keyboard.
- At 360 px the Board's longest words squeezed the cards' titles: a phone says *Queued*, *To review* and *Briefing* now, with the whole words on a long press. A room's sheet cut its buttons off, and has **Delete room** on a row of its own.
- When a phone refused the microphone, the App blamed Windows. It points to the phone's settings now.
- When the App went away while its recording was turned into text, the next recording could come back with that one's words. Each gets its own now.
- A tablet's keyboard turned the page into the phone layout while you typed. The page stays as it is now until you leave the box.
- A menu near the window's right edge could open a few pixels past where it should, on a phone off the screen. It stays inside the window now.
- A plan's first line above the box was cut off in the middle of a letter. It ends in … now.
- The box for words on the whiteboard was as wide as the board. It is as wide as its words now.
- When the speaking voice could not be downloaded, the old voice's files were deleted all the same, and the Bridge Service still said that Voice was on. The old files stay until the new ones are here now, and Settings and `unimatrix-bridge-server status` say that the machine hears but can't speak, and why.
- Briefs on the board were cut at 20,000 characters and notes at 4,000 without a word, so an agent could start from half a brief. A brief holds 100,000 characters now and a note 20,000. A longer one is refused, with both numbers and what to do, and never cut.
- A project's conversation from a room could be read by people the project was shared with later, with its pictures and files. It stays the owner's now, in History too.
- On Linux and Mac, another account on the same computer could read the App's keys, and those of the Bridge Service with a window, where your home folder is open to others. Only you can read them now, and what an earlier version wrote is closed to others at the next start.
- On a Mac, speech to text needed macOS 15.4, although UniMatrix is meant to run from macOS 12 on. It needs no more than macOS 12 now.

---

## [0.7.80] — 2026-12-18

### Added
- **Project Director:** a **Director** switch on a project's sheet (owner only, off by default, any agent program, shared projects too) gives the project an agent that leads its work. It learns the project once, keeps stamped notes outside the repository (`project`, `decisions`, `preferences`), reads the repository through `git_status`, `git_diff` and `git_log`, and answers other agents. Told what the owner wants, it puts the work on the board at once and hands the cards out with `hand_out`. They run in numbered batches, each card with an agent of its own and with no Proceed, since the switch is the owner's standing approval. Each comes back for review with exactly what changed, and the Director's `review` moves it to Done or sends a fix, at most twice, before it goes to the owner. See [docs/director.md](docs/director.md).
- **In review on the board:** a card the Director handed out says *Queued by the Director* in Next, and *In review* or *Yours to review* on In progress.
- **Asks by project name:** an `ask` to a project's bare name reaches that project's Director when it has one.
- **The Director in the Bridge window:** a project's sheet there has a Director row, Off or the agent program it runs on, and the project list names that program. Picking another program moves it there with a fresh session and first look, keeping its notes and cards. The App's Director switch is gone, and an App's press is refused.
- **The check on a card:** with a Director on, each of the owner's waiting cards has a ring to tap. A checked card is one the Director may run on its own; an unchecked one it only suggests. Cards the Director writes itself need no check. Before it starts, it says in a sentence or two what it understood and which cards it starts.
- **The Director answers its agents:** a step one of its agents asks leave for, or a question it asks, goes to the Director, which answers with `answer_agent`. It allows what the card needs in the folder and passes the owner whatever reaches outside the machine, and anything it is unsure of.
- **Batches side by side:** a Director numbers its cards in batches. A batch's cards run at once, at most four, each in a git worktree and branch of its own; once each is reviewed, the branches are merged onto the repository's branch, in a worktree of the Bridge Service's own, and the next batch starts from the merged work. A conflict goes back to the card's own agent as a fix round. The App's Next column shows the batches in order with a thin line between them.
- **The round's check starts by itself:** once a round's last batch is through and merged and the Director's turn is over, the Bridge Service adds *Check: …* on the project's own program, with each card's commits, changed files and its agent's report. Its report lists the files it names with the cards that changed them. The Director's `review` fix on the check names the cards to send back, each to its own agent as a fix round, and the check runs again from the start until it is green. A `check` tool starts one earlier; the batches after it wait for it.
- **Nothing waits on an idle Director:** a Director that work waits on while it runs nothing is woken once it has been quiet for five minutes: a card in review, an agent's ask, a card the owner checked, a card held up in Next or back in To do, or a merge that collided. One nudge for each thing, a back-off when nothing comes of it, and the owner's phones are told once if the nudges stop.
- **A Director's whiteboard:** a Director has the whiteboard every conversation has. It looks, draws and puts choices on it as its own, from the App on a computer or a phone.
- **Times in a conversation:** each message shows when it came, beside who wrote it: the time today, *Yesterday* and the time, the weekday within the week, and the date before that. Plan lines and images have theirs at the end. The whole date and time is the tooltip of that time alone, so nothing pops up over the words.
- **The Director approves its agents' plans:** a plan one of its agents presents, on Claude Code, Codex or Gemini and also once its card is done, goes to the Director instead of waiting for the owner's Proceed. Its yes has the plan carried out as its own work, one at a time with its cards, and it hears what came of it; its no reaches the agent with its words. The App shows such a plan as *With Storefront Director*, with Proceed still there for the owner. A plan the Director leaves unanswered, or holds when it is switched off or the owner steps in, goes to the owner.
- **Directors in Rooms:** a project with its Director switched on sits in a room by its Director, in the Director's own conversation and named *Storefront Director* on the room's chips, members bar, `@` picker and posts. The owner's post there is the owner's word; another seat's post or ask is another agent's, in which it hands nothing out. Its asks in the room keep the room's loop prevention, and switched off mid-room the seat goes back to the project's agent. A shared project's seat stays its agent's. See [docs/rooms.md](docs/rooms.md#directors).

### Changed
- A Director's instructions are written to `DIRECTOR.md` in its own folder at every start. Claude Code loads the file itself, and Codex and Gemini are told the same text, so none of it goes on a command line however long it grows.
- Every Director puts what the owner asks for on the board first and tells them so in a sentence. A brief that needs facts from the code is written by a read-only agent of the Director's, straight onto the card.
- A Director's agents go to History by themselves once their card is done and the check covering it passed, unless the owner wrote to one or it still plans or asks.
- A Director's agents write their answers to the Director and speak aloud only when the owner talks to them.

### Fixed
- Moving a project's Director to another agent program in the Bridge window, or switching one on there, closed the Bridge Service at once, and every agent with it: the window's own thread started the Director's session, which runs only on the Bridge Service's async runtime. The switch, and a higher number of agents at once, start their work there now, and a conversation started anywhere else is refused with a reason instead.
- A panic in the Bridge Service on a computer reached no log, since its usual message goes to a console the Bridge Service does not have, so a crash left nothing that said why. `bridge.log` now has what it said, where and on which thread.
- An agent of a Director's that was told something after its card was done could end in a plan waiting for the owner's Proceed, and its planning turn kept the project's folder, so the Director's next card waited all night. A card that is done or the owner's gives the folder back at once now, even while its agent plans or answers: only approved work holds a folder.
- A Director's first look at its project that was stopped or failed counted as done, so it was never taken again. It counts once it finishes now.
- A session the Bridge Service runs itself is no longer taken for one at work in a terminal when it checks whether something else changes a project's folder. Gemini says such a session runs a turn for as long as its process is open, which kept a Gemini Director's cards from starting.
- Requests an agent makes at once, such as from several helpers, could replace one another, so one of them was never answered and the agent waited for good. They queue now on Claude Code, Codex and Gemini: the owner or the Director sees one at a time, each is judged when its turn comes, and every one gets an answer.
- A machine that answers the App shows as online, with its agents, whatever the Task Hub last said of it. The App showed it offline when the Task Hub had lost sight of it.
- A conversation's bar too narrow for one line, such as beside Home, put Open in terminal and Move to History on top of its board card and Whiteboard. Where it is that narrow, what to do now goes up beside the way back, and the agent's name, its conversation, board card and Whiteboard have the line under them. Where even that line is short, the conversation's title gives way first, and then the board card and Whiteboard go under the name.

### Security
- A Director changes nothing itself: its rule refuses every step that would change the project, on Claude Code, Codex and Gemini and for the helpers it starts, and no Proceed, Start, terminal or board card makes it carry work out (`bridge/core/src/director.rs`). Its git tools are held to the project's folder and fetch nothing.
- `hand_out` and `review` are served only in turns the owner's words or a report on its own work started, never once another agent's message is part of the turn. Each card handed out has a single-use grant with its brief's fingerprint, and the press that switched the Director on is recorded with it (`crates/cards/src/directing.rs`).
- What an agent changed is read from git trees written from a copy of the index, so the owner's own index stays as it is. A card holds the folder from its start to the Director's verdict.
- In a turn its own work started, a Director hands out only cards it wrote and cards the owner checked. The check is a signed, owner-only instruction (`InstructionKind::Approve`), kept with the fingerprints of the card's title and brief, so a rewritten card loses it. An agent's ask for a secret never reaches the Director.
- A Director's conversation is its owner's alone, also in History after the project is shared. What the standing approval does not hold is in [docs/security.md](docs/security.md).

### Documentation
- Added `CHANGELOG.md` covering versions `0.5.0` through `0.7.2`.
- Updated `README.md`, `docs/development.md`, and `docs/using-unimatrix.md` for multi-agent cards, the unified bottom talking bar, Whiteboard, `unimatrix-client` / Playful, live presence, and helper activity.
- Refreshed UI screenshots in `docs/images/` (including `whiteboard.png`).

---

## [0.7.2] — 2026-12-16

### Added
- **Subagent helper activity:** the Bridge Service now tracks confirmed subagents/helpers spawned during a turn and reports short activity labels on the parent conversation without turning helpers into separate addressable cards (`bridge/core/src/helpers.rs`).

---

## [0.7.1] — 2026-12-16

### Fixed
- **Codex whiteboard MCP quoting:** passed the conversation whiteboard MCP URL and env-var config to Codex without quotes that a Windows `.cmd` shim could alter.

### Tests
- Expanded client and UI test coverage for sending a whiteboard from the client, pasting pictures, multi-agent selection, creating new agents, and offline machine handling.

---

## [0.7.0] — 2026-12-16

### Added
- **Collaborative Conversation Whiteboard:** every conversation now includes a persistent whiteboard on its machine (`Whiteboard` under **Board** in the side menu, or under **More** on phones):
  - Drawing tools: select/move, pen, text, arrow, box, ellipse, eraser, four colors, image upload/paste/drop, undo/redo, **Fit**, and zoom/pan.
  - Live 1.5-second incremental polling (`since` revision) so agent drawings appear in real time.
  - Sending any message from the bar while the whiteboard is open automatically attaches an offscreen snapshot signed via `attachment_sha256` whenever the board has changed (or send with an empty box to share the board alone).
- **Agent Whiteboard MCP Tools:** `whiteboard_look`, `whiteboard_edit`, and `whiteboard_choices` served per-conversation on `unimatrix-bridge` across **Claude Code**, **Codex**, and **Gemini (`agy`)**, as well as terminal sessions via `unimatrix`:
  - Agents draw back in violet and place numbered images on the board (replacing the legacy thumbnail strip on `0.7.0+` Bridges; older Bridges keep the strip).
  - `whiteboard_choices` arranges 2–8 numbered visual options for interactive **Pick** selection.
- Added [docs/whiteboard.md](docs/whiteboard.md) documenting the UI, Bridge routes, MCP tools, and cross-agent measurements.

---

## [0.6.1] — 2026-12-16

### Added
- **Unified bottom talking bar:** one bar talks from every screen (Home, conversations, rooms, board, whiteboard). The orb sits large in the middle of Home and shrinks into the start of the bottom bar on every other screen.
- **Per-agent small orbs:** every agent displays its own status orb on its Home card, in the side menu, on its Board card, in rooms, and at the top of its conversation (using the orb's state colors, plus amber when waiting for you).
- **Expanded side menu:** lists every project with its agent-switcher mark, a **`+`** button to spawn a new agent immediately, its individual agents underneath, and per-device **Hide** / **Show** for rarely used projects.

### Fixed
- Read replies now remain marked as read after returning from a conversation, and clicking an agent in the side menu opens the exact agent selected.

---

## [0.6.0] — 2026-12-15

### Added
- **Shared client crate (`unimatrix-client`):** extracted the UI-agnostic client core (machine links, SPAKE2 pairing, rooms, files, alerts, secrets, Task Hub registration, mDNS discovery, and Opus voice codecs) from `app/src-tauri` into `crates/client` so both the classic **UniMatrix App** and sibling clients such as **Playful** run on the same core.
- **Live coworker presence (`POST /v1/presence`):** lightweight in-memory presence tracking (35 s heartbeat) on the Bridge Service reporting who is online, active project/card, activity state, avatar (`color`, `accessory`), and client tag, gated by project sharing permissions (unshared projects redact to lobby).
- **Structured activity kinds & model selection:** Bridge reports structured activity kinds and supports choosing agent + model when creating a new conversation; App **Settings** leaves model selection to each Bridge by default unless explicitly chosen, with a **Refresh models** action beside the pickers.

### Fixed
- **App ID startup race condition:** App ID is now created once under the session lock, Task Hub binds tokens to their `app_id`, and direct connections to unpaired machines clearly report *"not paired with this App"* instead of *"offline"*.

### Documentation
- Replaced the long single-file README with a shorter visual tour, demo screenshots in `docs/images/`, and modular guides under `docs/` (`install.md`, `using-unimatrix.md`, `phones.md`, `voice.md`, `rooms.md`, `board.md`, `secrets.md`, `security.md`, `hosting-task-hub.md`, `building-phones.md`, `development.md`).

---

## [0.5.1] – [0.5.4] — 2026-12-14

### Added
- **Many agents per project:** a project can now run multiple concurrent conversations side-by-side instead of one, optionally capped via **Agents at once** in Bridge Settings or `unimatrix-bridge-server agents-at-once <n>|any` (unlimited by default; excess **Proceed**, board, or scheduled runs wait as **Queued**).
- **Per-agent tiles & renaming:** each open conversation is numbered within its project (`Storefront #2`), can be renamed by clicking its name (`POST /v1/cards/{id}/name`), and has independent selection, mute, **To** badge, grid position, and voice announcement.
- **Live terminal tiles:** terminal sessions open for 10+ seconds in a project folder automatically get their own tile on Home and remain visible while open in the terminal (**Clear** and **Move to History** wait until the terminal closes).

### Fixed
- Backwards-compatible agent numbering for conversations hosted on older Bridges, plus phone tab-bar layout fixes when many agents are active.
- **Clear** on Gemini conversations now holds cleanly while Gemini still reports a stopped session as running (restoring only when new output arrives in the terminal, matching Codex).

---

## [0.5.0] — 2026-12-13

### Highlights
- Baseline **HyperCoherence Labs** release (`FSL-1.1-ALv2`).
- Unified command center for **Claude Code**, **Codex**, and **Gemini (`agy`)** across Windows, macOS (Apple Silicon), Linux, headless servers (`unimatrix-bridge-server`), Android, and iPhone.
- Read-only planning by default with cryptographically signed **Proceed** approvals (behind biometrics on phones), per-project agent switching, local voice STT/TTS (Fluid Speech Pro + Phonon 31M + Opus), Project Boards, multi-machine Rooms with agent-to-agent `ask` and Git tripwire, Secrets Vault & outbound API Proxy, Files delivery, role-based project sharing, and account-free end-to-end sealed Task Hub + direct LAN mDNS discovery.
