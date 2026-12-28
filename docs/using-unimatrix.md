# Using UniMatrix

## Bridge Service tray

On Windows, the Bridge Service starts in the system tray once it has at least one project; until then it opens its window so you can finish setup. While Claude Code, Codex or Gemini is missing or not signed in, the window lists the three with **Install** and **Sign in**, before the first project under **Projects** and later in **Settings** ([Agent programs](install.md#agent-programs)). Click the tray icon to open the window. Its tooltip shows whether Apps can reach the machine and how many agents are running.

Closing the window leaves the Bridge Service running in the tray. To stop it completely, choose **Quit Bridge Service** from the tray menu, which asks for confirmation if an agent is currently running (quitting stops active agents).

## Updates

On Windows, a small blue icon left of **Minimize** in the App and the Bridge Service says that a newer version is out. The tray icon's tooltip says so too, and one notification comes for both programs.

Press the icon to see what is new. **Download** brings the installer into your Downloads folder, and once it is checked the button says **Install** and opens it. Nothing installs by itself, and the installer updates every part you have on that computer.

**Check for updates** in **Settings** (in the App under **Machines**) switches this off for both programs. With **Notice sound** off, the App leaves the notification to the Bridge Service. A program with its Task Hub off doesn't look for updates. See [what is sent and checked](security.md#checking-for-updates).

## Home

**Home** is the command center where you talk to every agent across all your machines from one screen.

- **The orb** sits large in the middle of Home, with whom you talk to under it (**To** *Storefront #1* *Mobile App*, solid blue while recording). On every other screen it shrinks, with those names beside it, into the start of the **bar** along the bottom of the window, which also holds the message box, **Replies** and **Send**. The same bar talks to an open conversation and to an open room.
- **Agent cards** surround the orb—one machine on each side and additional machines in a horizontally scrollable row along the top. Cards are as wide as Home allows: wider on a large screen, narrower in a small window or beside an open conversation. A card shows the agent's name, what it is doing, and the title of the [board](board.md) card it works on, or its last reply when it works on none. **Details**, at its bottom left, opens the conversation. The tooltip on its name shows its machine, online status, agent program, model, and access level. Beside its name sit **Mute** and the **settings** gear (or right-click), opening the project's sheet with its details, voice, **Auto-approve**, **People**, **Replay**, and **Board**.
- **Machines without projects** appear as slim outlined tiles showing their name, OS, and status (not paired, offline, or no projects).
- **Custom layout:** on wide windows, drag any card anywhere around the orb (snapping to a faint grid; cannot drop onto the orb). Pull it at any point but its buttons, its name and its rows of agents, so by its text too. It lifts after a short pull, so a click whose hand slips a little still picks the agent. Cards make room for each other: when one comes out, grows or is dropped, those in its way glide aside, and go back once there is room. A card you placed holds its spot before one you didn't, the one you placed last longest. When Home is too full for a placed card, it waits in its machine's column. Card positions are stored proportionally per device so they adapt when the window resizes. Minimize a machine's tile into the side menu with its minimize button, or reset layouts via **Card positions** in Settings. On phones, cards appear as a swipeable row along the top.
- **Home follows the work:** an agent's card is on Home while it works, waits for you (a plan, a permission, a question or a Director's decision), is queued, asks or is asked by another agent, is open in a terminal, or has a reply you have not read yet, and also while an agent it started is on Home. Once you have read its reply and left its conversation, its card goes; the agent stays in the side menu.
- **Agents started by agents:** an agent started by another one, such as by the project's Director, is a row at the foot of that agent's card, with its small orb, its mark, its name and what it is doing, and under them the title of its board card. An agent a Director started keeps that title until it goes to History, also once the card is done. While it speaks, its row is lit green, and not the card around it. A click opens its conversation, **Ctrl** or **⌘** adds it to those you talk to, and a right-click opens its sheet. It gets a card of its own while it waits for you. The card of the agent that started it stays on Home as long as one of its agents is there, also while that agent itself is idle.
- **Clearing finished work:** **Clear** on a card, or **Move to History** in an agent's sheet, moves its conversation to History and takes the agent out of the side menu. A card that came onto Home solely to answer another agent goes again by itself.

### The side menu

Under the section words, the side menu lists every project, under its machine's name when more than one machine has projects. Use the agent's mark to pick another agent. Click the **settings** wheel to the left of **+** or right-click the project name to open its sheet. **+** makes another agent in the project at once and picks it to talk to. Under each project are its agents (*Storefront #1*, *Storefront #2*), each with its own small orb.

- **Click** an agent to talk to it, from any screen; **Ctrl** or **⌘** adds it to those picked. While a conversation is open, a click opens that agent's conversation in its place, and **+** opens the new agent's. **Double-click** opens its conversation, and **right-click** opens its sheet with **Open** and, once it is done and not open, **Move to History**.
- An agent's name is **bold** while it waits for you and **blue** while it is picked.
- Work in a **room**, or in a **terminal** outside any of these conversations, has an entry of its own under its project's agents for as long as it lasts, with the room's name or *Terminal*, a small orb, and the step in its tooltip. A click on the first opens the room, and on the second does what the project's row does. A phone has each as a row on Home, which a tap opens.
- **Hide** a project you rarely use from its sheet. Hidden projects wait behind **Hidden · n** at the end of the list, which lists them with **Show**. Hiding is kept on this device only, and a hidden project's agents still come onto Home while they work or wait for you. On a phone **Hide** is in the project's sheet too, and **Hidden** is the last row on Home.
- **Width:** drag its right edge to give names more room; double-click the edge for the usual width. With the keyboard, Tab to the edge, use the left and right arrow keys, and press Enter for the usual width. It is kept on this device. In a small window the side menu gives way to the page and widens again when there is room, and a conversation that no longer fits beside Home takes the page.

### Usage

A ring for each of Claude Code, Codex and Gemini, beside the settings gear at the foot of the side menu, shows how much of its plan is left, with the program's mark in the middle. The figures come from the program's own sign-in on your machines and use nothing of the plan.

- The ring shows the limit with the least left, of those that cover the whole program. It is near black, **amber** at 25% left or less and **red** at 10% or less. A limit on some models only, such as Claude Code's on Fable, is in the tooltip and the sheet and never on the ring.
- **Hover** over a ring for each limit, what is left of it and when it resets. **Click** it for **Usage**, the sheet with every limit of all three, and **Refresh**. Figures are read again every five minutes while an App is open.
- A pale ring is out of date: its program could not be read the last time, its figures are older than a quarter of an hour, or its limit has begun again since. The tooltip says how old they are, and the sheet since when. A program that has not been read has no ring, nor has one signed in with an API key, which has no plan.
- With several accounts for one program, its ring is the one with the least left and its tooltip names the machine. The sheet lists every account under the names of its machines.
- On a **phone** the rings are in the top bar, beside the gear. Tap one for the sheet.
- Only the owner's Apps show them. Someone you let in to a project sees none of it.

The Bridge Service also reads usage before it starts work on its own, such as a scheduled run or a Director's card, even with no App open. It holds a new start when the least that is left, of the whole program or of the model it would use, is below the **Usage floor** in its Settings. At the default of 10%, a start with 9% left waits and one with 10% goes ahead. A limit that has begun again since doesn't count. A reading that failed or is old counts as unknown, even while the ring still shows earlier figures, and with unknown usage the work starts. A program without a quota always can.

When the work is tied to one program, you may be asked to **Spend once**, to **Use** another program for this run, or to **Hold** it. Skipping the question allows nothing. Held work goes on once there is enough left or you lower the floor. Conversations under way, and whatever you start yourself, are never held. A held scheduled run keeps its time, and the usual rules for a missed run apply.

### Reading a card

Each card is one agent: one open conversation of its project, named with the project and, when the project has more than one, its number (*Storefront #2*). Click the name to give it one of your own, kept on its machine for every device. **New agent** in a card's sheet, or in a conversation's picker, starts another beside it. A card shows what the agent is doing in plain words (*Reading a file…*, *Searching…*, *Thinking…*, with the exact step in its tooltip), what it is about, and any decision waiting on you. **Details** opens the full conversation; on a phone, a tap on the row does.

- What it is about is the title of the **board card** it works on, with *and 2 more* when it carries out several. Its last reply is in the tooltip then. An agent that works on no board card shows its last reply, and one that waits for your decision shows what the decision is about. On a phone the title takes the place of the step too, which the conversation shows.
- The open **conversation** has the title at its top, on a phone under the agent's name, and keeps it once the card is done. A press on it opens the board card over the conversation, with its brief; with several under way it opens their board. Home shows titles for machines whose Bridge Service is new enough; with an older one only the conversation does.

- Each agent has its own **small orb**, on its card, in the side menu, on its Board card, in a room and at the top of its conversation, in the big orb's colours: blue-grey and breathing while ready, rose in a slowly pulsing ring while it waits for something other than you, purple while thinking, teal while working, green while speaking, amber while it waits for you, and grey while its machine is offline.
- A **rose** orb waits on another agent's answer, or belongs to a Director's agent that is done with its card and stays until its work is through. Its tooltip says what it waits for: *Waits to be merged* or *Waits for the Director*, and with the Director off *Waits for the check*. After that the agent goes to History by itself.
- Decisions waiting on you always take priority: a card showing a plan reads *Waiting for you*, and other working conversations in the same project are counted alongside (*Reading a file… · 1 more at work*).
- An agent's helpers (the subagents Claude Code, Codex, and Gemini start in a turn) are counted after its step (*Reading a file… · 2 helpers*), and once its turn has ended with only its helpers still running, the card reads *Waiting for 2 helpers*. The status's tooltip names each helper's task, a phone's Home shows the same words where it shows an agent's steps, the side menu shows the number beside the agent's name, and the conversation lists each helper under the agent's steps until it finishes.
- Under a plan, the card summarizes what it is about with **Later** (sends it to the [Board](board.md)) and **Proceed**.
- Under a permission prompt, it shows **Allow**; under a short question or a Director's decision, its options appear as buttons (or **Answer**). **Cancel**, **Deny**, **Always**, and free-text answers live inside the conversation and under [Decisions](#decisions), and so do secret requests (see [Secrets](secrets.md)).

### Selecting agents, colours, and motion

- Click a card, or an agent in the side menu, to talk to it; hold **Ctrl** or **⌘** (long-press on a phone) to select multiple agents so one message or voice recording goes to all of them. Click a name at the orb to drop that agent.
- **Colour meanings:**
  - **Blue** only ever means whom you are talking to (picked card is filled and ringed in blue).
  - **Green** glow means an agent is speaking aloud.
  - **Teal** means an agent is actively working.
- **Animated lines** connect the orb to every card: blue light travels outward when you send, green light returns when an agent speaks or asks a question, and teal pulses appear while an agent works. With reduced motion enabled, lines remain static.
- **Auto-approve** (in a card's sheet) switches that project to Full access on its machine (signed like Allow): after Proceed, the agent runs commands without asking, while plans still require Proceed.
- **Mute** (the crossed blue speaker on a card) silences that one agent on this device while keeping its text and all other agents' voices active.
- **Mute everything** (the speaker between the usage rings and the settings gear, on a phone in the top bar) silences the whole App on this device: every agent, the announcer and the notice sounds. It stops what is playing, and is blue and crossed until you press it again, also after a restart. What was said meanwhile stays as text and is not played later. Messages you type meanwhile are answered in writing, as with **Answers aloud** off. Agents muted one by one stay muted, and a voice you try in an agent's sheet still plays.

Steps show as they happen away from home too, when the Task Hub and Bridge Service are up to date. The Bridge Service sends the first change in activity immediately and groups rapid steps into updates every 200 milliseconds. With an older Bridge Service or Task Hub, the App polls every 2 seconds (`GET /v1/activity`) and reads each active conversation every 3 seconds. A phone pauses these updates in the background. A minimised desktop App keeps following them. The Bridge Service derives live status from what Claude Code, Codex, and Gemini report as they run and from their session files, keeping the last eight steps in memory only.

## Decisions

**Decisions**, after Home in the side menu and in a phone's tab bar, has everything that waits for you, over all projects and machines: your Directors' decisions, agents' questions, plans, permissions and secrets. The number beside it says how many there are.

- **Waiting** lists them by project. The project that has waited longest comes first, and in it the oldest. Each says whose it is and since when, and you decide right there, as in its conversation. A plan shows its first lines, and a press on them opens it whole. On a project someone shared with you, only what you may decide is listed.
- **Trust** or **Leave off** answers what a project brings that an agent program would run by itself as it starts. **Answer** opens the commands. Until **Trust**, Claude Code works there without the project's own settings, and Gemini doesn't start ([why](security.md#a-projects-own-start-up-commands)).
- **Talk** opens the conversation with that one on top. A Director's decision stays open while you talk it over. An agent's own question, a plan and a secret request are turned down by what you write, as in any conversation.
- **Decided** keeps what your Directors' decisions were settled with, the newest first. The tooltip says who settled it, whether it was picked or said, and what the answer was before. Press one to see its options: another pick changes the answer, and **Talk** opens the Director's conversation. While the Director is switched off it can only be read. Plans, permissions and agents' own questions are not kept there.
- **Secrets** has what agents may use now, with **Take back**, and the log of every use. See [Secrets](secrets.md).

A Director's decisions need a Bridge Service that is new enough on its machine. With an older one the rest is there all the same.

## Spoken

**Spoken**, in the side menu and under **More** on a phone, has every line agents said aloud, on all your machines, newest first: who said it, the words in full, where and when. It is the place to look when somebody was talking and you missed who. A line is there also when it wasn't heard, such as from a muted agent or with **Answers aloud** off.

- **Press a line** to open it where it was said, with that agent as the one you talk to. A line from a room opens the room, with that agent picked to answer.
- **The speaker** on a line plays it again, however old it is. It is there only where the line would be heard: with **Answers aloud** on, on a machine that is online and speaks, from an agent you haven't muted.
- **Where** is the room for a line said in one, and the title for a conversation in History, as its agent's number may be another's by now.
- **The project filter** at the top shows one project's lines. **Earlier**, under the list, brings the ones before.

What the App reads out by itself isn't listed: the announcer's "… finished its task", and why a task couldn't be finished.

Spoken needs a Bridge Service that is new enough on each machine. The lines of a machine with an older one are missing, and the App can't tell that they are.

## History

**History** has two lists, **Conversations** and **Cards**, each with a project filter. **Cards** has the board's completed and deleted cards (see [The board](board.md)).

**Conversations** lists every conversation, open or closed, alongside the Claude Code, Codex, and Gemini sessions started in a terminal inside your project folders over the last 30 days, newest first. Each row has its title, its project with the machine as the tooltip, its agent program, how it stands and when it last changed. An open conversation says what its agent does or waits on, and **Open** when it rests. **Terminal** is a session started in a terminal, or a conversation open in one, and **Live** a session written to in the last two minutes, which may still be open there. A session you have carried on in the App is listed once, as its conversation. A room's open conversations are in the room.

- **Terminal → App:** opening any terminal session converts it into a UniMatrix conversation waiting in *Your turn*, so your next message from desktop or phone continues the exact same session.
- **App → Terminal:** clicking **Open in terminal** inside a conversation opens that session in a terminal window on its machine. While that terminal is open, the App displays it without sending messages, and anything you type in the terminal appears in the conversation.
- **Agents look them up:** say *"Codex was working on this yesterday"* to any agent, and it finds that session and reads it. It sees the project's conversations in the App and in History, and its terminal sessions on that machine, whichever agent program ran them: who said what and when, what the agent did in short steps, and how it ended. It reads no other project's sessions, no room and nothing on another machine. A [Director's](director.md) conversations are read by the Director alone.

## Conversations

**New conversation** picks a project and sends your first message. Each conversation keeps a live Claude Code, Codex, or Gemini session running on its machine so replies start immediately.

- **Read-only planning and questions:** every turn starts read-only (plan mode for Claude Code, Codex, and Gemini). Reading project files, searching the web, and read-only commands proceed automatically; modifying steps are refused. Questions appear below the conversation one at a time with numbered options (keys `1`–`9`), **Skip**, or a free-text reply box. [A Director's decision](#a-projects-director) has no Skip and stays until it is settled.
- **Plan before changes:** a compact bar above the input box keeps the plan within reach (**Plan**, first line, status—*Waiting for you*, *Being revised*, or *Carrying out*—and **Proceed**). Click the bar or the plan line in chat to open the full plan sheet with **Cancel** and **Proceed**. Typing in the box automatically revises the plan without needing to cancel first. Pressing **Proceed** cryptographically signs that exact plan on your device; once finished, the next turn returns to read-only mode.
- **Permissions:** actions outside a project's edit scope prompt for **Allow**, **Deny**, or **Always** (for the rest of the conversation). Full-access projects allow commands automatically after Proceed.
- **Usage floor** in Bridge Settings applies to this machine. Enter a whole percentage from 0 to 100. Zero turns the floor off. On a headless Bridge use `usage-floor 10` to restore the default.
- **Cards at once**, **Look-ups at once** and **Longest brief** in Bridge Settings are this machine's limits for a [Director's work](director.md). A change counts at once, and an emptied field goes back to its usual number. On a headless Bridge use `cards-at-once`, `lookups-at-once` and `longest-brief`.
  - **Cards at once:** how many of the cards a Director hands out are worked on side by side, from 1 to 20, usually 4. It counts nothing else, while **Agents at once** counts every agent at work in a project's folder. A higher number starts waiting cards right away, and a lower one stops none at work.
  - **Look-ups at once:** how many agents a Director may have looking something up, from 1 to 20, usually 5.
  - **Longest brief:** how many characters a card's brief may have, whoever writes it, from 20,000 to 200,000, usually 100,000. A longer one is refused, never cut. Briefs already on the board stay as they are and still run.
- **Worktrees** in Bridge Settings is where a Director's agents work side by side on this machine: **UniMatrix's folder**, on Windows the **Project's drive**, or a folder you choose, such as on a drive with more room. It counts for new work only. If the folder you chose is gone, new work goes in UniMatrix's folder and the row says so. See [where worktrees go](director.md#batches).
- **Concurrency, helpers, and background work:** a project can have as many agents as its folder could have terminals. Each open conversation is one, with its own card, and they plan and carry out plans side by side. **Agents at once** in Bridge Settings (`agents-at-once` on a server) caps how many work in one project, a terminal session included; it is empty, meaning no limit, unless you set it. Past the cap, a Proceed waits as **Queued** until another agent finishes. Confirmed subagents/helpers spawned during a turn show on the parent's card and in its conversation (see [Reading a card](#reading-a-card)) rather than opening separate cards. Turns waiting on background tasks show *Waiting for background work* and continue automatically when results return (a 30-minute timeout frees the folder if background work stalls).
- **Pictures and files:** press the **+** in the message box to pick pictures and text files, drop them on the box, or paste them with **Ctrl+V** or **⌘V**, up to four together for one message. Each shows in the box with a × to take it off, and goes with your words or alone.
  - **In the conversation** a picture is a thumbnail under your message and a file is its name. A press opens either.
  - **A text file** is anything that is text, whatever its name ends in: notes, a CSV, a log, source code. It can have up to 4 MB. PDFs, Word files and ZIPs are refused. The agent reads the file, and nothing in it is run or put into the project.
  - **On a phone** the + opens the system's own picker. On an iPhone that has the camera too.
  - **When the clipboard has words** as well, the words are pasted.
  - **The machine's Bridge Service** has to be new enough, and the App says so when it isn't.
  - **A [room](rooms.md#talking-and-routing)'s box** takes both too, once every machine in the room is new enough.
- **Queued messages and controls:** you can send messages while an agent works; they show as **Queued** until the agent picks them up after its current step. **Stop** halts the turn while keeping the conversation. **Move to History** archives the conversation and opens a fresh one with the same agent. On a project's Director the old one can only be read from then on, and the fresh one carries on its notes and its work. Press **Escape** or the top-left Back button to return to Home, Decisions, Spoken, or History.
- **Times:** each message shows when it came, beside who wrote it: the time today, *Yesterday 13:18*, the weekday within the last week, and the date before that. Hover over the time (long-press on a phone) for the whole date and time. Messages read in from a terminal session show none, since only the moment they were read in is known.
- **Phone biometrics:** on Android and iPhone, **Proceed**, **Allow**, **Always**, and enabling **Auto-approve** require fingerprint, face, or screen lock. Sending a message, answering a question, Cancel, Deny, Stop, and turning Auto-approve off do not.

## Whiteboard

**Whiteboard** (under Board in the side menu, under **More** on a phone) is a canvas for the conversation you're talking to.
- **Drawing:** draw, write, put down arrows, boxes and pictures, or paste text and pictures onto it.
- **Pages:** **New** starts a blank page and keeps the ones before, and the arrows beside it turn them. The agent works on the page you last started, drew on or sent.
- **Clear:** empties the page on screen; one **Undo** brings it all back.
- **Sending:** while it's on screen, anything you send from the bar takes the page along when it has changed, and Send with an empty box sends the page alone.
- **The agent's side:** the agent looks at it with its whiteboard tool and draws back in violet. Every picture it shows goes on the board with a number, which is how the conversation names it.
- **Choosing:** tap a picture to see it large. When the agent offers concepts, **Pick** tells it which one.

See [The whiteboard](whiteboard.md).

## Your name and multi-person conversations

**Your name** (at the top of the App's **Settings**) is stored locally on the device and signed with every press, so messages reach agents as *Robin said: …* and system notices use your name rather than "the user".

Several people can participate in one conversation from their own Apps (see [Sharing projects with people](people.md)); messages from other participants appear on the left in grey under their name. Rooms address you by the same name.

## Switching a project's agent

UniMatrix never locks a project to a single AI vendor. As a project's owner (when a machine has more than one agent enabled in Bridge **Settings → Agents**), you can switch a project between **Claude Code**, **Codex**, and **Gemini (`agy`)** anytime:

- **In the App:** tap the agent mark on a Home card, in the sidebar, or on a phone row to open **Agent for \<Project\>** and pick another agent. You can also change it from the Bridge Service window under **Projects**.
- **What stays:** the project keeps its **Board** (all cards, notes, and briefs) and its **History**. Earlier conversations stay with the agent they started with, while new conversations and newly started board cards run on the newly picked agent using that agent's model choice from **Settings**.
- **Fresh session context:** agents do not share vendor session memory; the newly selected agent picks up context from the project folder and its board.

## A project's Director

In the Bridge Service's window, a project's sheet has a **Director** row under Access: **Off**, or the agent program it runs on. The App has no switch for it. Once a program is picked, the project gets one more agent, *Storefront Director*, first under the project in the side menu. The first time, it learns the project and tells you how it sees it and what it would do next.

Tell it what you want done, or ask what comes next. It writes the cards and hands them out to agents of its own, side by side where they don't collide, with no Proceed: switching it on is your approval. Its agents are named *Storefront Agent*, or *Storefront Agent #2* when the project has several. A card is done once its agent is, and the next ready card starts at once unless **Next** is locked. The Director has a look at the work, and a check builds and tests it, while other work runs. Faults go back to the agent behind them, and it tells you when the work is through. It never changes a file itself. On the board its cards say *Queued by the Director*, and *In review* only when an agent didn't finish, or *Yours to review* when one waits for you.

On the **Board**, press **Lock** at the top of **Next** to hold new starts for this project on every device. You can still change and move cards. Work under way and scheduled runs continue. **Unlock** lets the Director’s ready cards start at once. Cards you queue yourself still need **Start** or your approval of an agent’s request. On a shared project you need **Proceed** or **Allow** to lock or unlock.

What it leaves to you is a **decision**: a question whose first answer is the one it recommends, with the board card it is about and what waits on it. It stays above the box while you talk, while the Director works and after it answers, until it is settled. Press an answer, write your own under **Other**, or say it, such as *go with Postgres*. **Hide** folds it to one line. With several open it says *1 of 3*, and **Next** turns to the next one. All of them are under [Decisions](#decisions) too, where you can change an answer later.

When another agent asks it for a card, such as for a bug it found, you are asked: **Put it on the board**, **Put it on the board and run it**, or **No**. The other agent has its answer at once and doesn't wait for yours.

When its conversation has grown long, **Move to History** in it starts a fresh one that knows its notes and the work under way.

You can move it to another agent program in the Bridge Service window at any time, also when the one it runs on is at its limit. It is given what you said and what it answered, brings its notes up to date from that, and tells you what it carries on with and what is still open.

Write to one of its agents, or stop it, and that card is yours. Switched off, nothing more starts, cards not started go back to To do, and those under way wait for you. Its notes stay. See [The Director](director.md).

## Models

The App's **Settings → Agents** lists the models offered by Claude Code, Codex, and Gemini on each machine, with a **Refresh** action under the pickers to reload available models on demand. Your chosen model is signed with every message so the machine runs only what you picked:

- Leaving a model unselected in **Settings → Agents** lets each Bridge use its own default (Claude Code defaults to Opus; Codex and Gemini use their own defaults).
- **Reasoning:** where a model offers reasoning levels, a second picker beside it sets how hard the agent thinks. A machine's own default is set in Bridge **Settings → Agents**, beside its default model. What runs is, in order: the reasoning picked for a board card, the one picked in the App, the machine's default, then the agent program's own. Without a pick in UniMatrix, Codex uses the reasoning level set in Codex itself. The project's sheet shows the pick, the agent's sheet shows the level it last used (or **Default** if unknown), and each helper's level appears beside its task when known. Gemini carries its level in the model's name.
- New conversations can also pick a specific agent and model when created.
- Lightweight models (Haiku, Gemini Flash, and GPT-OSS) are intentionally excluded.
- No API keys are held by the App—each agent uses its own sign-in on its machine.
- If Codex reports a model is unsupported with a ChatGPT account, check the Codex CLI version on that machine. **Edit message** pulls a failed transcription back into the box, and **Codex model** applies to this App only when explicitly selected.
