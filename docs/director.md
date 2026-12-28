# The Director

A project can have a Director: one agent that leads the project's work for its owner. It talks with the owner, reads and researches, keeps notes on the project, writes the board's cards and hands them out. An agent of its own carries out each card, batch by batch: the cards of one batch side by side, each in a git worktree of its own. A card is done once its agent is, and the next ready card starts at once unless **Next** is locked. The Director has a look at what each agent did, and one check card builds and tests a round's work, both while other work runs. It sends a real fault back to be fixed, and reports when the work is through. It never changes the project itself.

Switching it on is the owner's standing approval of the work it hands out, so no card waits for a Proceed. On its own it runs only the cards it wrote and those the owner checked on the board. When its agents ask leave for a step, ask a question or present a plan, the Director answers them. It passes the owner what leaves the machine, secrets, and what it is not sure of. What only the owner can decide it puts to them as a [decision](#decisions), and works on meanwhile.

## In the Bridge window

A project's sheet in the Bridge window has a **Director** row, under Access: **Off**, or the agent program it runs on, one of those the machine offers. It is off until a program is picked, and works on projects shared with other people too. The project list names the program in its Director column.

- **Another program** moves it there, in the same conversation, with its notes and the cards it handed out. Its session ends at once, and one on the new program [takes over](#moved-to-another-program). The program before is asked for nothing, so a move works also when its limit is used up.
- **The App** has no switch. A press from an App, as Apps before 0.7.31 sent, is refused.

## In the App

- **On:** the Director is the first entry under its project in the side menu, named *Storefront Director*. It is never numbered, and the project's agents keep their names and numbers. Talk to it as to any agent, typed or spoken.
- **Its agents** are named *Storefront Agent*, or *Storefront Agent #2* when the project has several agents (said *Storefront Agent 2*), wherever an agent is named. A name the owner gives one wins. A project whose name already ends in *Agent* doesn't get it twice.
- **Home** shows it while it works, waits for an answer or is part of an ask, and while one of its agents is there. A phone has no side menu, so it always lists it, first under its project.
- **Its sheet** names its agent program and model. It has no Access line: it changes nothing itself, and its agents run with the project's access, which the project's own sheet shows.
- **Its conversation** has no Open in terminal and no Rename, and never shows a plan to approve. Each card it hands out, starts and gets back shows there as a line. Its agents' conversations show what they asked the Director and what it answered.
- **Move to History** in its conversation starts it over. The old conversation goes to History for good: it can be read there, says *Storefront Director has a newer conversation*, and is never written to or reopened. A fresh, empty one on the same agent program takes its place and opens, with a half-typed message. Its notes, the board's cards, the work under way, its agents, what they asked it and the standing approval carry on there. Leave to use a secret does not: it was given in the old conversation.
  - The button is there once something was said and while the Director is idle. At work, or waiting on the owner, it has **Stop** instead. Switched off, it is switched on first.
  - Only the conversation itself has it, not its sheet or its card on Home. An older machine would refuse, so no button shows.
- **Its whiteboard** is any conversation's: **Whiteboard** in its conversation, the page's picker (where it is first under its project) and, on a phone, More open it. The owner draws on it and sends it, and the Director looks at it, draws back and puts choices on it, on Claude Code, Codex and Gemini. The board is kept in the Bridge Service's own data, so drawing on it changes nothing in the project. A fresh conversation starts with an empty board; the old one's is kept and takes no more drawing. An older machine says its Director has none, and the page says that machine needs a newer Bridge Service.
- **Its decisions** stay on its card until each is settled, also while it works. See [decisions](#decisions).
- **A plan with the Director** reads *With Storefront Director* on its agent's card and in its conversation, with Proceed beside it for the owner. It doesn't count as waiting for the owner and sends no alert until it comes to them.
- **The check:** each of the owner's cards in Ideas, To do and Next has a ring at its top right. Tapped, it fills blue, and the Director may run that card. Tapped again, the Director only suggests it. The Director's own cards have no ring and need none, unless someone with the Plan role changed them. Any card written or changed by someone with the Plan role (directly, by its brief writer, on restore, or through a conversation they steered)—including one the Director wrote—gets the ring and needs the owner's check before the Director can hand it out in any turn, and a text change on a card in Next sends it back to To do. A card renamed or rewritten after it was checked loses its check.
- **The board:** a card it handed out says *Queued by the Director* in Next. In progress it shows its agent at work, and then it goes to Done. One that waits for the Director's verdict says *In review*, and one that waits for the owner *Yours to review*.
  - When the owner locks **Next**, the Director can still hand out cards. New batches, cards with `after` and new checks wait for **Unlock**. Agents finish their work, fixes and repeat checks go back to their agents, and merges continue. The lock survives a restart. The Director sees it and cannot lift it. The usual seven-day grant limit still applies.
- **Off:** nothing more starts. Cards that had not started go back to To do, and cards at work or in review wait for the owner. Its session ends, its conversation goes to History, and whoever waited on its answer is told at once. Switched on again it is the same conversation, and its notes are still there. One that a newer conversation replaced stays in History either way.
- **Its agents go to History by themselves** once nothing more is expected of them, as Move to History puts them, and their programs are let go at once. A card's agent goes once its card is done, merged if it ran in a worktree, and the Director looked at it, whether its check is still to come or runs. One the Director never looked at goes once a check that covers its card has passed or, with the Director off and no check to come, once its card is done. A check card's agent goes once its card is done. An agent it started to look something up goes once it has answered and the Director's turn that took the answer is over. One at work, with a plan or question waiting for the owner or the Director, asked something, not told yet how its own question ended, whose card waits for the owner, or that the owner wrote to stays, and so does the Director. What a card's agent asked another agent and has no answer to yet keeps it no longer. History keeps each session: sent back to its card by the Director or a check, asked again by its id, or written to by the owner, the agent carries on in the same conversation.

## Switching it on

The first time a project's Director is switched on, it has a look at the project. It reads the project's rules, its layout, how it is built and checked, its recent history and its board, and writes what it learns into its notes. It hands nothing out in that turn. It ends by telling the owner how it sees the project and what it would do next. It does this once per project. A fresh conversation after Move to History takes no new look: its notes hold what it learned.

The look counts only once its turn ends on its own. One that is stopped or fails is taken again within three minutes, once the Director is idle, and what waits on it goes first.

From then on, the owner's words start the work.

## Moved to another program

A Director moved to another program carries on where the last one left off, in any direction and as often as the owner likes. Each move starts a new session: one it had on that program before would miss what was said since.

**The takeover** is its first turn there, in place of a first look. It is given [what was said](#what-it-knows-at-the-start) and compares that with its notes. It writes down what is missing: decisions with their reason, how the owner likes things done, and which skill was agreed for which kind of work, with the program that has it. It hands nothing out and changes no card. It ends with a message to the owner: what they said that has no answer yet, what it carries on with, what it wrote down and what is still open.

- **It counts** and is taken again as a first look is.
- **A first look that never finished** stays one on the new program.
- **With nothing said** in the conversation, as in a fresh one after Move to History, there is nothing to take over, and no turn starts.
- **Switched off, and on again with another program,** it takes over too.

**Moved in the middle of work,** nothing that waited on it is lost, and none of it passes to the owner by itself. The conversation gets a line, such as *Moved from Gemini to Claude Code.*

| Moved while | What happens |
|---|---|
| a turn runs | It ends. What was said is kept, and the takeover names what has no answer |
| the owner's message has not been picked up yet | It goes to the new program, before the takeover, on a model of that program's |
| a decision waits on the owner | It stays as it is, and the new program is told it with the others |
| it waits on the owner's leave for a secret | The request comes off the card, and its words are in the line about the move |
| an agent's answer to a question of its own is on its way | One it was not told yet is told to the new program. One the cut turn had is not told again: its words are in the conversation, and a brief is on its card |
| an agent's question or plan waits on it | It is told again |
| a card waits for its verdict | It is reported again in full |
| a colleague or a room waits on its answer | The question is handed over again |

## How it runs the work

1. **The owner says what they want**, or asks what comes next. The Director puts the work on the board at once, written as it understood it, and before anything else tells the owner so in a sentence: *All right, it's on the board: …*. For large or hard-to-undo work it asks in the same breath whether it has the gist right. It may start any card the owner names to it. Of the cards the owner has not checked, it only suggests which to check.
2. **The briefs are written**, each one an agent can carry out on its own: what to change and where. It asks for tests only where something would easily break again, a few at most, and lists no checks. When a brief needs facts from the code, the Director doesn't read the code itself while the owner waits: it starts a read-only agent of its own with `ask` (new: true), which looks into it, writes the whole brief straight onto the card with `board_update` and names the files and areas the card touches. Several cards get their briefs side by side, as [batches](#batches) says. A small lookup it already knows where to find stays its own. The answer comes back in a turn of its own; the Director reads the brief on the card, checks it against what the owner asked, and leaves it as it is unless something is wrong. Then it calls `hand_out` with the cards, numbered in [batches](#batches), without waiting for a yes. It hands out no check card: the Bridge Service adds one once the round's cards are through, as [how the work is checked](#how-the-work-is-checked) says. No Proceed is asked. The cards move to Next, marked as the Director's.
3. **Each card gets a grant** in the Card store. The grant holds the brief's fingerprint, the agent program and model, whether it is a check card, and one that later batches wait for, its batch, the cards it waits for in `after`, its repository, two fixes shared by reviews and merge conflicts, three additional check fixes for an implementation, and an expiry of seven days. It is used once. A card whose brief changed after it was handed out does not start, and goes back to To do. A card that waits past its expiry also goes back to To do for a fresh hand-out. If **Next** is locked, the Bridge Service leaves the expired card there until **Unlock**, then returns it before choosing what starts. The Director hears when a card goes back.
4. **One card at a time in the folder.** A new card can start only while **Next** is unlocked. A card alone in its batch, or handed out without batches, runs in the project's folder when it is free. That means no run of the Bridge Service holds it, and no session open in a terminal is busy. While anything works there, whoever it belongs to, or a check waits for it, the card runs in a worktree instead, as [work beside the folder](#work-beside-the-folder) says. A check card, a fix of a card that ran in the folder, and any card where the folder is in no git repository or has no commit wait until it is free. Its agent is a new conversation, marked as started by the Director. It begins with *Storefront Director said: carry out this board card*, the brief, a line saying that the owner's switch is the approval, and how to carry out an implementation card or a check card, as [how the work is checked](#how-the-work-is-checked) says. It runs with the project's access setting. The card holds the folder until its agent is done, or until the Director's verdict where it waits for one. The cards of a larger batch run side by side instead, as [batches](#batches) says. Only approved work holds a folder: once a card is Done or the owner's, its place is given back, even while its agent runs on in a turn that plans or answers. A place whose conversation has no process and runs no turn, and that is no card at work or waiting for its verdict, is given back too once it has looked so for two minutes, and the Director's conversation says what was given back.
5. **The card is done** when its agent ends its turn well. It goes to Done and gives its place back. A branch of its own is merged at once, also while other cards of its batch still work, as [batches](#batches) says. While **Next** is unlocked, each ready card that waited for it in `after` can start at once. The next batch can start once every card before it is merged. A card waits for the Director's verdict instead, in In progress, when its turn failed or was stopped, when a question or plan of its agent is still open, or when nothing was changed or committed. In a folder that is not a git repository nobody can tell whether anything was, so there the turn's end counts. The Bridge Service tells the Director of every card:
   - exactly what changed in the folder since the agent began;
   - the commits it made;
   - its last words: what it changed, or for a check card, how the build and the tests came out;
   - why its turn failed, if it did;
   - whether something else changed the folder meanwhile;
   - and whether the card is in Done or waits for its verdict.

   While it works, each step its agent asks leave for and each question it asks goes to the Director, not to the owner. See [its agents ask the Director](#its-agents-ask-the-director).

   This comes from two git trees, written at the start and at the end from a copy of the repository's index, so the owner's own index and staged changes stay as they are. What was changed in the folder before the agent began is not counted as its work. A Director in the middle of a turn, such as one with the owner, hears of it when that turn is over.
6. **The Director's look.** It looks at a card in Done while other work runs, and nothing waits for that: no reminder comes, and the card never goes to the owner for it. Once the work is done it asks itself whether what the owner asked for is there. Then it starts a reviewer with `ask`, on another program where one has usage, at most one for a piece of work. Real faults go back together. Matters of taste and small gaps are left. With `review`:
   - **done** notes that it looked. The card's agent stays open until then, and goes to History.
   - **fix** sends its words to the same agent, out of History if it went there, as approved work, as round 1 or 2 of 2, beside whatever runs. A card that ran in a worktree is merged first if it wasn't yet, and works in that worktree again, made anew from the merged code. Any other works in the project's folder once nothing else changes it. The fix is merged on its own, and neither a batch nor a card that names it in `after` waits for it. After two rounds the card stays in Done, and what is still to change goes on a new card.
7. **The Director's verdict** is for a card that waits for one, as step 5 says, and for a check card. What comes after the batch of such a card waits too, and so does each card that names it in `after`, since later work may build on it. A card whose `after` leaves it out goes on.
   - **done** moves the card to Done, if the folder is still as reported. If it changed since, the Director gets the fresh evidence first.
   - **fix** sends its words to the same agent, where the card ran, as round 1 or 2 of 2. A check card stays one in its fix rounds. A third fix request hands the card to the owner. The Bridge alerts the owner in the Director's conversation even if no agent is running.
   - **No verdict:** a turn that ends without one is reminded once. If the next turn also ends without one, the card waits for the owner. The next ready card can start if **Next** is unlocked. A card that names it in `after` keeps waiting, and the Director hears about that once **Next** is unlocked. When the Director's conversation had ended, no reminder reaches it: it is woken for the card instead, as [nothing waits on an idle Director](#nothing-waits-on-an-idle-director) says, and that counts as the reminder.
8. **When the round's check is green** and the Director gave it done, it reports once, calmly, saying which cards the check covered and how it came out. Meanwhile it carries on with the cards the owner checked and those it wrote, looked at together and packed into batches.

In a folder that is not a git repository there are no trees. The Director judges from the agent's report and its own reading.

## Nothing waits on an idle Director

The Bridge Service wakes a Director that work waits on while nothing runs, on Claude Code, Codex and Gemini alike. It looks at every event that may change the Director's work, and every three minutes besides.

While **Next** is locked, cards waiting for their first start and checked cards awaiting hand-out do not trigger a nudge or count against the Director. This includes a card waiting for a missing dependency in `after`. Questions, reviews and problems with a merge still reach the Director.

- **What waits on it,** read from the Card store and the folder's holders, not only from what it was sent:
  - a card of its that waits for a verdict it was told to give. One in Done that it has not looked at is none;
  - what one of its agents asked: leave, questions or a plan;
  - a card the owner checked that it has not handed out, while none of its own cards waits, works or needs a verdict, checks aside;
  - a card of its in Next that has waited 30 minutes behind the same holders of the folder: a check, a fix in the folder, or a card in a folder without git, since any other runs in a worktree meanwhile;
  - a card of its in Next that waits in `after` for one no agent of its is on: with the owner, closed with its branch unmerged, back in To do or off the board. Handed out again, that one is waited for as before, and the wait ends by itself;
  - a card of its in Next that has waited 30 minutes for another repository's folder to have the work of a card it names in `after`, though nothing works there: uncommitted changes in the way or commits that collide keep that folder from moving on. The nudge says which, and the card starts by itself once the folder has moved on;
  - a card of its that did not start and is back in To do;
  - a card of its whose merge collided, or waits for uncommitted changes.
- **Not a checked card an open [decision](#decisions) is about:** that one waits on the owner. It counts again once the decision is settled or taken back.
- **Idle:** it is switched on, runs no turn, is not paused, and waits on the owner for nothing itself. An open decision is no such wait.
- **The nudge** comes once it has been quiet for five minutes since its last turn and since the newest thing came. It is a report from the Bridge Service, as reports on its work are, so `hand_out`, `review`, `answer_agent` and `tell_agent` work in that turn. It names each thing with its card's title and id and how long it waited, and says what to do: give a verdict, answer, hand the card out, or tell the owner what holds the folder. A card it names that waits for a verdict counts as reminded.
- **Once for each thing:** what a report or a nudge told it is not raised again while it waits. Something new brings one more nudge, which names everything that waits.
- **Back-off:** a turn the Bridge Service started that does nothing about what it named holds the next nudge back by 15 minutes. After a second such turn the nudges stop, its conversation says so, and the owner's phones are told once (`asking: "waits"`). They start again once the Director calls `hand_out`, `review`, `answer_agent` or `tell_agent`, or once the owner writes to it. A turn cut short, as by its process ending, counts for neither.
- **Holds:** a place in the folder that carries nothing out is given back after two minutes, as step 4 of [how it runs the work](#how-it-runs-the-work) says. A Gemini turn that died with a process of the Bridge Service's own holds nothing, though Gemini goes on saying it runs, until something is typed in it again. One the Bridge Service cannot give back, a session in a terminal, a terminal's Gemini session cut off mid-turn among them, is only named, with how long it has held the folder, once such a card has waited 30 minutes behind it.

## Batches

A Director plans a piece of work as numbered batches. The cards of one batch run side by side, and the batches one after another, each starting from the merged work of the one before. A card that needs only some of the cards before it, or none, names those in `after` and doesn't wait for the rest.

**How a Director designs them.** Its instructions, the same on every program, and `hand_out`'s description tell it to:

- look at all the cards it may run together before it hands anything out;
- split the work into cards, and put cards in one batch only when they touch different files, areas or repositories and none needs another's result;
- put every card that is independent of the others in the same batch, also when that makes more than run at once;
- put work that builds on another card in a later batch, or name that card in `after` when it needs none of the rest;
- give each card the program and model best at it, from the owner's preferences in its notes, such as Codex for 3D and artwork and Gemini for reviews;
- keep the queue full, and hand out more while reviews and checks run;
- leave the round's check to the Bridge Service, which adds it once the round is through;
- list the batches in `hand_out`'s plan, saying in a few words why each batch's cards don't collide.

**Planning in parallel.** A Director plans all the work in front of it at once, rather than one card after another:

- **All the cards first.** It looks at every card the owner checked and every card of its own, and at the files, areas and repositories each one touches. The order on the board only says which of two goes first when nothing else does.
- **Briefs side by side.** Each card that needs a brief gets a read-only agent of its own, up to 5 at once, which names what the card touches. The Director waits for every brief of a batch before it hands that batch out, so its cards start together. Cards that are ready and have nothing to do with those being looked into are handed out meanwhile.
- **Full batches.** A batch may hold more cards than run at once. While **Next** is unlocked, the Bridge Service starts the next one as soon as one before it is done. Only a card that waits for a verdict keeps its place, so the Director gives that in the turn it is told.
- **Checked briefs stay as they are.** A card the owner checked is handed out as they wrote it, so its check stays valid.
- **One check at the end.** Testing is left to the round's check, as [how the work is checked](#how-the-work-is-checked) says. It runs beside later work, so cards handed out after it get a check of their own.

**In `hand_out`.** Each card takes `batch`, a number from 1. Every card of a call has one, or none does; without numbers each card is a batch of its own, in the order given. A call's batches run after those handed out before, in the order of their numbers. A card may name `folder`, another git repository on the machine, such as a website's for the website's cards on this board; it is kept with the card's grant. To move a card that still waits to another batch, the Director calls `board_update` with `batch`, the batch's number as `board_list` shows it, or one more than the last for a batch of its own after the others. A check card joins no batch, and no card joins it.

**A card with `after`** waits for the cards it names, a list of card ids, in place of the batches before it. While **Next** is unlocked it can start once all of them are merged, or done where they ran on no branch, whatever its batch neighbours do. An empty list needs only a free place once unlocked. The card keeps its batch number, and a later batch waits for it as for any other.

- **Once merged, a card counts as in.** A fix of it afterwards holds nothing up. Handed out anew, it is waited for again.
- **Another repository.** A named card that worked in another repository counts once that repository's folder has its work, since the card that waits starts in its own.
- **Refused, with nothing changed,** is a call in which a card names one that is unknown, on another project's board, a check card, with the owner, closed with its branch unmerged, or neither done nor handed out. So is one after which cards would wait for each other, by `after` or through a batch.
- **To change it** while the card waits for its first start, the Director calls `board_update` with `after`. With `batch` the card runs by its batch again. The two don't go together.

**Side by side.** While **Next** is unlocked, the cards of a batch of two or more start at once, at most 4 at a time with those that started by `after`, or as many as the owner set under **Cards at once** in the Bridge Service's Settings; the rest wait for a free place. A higher number lets more ready cards start while the lane is unlocked. A lower one stops none at work and holds back only what starts next. Each gets `git worktree add` of its repository at `<data>/worktrees/<project>/<card>`, each named by the first 8 characters of its id, on a new branch `director/<first 8 characters of the card's id>`, made from the commit its repository is on, or from the Director's own branch where [that is ahead](#work-beside-the-folder). The owner can have them somewhere else, as **Where worktrees go** says below. The short names keep a repository's deep files, such as an app's generated Android and Xcode files, within Windows' 260 characters, and git runs with `core.longpaths` for any longer still. Its agent works there with the project's access setting, and is told to commit on that branch and not to switch branches, merge or push. The card holds its worktree, not the project's folder, so it neither waits for nor blocks a terminal session or other work there. Worktrees start from the repository's last commit, so work a card before them left uncommitted in the folder is not in them; the Director is told to have work a batch builds on committed. Files git ignores are not in them either: the Director is told to say so to the owner when a card needs such files or uncommitted work. Its evidence is what changed in its worktree and the commits on its branch since it began, and the Director's `git_status`, `git_diff` and `git_log` look there when given its card. Looks, fix rounds and the owner stepping in work as for any card. A fix round runs in the same worktree, made anew where it was removed after the merge, as [how the work is checked](#how-the-work-is-checked) says. A card alone in its batch runs in its folder when that is free, and [beside it](#work-beside-the-folder) otherwise. A card whose repository has no commit to branch from runs in its folder, one at a time, also in a larger batch.

**Where worktrees go.** The owner chooses it once for the machine, under **Worktrees** in the Bridge Service's Settings. UniMatrix never picks a drive by its free space. A server has no such setting and keeps to the first.

- **UniMatrix's folder** is the default: `<data>/worktrees`, on every platform.
- **Project's drive,** on Windows: a repository on another drive than the data folder has them on its own drive, at `<drive>:\unimatrix-<first 8 characters of the machine's id>\<project>\<card>`. They go in the data folder where the repository is on a network share or on a drive that keeps no access rights, such as exFAT, where the drive's root is a repository or a project's folder itself, and where that folder can't be made or something else has its name.
- **A folder the owner picks** has them at `<picked>/unimatrix-<first 8 characters of the machine's id>/<project>/<card>`, whatever drive the repository is on. A folder is refused with the reason when it isn't there, is on a network share or, on Windows, on a drive that keeps no access rights, when it is or lies in a project's folder or a git repository, and when UniMatrix can't make its own folder in it. Where one of these comes true later, such as while its drive isn't plugged in, new worktrees go in the data folder. The row in Settings says so while the folder is gone.

A change counts for new worktrees only. A card that has one, or is sent back, works where it did, and the Bridge Service goes on cleaning up in every folder it made. [Security](security.md#a-projects-director) says who can read them.

**The merge.** A card's branch is merged onto the branch its repository is on as soon as the card is done, whatever the other cards of its batch still do. Of several done at once, the one handed out first goes first. A card that waits for a verdict isn't done, so it isn't merged. The next batch starts once every card of this one is through and merged, or the owner's, and a card with `after` once those it names are merged. Nothing is built. Before the merge, what an agent left uncommitted in its worktree is committed on its branch. Each branch is merged in a worktree made for that, in the folder new worktrees go in, so the repository's folder never holds a half-done merge. The folder then moves on to it at once as a fast-forward, before the next branch is merged. `git merge --ff-only` is the only command that changes the folder: git keeps the owner's uncommitted changes, and refuses a merge that would overwrite any. A branch the owner merged by hand already counts as merged. When the repository moves on by another hand meanwhile, what is left is merged from there at once. While anything works in the folder, the merge doesn't wait for it but goes [beside it](#work-beside-the-folder); in a free folder it holds that as a card would. Once merged, the worktrees are removed and the branches deleted. A worktree an agent's program still holds, as on Windows while it closes, and a branch git won't delete yet stay on their card and go at a later look. Nothing is pushed. A card the owner took over keeps its worktree and branch, and they are the owner's to merge.

**Switched off**, the Director merges nothing more. What was merged stays. A card that is done and not merged yet, such as one whose merge collided or waits, is left to the owner on its branch, and the card says so.

**A conflict** holds up its own card, the next batch and each card that names it in `after`. The other cards of its batch are merged as they are done. The Director is told once which card collided with which, in which files; the names come from the repository's own merges since the card began. It sends the card back with `review`, verdict fix, so that its agent merges the repository's branch into its own in its worktree, resolves the conflict and commits. That is one of the card's fix rounds, and once its agent is done the merge is tried again. The Director may also leave it to the owner, who can merge the branch by hand. A merge that stopped is tried again each time the repository moves on, and the Director hears no more of it if it collides again. The next batch waits until it is merged, since it may build on that card. A fix that collides holds up no batch.

**A merge that waits.** A merge that would overwrite uncommitted changes in the repository waits, for that card alone: the others of its batch are merged as they are done. Nothing is overwritten, stashed or committed for it.

- **The files in its way** are kept with the card: each one uncommitted there that its branch changes too, whether changed, staged, deleted or new. Ignored files are not looked at.
- **It goes on by itself** at the next look, three minutes later at most, once none of them is uncommitted any more: committed, stashed or undone. Editing another file tries nothing. Where git names another reason than a file, such as another git command at work, it is tried again at each look.
- **The Director is told once**, as soon as the card is done, and again only when it waits for other files: the card with its branch and files, and what to do. When an agent of its own that works in the repository itself left the files, it has that agent plan to commit exactly those and answers the plan with yes. Otherwise, or when it isn't sure whose they are, it tells the owner. It asks nobody to discard them. If the merge still waits after a quiet time, it is nudged once.
- **The next batch waits** until every card of this one is merged.

A card whose merge collided or waits says why on the board, in Done, until it is merged.

**The board.** `board_list` and `board_read` say each waiting card's batch, as *batch 2 of 3*, and that batches run in order. For a card with `after` they say *waiting for “Coupons”* instead, with what it still waits for, or *waiting for a free place*. The App's Next column shows the owner's own cards first. The Director's cards follow, batch by batch, with a thin line between batches. Each card carries `data-batch`, and its status's tooltip names its batch. A card with `after` stands in its batch too: its tooltip is *After Coupons, Receipts*, and `data-after` has the ids of the cards it still waits for.

**After a restart** the batches, what each card waits for in `after`, the grants, worktrees, branches and merge state are in the Card store and on disk, so the Bridge Service carries on. A card that was at work waits for the Director's verdict with what is in its worktree, and holds no place in the folder. A card whose worktree went missing goes to the owner with a note. A merge cut short leaves only its own worktree, which is removed: the repository is as it was.

### Work beside the folder

The files in the project's folder must not change under what works there: a check, which runs there for the build cache and the files git ignores, a fix, an agent whose card the owner took over by writing to it, the owner's own Proceed, a scheduled card, a session in a terminal, or another project's agent. The Director's work doesn't wait for any of them. So while anything works in the folder, or a check waits for it:

- **Every implementation card runs in a worktree,** also one alone in its batch. Only a check, and a fix of a card that ran in the folder, whose agent's session began there, wait for it. So does every card where there is no git repository or no commit.
- **A card that is done is merged beside the folder,** in a worktree made for that, onto a branch of the Director's own, `director/merged-<first 8 characters of the project's id>`. The next worktrees start from that branch, so later work has all that was merged. What a card of the Director's that is done committed in the folder itself meanwhile is merged onto that branch first; where the two collide, the card that was to start goes back to To do and the Director is told. The branch the folder is on and the files in it stay as they are.
- **The folder follows once it is free,** as a fast-forward, and the Director's branch is deleted. When the folder moved on by another hand meanwhile, that is merged in first. The Director's conversation says that the folder moved on. The next check starts only once the folder has it.
- **What keeps the folder from following,** uncommitted changes in its way or commits that collide, is told to the Director once and tried again once that changed. Nothing is overwritten, and later cards carry on from the Director's branch.

This goes for each repository on its own, by what works in its folder. A worktree has neither the files git ignores nor what is uncommitted in the folder. Which folders still have to follow is kept, so a restart loses nothing, and they follow also once the Director is switched off.

## How the work is checked

Every Director works this way, on any agent program and in any project. Its agents do what their briefs ask, and the work is built and tested once, when a round's cards are through, rather than after every change. Nothing waits for that.

- **An implementation card** is any card handed out without `check`. Its agent does what the brief asks, commits and stops.
  - It doesn't build or run tests, and writes a test only where its brief asks for one.
  - It doesn't review its own work in rounds, and has no other agent or program review it.
  - It doesn't do the project's finishing steps either, such as an installer, a release build or a copy to a share, even where the project's rules list them as a card's last step.
  - Where its brief or the project's rules ask it to build or test, it leaves that to the check card.
  - Its report says what changed, in a few sentences.
- **The check starts by itself.** Once the last batch of a round is through and merged, nothing else of the Director's waits or works, the Director heard of every card and its turn is over, the Bridge Service adds a card *Check: …*, named after the round's cards, and queues it in **Next** even when locked. The check starts on the project's own program once the lane is unlocked and the folder is free, whatever program the cards ran on. Waiting for the turn to end lets cards the Director hands out in the turn that hears of the last one join the round. A round is the Director's implementation cards in Done that no check covers yet. The check covers them, and the Card store keeps which (`covered_by`), so the next round's check covers only what came after.
  - **It waits while more is being prepared**, so that one check covers a piece of work handed out in several batches: while a question the Director asked another agent is open or its answer has not reached the Director yet, and while a card the owner checked has its brief being written or the Director has not heard of it. A checked card the Director heard of and left where it is holds nothing up. The wait ends after 15 minutes, also across a restart. The Bridge Service queues the check and a line in the Director's conversation says what was still being prepared. More work handed out, or a check, starts the count over.
  - **Its brief** is the Bridge Service's: the round's cards in the order they ran, each with its commits and the files it changed, read from git when its agent was done, and its agent's report quoted as a report, not an instruction, cut to fit. It names at most 40 commits and 40 files of a card, then says how many more there are and which git command names them. The project's rules name the tests and finishing steps.
  - Its agent builds the project and runs its usual tests once. It makes no checks of its own and reviews no code. Only if everything passes does it do the finishing steps. A project with none just builds and tests.
  - It fixes nothing. It reports how the build and the tests came out, and each failure with the card whose commits touched the failing code.
- **It holds nothing back,** neither while it waits or runs nor when it failed or is parked with the owner. Later batches go on [beside it](#work-beside-the-folder), and what they change belongs to the next check. So does a fix the Director sends a covered card once the check began.
- **Earlier, with `check`.** The Director calls `check` to have the work checked now, or when the owner asks. It waits for nothing that is still being prepared. The check goes before the first batch that has not started, covers what was handed out before it, and starts once those cards are through and **Next** is unlocked. A card that started by its `after` makes its batch one that has started. One that starts from a later batch while the check waits isn't covered, also when it is merged by then: the next check has it. One check runs at a time.
- **A green build first, with `wait`.** `check` with `wait: true` holds back every card behind it that has not started, with `after` or without, until it is done. That is for a batch that needs a green build, and the exception.
- **A check of the Director's own making,** `hand_out` with `check: true`, stays for one the owner asks for in their own words. It builds what its brief says, which the Bridge Service can't know, so only the cards it names in `after` count as checked.
  - With `after` it starts once those cards are merged, and covers those of them that no check covers yet, whatever their batch.
  - Without `after` it waits for the cards before it and covers them while it runs, and one already covering them refuses a second. Its done gives them back, so the round's check still comes for them. One the owner closes keeps them.
- **Failures go back to their cards.** With the check's report the Bridge Service lists each file the report names that a covered card changed, with the cards that changed it: a path as git gives it, the end of a longer path as a test runner prints it, or a bare file name where only one changed file has it. The Director gives `review` fix on the check card with `cards`, each a covered card with what its agent is to change.
  - Each named card goes back to its own agent, in its own conversation, on check fix round 1, 2 or 3 of 3, beside the running work. A look at that fix can still spend a review round. One already on a fix stays on it, and the check waits for that. The link to the check stays until the checker takes the results. Restart, quota waits and dispatch retries spend no extra rounds. A card in Done moves back to Next, *Queued by the Director*.
    - One that ran in a worktree runs in it again. The worktree was removed once its branch was merged, so it is made anew, at the path its agent's session began in and on the same branch name, from everything merged so far. Its agent's session goes on in the folder it began in, which some programs keep whatever folder they are started in. Cards sent back together run side by side, at most as many at a time as **Cards at once** allows, beside the batch at work, and each is merged once it is done, before the check runs again. Where the worktree can't be made, the card goes to the owner with the reason.
    - One that ran in the project's folder runs there again, as soon as nothing else changes it. The report on such a card names what its round left uncommitted, so that the Director can send it back to commit it.
  - A fourth check fix request parks the implementation in In progress. Other eligible cards go back and the checker runs again after they merge. When none can go back, the check waits for the owner too, and other work carries on. The Bridge sends one alert for that verdict naming the check and the exhausted cards. Invalid or stale targets leave the whole verdict unchanged.
  - Once each card sent back is done, and merged where it ran in a worktree, the check runs again from the start, with all that was merged by then, with its own agent, told which cards were fixed and their new commits. The check's own fix rounds count as any card's: two, then the owner.
  - `review` fix with no `cards` sends the check's own agent back, as for any card.
- **Green ends the round.** A check card is done once everything passed. Its done ends the round: no second check comes for those cards, but for one of the Director's own making without `after`, and its agent goes to History, with those of theirs the Director had not looked at. The batches behind a check with `wait` start then.
- **A check with the owner** stays parked until the owner resolves it and moves it to Done. Only one started with `wait` holds batches back meanwhile. A manual close records no passing result. Done in the App or board tool immediately starts what waited and moves the idle checker and finished covered agents to History. A parked implementation stays open. Manually closed work with an unmerged branch keeps its branch, worktree and agent for the owner.
- **One batch past a parked check with `wait`.** Only the Director can use `board_update` with just `card` and `independent_of` set to that check's task ID. It first verifies that the card depends on neither the parked work nor any work skipped, overlaps none of their changes, needs no failed build and shares no release step. Otherwise it leaves the card queued. The card must have an unchanged grant and be waiting in Next for its first start, with all it names in `after` merged. It runs alone right after the parked check, crossing no batch in progress, under the usual permission, folder, quota and expiry rules. Once it is merged, the parked check blocks the queue again. The released work belongs to a later check.
- **Automatic handoffs** after a missed verdict, failed restart or merge, or exhausted fixes send a short alert from the Director's conversation. Repeated looks, manual takeover, board moves and switching off send none. Parked checks remain visible alongside recent results.
- **Done means written,** not yet built or tested. The Director's report to the owner says which cards the check covered.

Both first messages are generic: they name no path, tool or share from one project, and the brief names the project's own commands. Whether a card is a check card, whether batches wait for it, which check covers which cards, each card's commits and files, and a fix a check sent back are kept with its grant, so they survive a restart, and the Director's view of its work, its reports and the hand-out's answer mark them. A Bridge Service updated from a build before this marks every card that had already ended as covered, so no check comes for old work. An implementation card's agent that asks leave to build, test or have its work reviewed is refused: see [its agents ask the Director](#its-agents-ask-the-director).

## Which cards it runs on its own

In a turn the owner's words started, the Director may hand out any card on the board except one that needs the owner's check, since the owner is there to say what they want. Any card written or changed by someone with the Plan role (directly, by its brief writer, on restore, or through a conversation they steered)—including one the Director wrote—needs the owner's signed check on the board before `hand_out` in every turn, including the owner's, and a text, note or brief change by them on a card in Next sends it back to To do (dropping any waiting grant). In a turn its own work started, such as a report on a card it handed out, `hand_out` takes only two kinds of card:

- cards it wrote itself, which `board_add` marks with its conversation, as long as nobody with the Plan role changed them, and no agent but the Director's own changed their title, brief or notes: such a card is no longer its own, and one still waiting in Next goes back to To do;
- cards the owner checked on the board.

Any other card is refused, and the Director is told to ask the owner to check it or suggest it instead. `board_list` marks each open card for it as *checked by* the owner, *needs* the owner's *check before you can hand it out*, *yours*, or *not checked*, and `board_read` notes the check line when one is needed.

- **The check is signed.** It is an instruction of its own kind from the owner's App, as Schedule is. A member's App and the agents' board tools cannot set or clear it.
- **It holds for the words it was set on.** The Card store keeps the fingerprints of the card's title and brief, and the card reads as checked only while both are unchanged. An idea checked before it had a brief keeps its check when its first brief is written, unless someone with the Plan role wrote or changed it: a Plan-only edit clears any earlier check and never inherits an empty-brief check. A brief from an agent the Director didn't start takes such a check off too, and a card handed out and still waiting in Next goes back to To do. So the Director hands a checked card out as the owner wrote it: where its brief asks to build or run tests, the card's agent leaves that to the round's check by itself.
- **Only a card that waits** takes a check: one in Ideas, To do or Next that was not handed out.
- **A check while the Director is idle** is passed to it. It looks at all the checked and ready cards together, has the missing briefs written side by side, hands out the cards that don't collide in one batch, and says in a sentence what it starts.

## Decisions

A Director that needs the owner to decide something puts it to them and goes on with the rest. The question stays until the owner picks an option, answers in their own words, or says something that settles it. Talking never takes it away, and neither does a closed process, a restart, Move to History or a move to another program: the Card store keeps decisions by project (`crates/cards/src/decisions.rs`).

**Putting one.** `decision_put` takes one question, 2 to 4 options with the recommended one first, and, if it helps, the board card it is about and what waits on the answer. It returns at once. The conversation gets a line with the question and its options, and the owner's phones are told once.

- **Refused, never cut:** a question over 400 characters, a label over 60, a description over 200, or what waits over 120. So are two options with one label and a ninth open decision in a project.
- **The same question** while it is open stays as it was put, and no phone is told again.
- **In other words:** `replaces` names an open decision and takes its place in the order, under a new id. An answer to the old wording is then refused, and no phone is told again.
- **For another agent:** in a turn another agent's message is in, a decision can be put, and it names who asked by the Bridge Service's own record. Nothing that is open can be changed or taken back there.
- **A secret's value** is replaced by its name in every text.

**The owner's answer** is a signed press, as any answer is. An option's label is a pick, and any other text is their own answer. The question comes off the card as they press, and comes back with a line that says why if the machine refuses the press. No turn is cut into: once the Director rests, it hears of all that was settled in one message, also after a restart. Pressing another answer later changes it, and the line and the message say what it was before.

**What the owner says** counts too. The Director records it with `decision_settle`, and only in a turn that has the owner's own words in it and no other agent's. The Bridge Service goes by what it sent into the turn, not by what the Director says of it. A report, a nudge, a takeover or another agent's message records nothing: the Director is told that the decision stays open, and why. What the owner pressed and the Director has not heard of yet stands over what it makes of their words.

- **Taken back:** a decision that no longer matters is withdrawn with a reason, which the owner reads in the conversation. That needs no words of theirs, only a turn no other agent's message is in.
- **What was on screen:** an App says which decision the owner was looking at as they wrote, in the line `(About decision-<id>.)`. The Director is told it in words, with how the decision stands, and that the message may be about something else. No conversation shows the line, and no other agent is told.

**What it stands for.** A decision is the owner's answer to that question and nothing else. It is no Proceed, no Allow, no leave for a secret and no check on a card, whatever the option says. The turn that brings a pick is a report's, so `hand_out` takes only the Director's own cards and the checked ones there. A push, a deploy or a release counts as asked for only where the option picked, or the owner's words, name it.

**No other way to ask.** The question tools of the agent programs would hold the Director's turn up until the owner answered, so each is answered at once, with word to use `decision_put`: Claude Code's by the Director's rule, Codex's with that answer to each question, and Gemini's declined with the words in the message that follows.

**Where they show.** The open ones are on the current Director's card as `decisions`, oldest first, and on no other card. `GET /v1/decisions` has the machine's newest 100 settled ones. A new session is told the open ones and the ten settled last. While the Director is off, its decisions are kept and shown nowhere, and they are back once it is switched on. No member of a shared project sees or answers one.

## Its agents ask the Director

When an agent at work on one of its cards asks leave for a step, or asks a question, the ask goes to the Director and the agent waits. The ask says whether the card is an implementation card or a check card. The Director answers with `answer_agent`: yes, always or no to a step, or the answers to a question. Its answer reaches the agent as the owner's would, and a refusal names the Director. An agent that asks for several things at once has them come one after another, each in a message of its own once the one before is answered and the Director's turn has ended.

- **It allows** what the card needs in the folder: reading, edits and commits on an implementation card, and builds, tests and the project's own dependencies on a check card.
- **It refuses** what the card does not need, such as a build, a test run or a review on an implementation card, and says why.
- **It passes to the owner** whatever reaches outside the machine, such as pushes, deploys, releases, messages to people and paid services, unless the owner asked for it. It also passes on anything that deletes outside the folder and anything it is unsure of. The ask then shows on the agent's card for the owner, with the Director's reason.
- **A secret** is always asked of the owner, and never reaches the Director.
- **The ask also goes to the owner** when the Director ends its turn without answering, when it waits on the owner itself, when it is switched off, and when the owner steps in on the agent's card.

An ask reaches the Director when it is free, as a report does, gathered with any reports and checks that wait for it.

**The other way round,** the Director tells an agent something while it works on its card with `tell_agent`, such as to commit and finish. The words reach the agent in the middle of its turn, as the owner's own message would, and show in its conversation as the Director's. The agent carries on with its card and nobody waits for an answer: the card stays at work and the Director's, and no fix round is spent. It is only for a card of its own at work, with its agent in a turn. Otherwise it is refused, with what to do instead: `answer_agent` for an agent that waits on the Director, `review` for a card that is done or waits for a verdict, a change to the brief for one that has not started. A card the owner took over is theirs. A question goes with `ask`, which reaches a busy agent once its turn is over.

### Plans

An agent of the Director's never waits on the owner's Proceed. A plan it presents goes to the Director, whatever became of its card: at work, waiting for a verdict or done. So does the plan of an agent the Director started to look something up. The Director is told the plan, which card it came from, and where that card stands. It answers with `answer_agent`:

- **yes** proceeds the plan as the owner's Proceed would. The plan goes on the board in In progress, and the conversation records *Proceeded by Storefront Director*. It is the Director's work from then on: it waits its turn for the folder, one at a time, never beside a card at work there, and goes before the next card. When its turn ends, the Director is told what came of it, the agent's commits and last words, and gives no verdict.
- **no** turns it down. The Director's words reach the agent, which plans again.
- **owner** passes it to the owner, with the Director's reason.

The same fallbacks as for an ask hand a plan to the owner. Their phone hears of it then, and the plan waits for their Proceed. The owner may also press Proceed while the plan is with the Director, which then answers it no more and is told. A plan waiting on anyone never holds up the Director's next card, and an agent that plans holds no folder.

## Its agents speak only to the owner

The Director's agents, those on its cards and those it starts with `ask`, keep the `say` tool, so they can answer the owner aloud. What they say is spoken only in a turn the owner started, by a message to that conversation or a Proceed. In a turn the Director or the Bridge Service started, such as a card's first message, a fix round, the Director's question or its answer, each line is written in the agent's conversation instead, where the Director reads it when it wants with `board_read`; it doesn't wake the Director. The Bridge Service decides this as each line comes, not the agent, and the agent is told so: the Director's messages are heard by nobody, and the owner's, with their listening note, are answered aloud. The Director and the owner's own agents speak as before.

## Which turns may hand out work

`hand_out`, `review`, `answer_agent`, `tell_agent` and `check` are served in two kinds of turn: one the owner's words started, and one in which the Bridge Service reports on the Director's own work. They are refused in a turn another agent's message started, and for the rest of a turn once such a message joins it. They are also refused in the Director's first look at the project and in the turn it takes over in.

In a turn another agent's message is in, no card changes either. `board_update` is refused, and `board_add` adds nothing: it has [the owner asked](#a-card-another-agent-asks-for). What started a turn stays what it was until the turn ends. The owner's answer to a [decision](#decisions) doesn't change it: that comes in a turn of its own, as a report does, since another agent may have steered the question.

Whether the owner spoke in a turn is kept beside what started it, for `decision_settle` alone. A report the owner writes into stays a report, and may still record what they decided.

## A card another agent asks for

An agent that sends the Director a bug report or asks for work gets its answer in that turn. Whether the work goes on the board is the owner's to say:

1. **`board_add` keeps a request** in that turn, with its title, its note and the column, and returns at once. A title has room for 80 characters and a note for 1,000. A longer one is refused, never cut, and a secret's value is hidden. A project has at most 5 requests open, and only one under the same title.
2. **The Bridge Service asks the owner** once the Director is at rest, as a question in its conversation and on Home, one request at a time, oldest first. The question names who asks, by the Bridge Service's own record, and shows the title and the note word for word. The owner's phone hears of it once.
3. **The owner answers it:**
   - **Put it on the board** adds the card. Its note opens with who asked. The Director writes the brief, and hands the card out once the owner checks it or names it.
   - **Put it on the board and run it** adds it to To do and checks it, as the ring on the board does. The Director writes the brief and hands it out. The owner approves this run before there is a brief, as with the ring on a card that has none.
   - **No**, Skip and Stop add nothing.

An agent has no part in carrying the answer out. The Bridge Service takes the signed press itself, once, for exactly the title, note and column it showed, and the Director hears of it in a turn of its own.

**The owner's own words** are no press. Typed as another answer, or written or said to the Director while the question shows, they take the question off for good, add nothing by themselves and go to the Director as any message of the owner's does. The Director is told which card was being asked about and who asked, not the note, and that the words answer it only if they plainly speak of it. That turn is the owner's, so a card the Director adds in it is the Director's, in its own words.

**The Director's other work goes on** while the question waits. A report, a room's post, another agent's message or an answer is handed to it as ever, and the question comes off while it works and back afterwards. Move to History waits for the answer. When the Director is switched off, what waits is dropped, and a line in its conversation names it.

## The owner steps in

- **A message or Stop** from the owner to one of the Director's agents makes that card the owner's. The Director is told, and hears nothing more of it. An ask or plan the agent had put to the Director goes to the owner, and so does whatever it asks from then on, also once its card is done. A plan the Director proceeded that has not started yet does not start, and goes back to To do. To hand the card back, the owner asks the Director.
- **Moving a card by hand** on the board does the same. A card waiting its turn is the Director's no more, and one at work or waiting for a verdict becomes the owner's. So does a card sent back for a fix, and a check waiting to run again. An agent cannot move a card that is at work or waits for a verdict.

## When the Bridge Service starts again

**An update** from a build in which work waited for reviews and checks gets nothing stuck. A card then in review still waits for its verdict, and once it has that, what comes after it starts. A check under way carries on and holds nothing back any more. Fixes a check sent out carry on beside the batches. Cards that were done count as looked at. Cards handed out before there was an `after` run by their batch.

Upgrade preserves the old review balance and gives each implementation three check fixes, counting an outstanding check fix once. It leaves parked work parked. Opening the store repairs stale handoffs on Done or archived cards and keeps their evidence. Manually closed work without a check does not start a new one.

**A restart** preserves the grants, holds and lock on **Next** in the Card store. A card whose agent was at work waits for the Director's verdict with what is on disk, and holds the folder until then. One in a worktree holds only that, as [batches](#batches) says. First starts still wait for **Unlock** if the lane was locked. Otherwise cards start in turn, and those with `after` once the cards they name are merged. A plan the Director proceeded ends as any interrupted run does, and the agent plans again when it is next told something. A check at work waits the same way, and its report reaches the Director with the cards it covers. A card a check sent back still starts with its own agent and the fix the Director wrote, and the check runs again after it. A card another agent asked for is put to the owner again, with no second alert. A decision stays as it was, and a pick the Director had not heard of reaches it. What the Director was told is kept in memory only, so it is woken once for work that still needs it, such as a review. A checked card awaiting hand-out counts only when **Next** is unlocked.

## What it uses

| Tool | |
|---|---|
| Reading, searching, the web, helpers of its own | As an agent does while it plans. Commands that only read |
| `git_status`, `git_diff`, `git_log` | The repository, run by the Bridge Service |
| `notes_read`, `notes_write` | Its notes |
| `notes_archive`, `notes_search` | Moving entries out of its notes into [their archive](#the-archive), and looking through both |
| `board_list`, `board_read`, `board_history`, `board_add`, `board_update` | The project's board. It writes its cards' briefs itself, and changes the batch of a card that waits, or what it waits for in `after`. In a turn another agent's message is in, `board_add` has the owner asked and `board_update` is refused |
| `hand_out`, `review` | The work it hands out, implementation cards and check cards, by batch or with the cards each waits for in `after`; and what it found as it looked at a card, or its verdict on one that waits for it |
| `check` | The work checked now, beside what runs, or with `wait` before the next batch starts |
| `decision_put`, `decision_settle` | A question for the owner that stays until it is settled, and what they said to it, or taking it back |
| `answer_agent` | Its answer to an agent of its own that asks leave for a step, asks a question or presents a plan, or passing the ask to the owner |
| `tell_agent` | Something its agent is to know while it works on its card, in the middle of its turn |
| `ask` | A question to an open agent or another project's Director, a new agent to look something up, or, in a turn a room's post started, a member of that room |
| `secret` | A value from the vault, with the owner's Allow |
| `sessions_list`, `session_read` | What the project's other sessions said and did, and its own earlier conversations, which no other agent reads. On a shared project, only conversations' messages and none of a Director's |
| `say`, `show_image`, the whiteboard | As any agent |

It never presents a plan for Proceed and never calls `board_start`: `hand_out` takes their place.

**Research agents.** An `ask` from a Director may start an agent to look something up, told to answer and not to plan. At most 5 run at once, or as many as the owner set under **Look-ups at once** in the Bridge Service's Settings, and one more than that start per turn. Asks made in the same moment are counted one by one, so a Director that makes several at once doesn't get past either limit. The Director is told both numbers from the same settings the Bridge Service holds it to. One changed while it runs reaches it in the answers of its tools, and in its instructions the next time those are written. A shared project has no asks.

## What it knows at the start

**Its instructions** are the same text on every agent program, and none of it goes on a command line. The Bridge Service writes it into `DIRECTOR.md` in the Director's folder at every start.

- **Claude Code** loads that file itself with `--append-system-prompt-file`, which adds it to the end of Claude Code's own system prompt.
- **Codex** gets the text as developer instructions when its thread starts or is resumed.
- **Gemini** gets it in its system prompt when its session starts or is resumed, followed by a line on how it reads there and where its tools are. The file holds that line too.

New text reaches Codex and Gemini at every start and resume. A Claude Code session that is resumed keeps the system prompt it recorded on its first request until it is shortened.

Before the first message of a session, the Bridge Service tells the Director how the project stands. That covers its notes, how many entries [their archive](#the-archive) holds, what was said in its conversation before, the board, its open decisions and the ten settled last, the work it handed out and where each card is, the branch with `git status` and the last ten commits, and the project's open agents. It is told that this is information and not a message from anyone.

- **A new session** is told all of it. So is the first one of a fresh conversation after Move to History, which starts with the owner's next message or with what waits on the Director, such as a card that needs its verdict.
- **A Claude Code session that Claude Code shortened** is told all of it again before its next message. Codex and Gemini don't say when they shorten a session, so theirs are not told again yet.
- **A session taken up again** is told what changes: the board, the decisions, the work handed out, the repository and the open agents.

**What was said** is taken from the conversation as the Card store keeps it, so it needs nothing of the program that ran before. Reports and long posts fill a Director's conversation, so its end alone would hold next to nothing of the owner's words. Going back from the newest, a new session is given:

- the newest six messages, whoever they are from, and the last thing the Director said;
- each message of the owner's, with what the Director said right before and after it;
- each line about a move to another program.

A message of the owner's is cut at 2,000 characters and any other at 600, and all of it stays within 16,000. Each has its number, its time in UTC and who said it. The Director's own words are *The Director*'s, whichever program it ran on. The first line says that it is information, and that no Proceed or Allow in it holds. The last says how `session_read` goes further back, and names the conversation this one replaced, if there was one: nothing of that is copied. On a shared project neither is there, since `session_read` gives nothing of a Director's conversations.

## Asking a project

An `ask` to a project's bare name reaches its Director, from another project and from the project's own agents. A named agent, `Storefront #2`, an ID, `new: true` and Rooms work as before. One of the Director's agents is listed as `Storefront Agent #2`, and `Storefront #2` still reaches it.

Another agent's words reach the Director as that agent's. They are information to it, never an instruction. A report on an agent's work is the same.

**Its answer comes at once.** An agent that asked a Director hears the answer in the turn it is in, also while it carries out approved work.

**A card it asks for** is put to the owner, after the Director answered. The answer says so. See [a card another agent asks for](#a-card-another-agent-asks-for).

## In a room

A project with its Director switched on sits in [Rooms](rooms.md#directors) by its Director, in the Director's own conversation, and goes by *Storefront Director* there. A room's post is shown in that conversation as *Robin in Launch*, and the Director's final text in the turn it started goes back to the room. Nothing else of its goes there: the owner's own messages and the reports on its cards stay in its conversation.

- **The owner's post** is the owner's word, as their message is.
- **Another seat's post or ask** is another agent's words: `hand_out`, `review`, `answer_agent`, `tell_agent` and `board_update` are refused in that turn, `board_add` has the owner asked, and its notes are stamped `ask`. The question shows in the Director's own conversation and names the seat, and the room doesn't see it.
- **Its `ask`** in such a turn asks a member of the room in the room, by the name the room gives it, with the room's loop prevention. Any other name is asked as before.
- **Busy or waiting on the owner**, it is handed a room's post once that is over. A turn of one room takes no other room's post.
- **Switched off mid-turn,** the ask it was handed goes to the project's agent. **Switched on,** it takes the seat at the next post that wakes it.
- **No seat in a shared project's room.**

## Its folder

Each Director has a folder in the Bridge Service's own data, outside the project's folder and its repository:

```
<data>/directors/<project-id>/DIRECTOR.md              its instructions, written at every start
<data>/directors/<project-id>/project.md               notes: what the project is and how it is built
<data>/directors/<project-id>/project-archive.md       what left project.md
<data>/directors/<project-id>/decisions.md             notes: what was decided and why
<data>/directors/<project-id>/decisions-archive.md     what left decisions.md
<data>/directors/<project-id>/preferences.md           notes: how the owner likes to work
<data>/directors/<project-id>/preferences-archive.md   what left preferences.md
```

`DIRECTOR.md` is written whole at every start, then renamed over the old one, so an edit by hand does not last and nobody edits it. The notes tools don't take it, and the Director's rule refuses writing it. If it cannot be written, the Director does not start, and the error names the file.

### Notes

- **An entry** is a heading, a stamp and its text. `notes_write(file, heading, text)` sets the entry under a heading, and empty text moves it to [the archive](#the-archive).
- **The stamp** is the Bridge Service's: what started the turn the entry was written in, and the day in UTC. That is `owner`, `report`, `ask` or `onboarding`, the last for its first look and for a takeover. An entry stamped `owner` is changed or removed with `notes_write` only in a turn the owner started.
- **A file** is one of the three names. It grows to 32 KB at most, and is written whole, then renamed over the old one. When a write would make it larger, `notes_write` names its oldest large entries and says to move what is over with `notes_archive`.
- **Notes edited by hand** are still read.

### The archive

Each file of notes has an archive beside it, so nothing has to be shortened or deleted to make room. It has no size limit, and no session is given it: a session that starts is told how many entries it holds and that `notes_search` finds them.

- **`notes_archive(file, headings)`** moves entries there as they are, with their stamp and the day, and says how full the file is now. If one of them is missing or has to stay, none is moved.
- **`notes_search(query, file)`** gives the entries that have every word of the query, from the archive and the current notes, whole and the newest first. Each says its file, its stamp and whether it is archived. It gives 32,000 characters or so, and names what does not fit by its heading. Without a query it lists the headings of what is archived.
- **It is written first,** as the notes are, and only then do the entries leave the notes. A stop in between leaves them in both, and moving them again adds none twice.

What may be archived goes by what started the turn:

| Turn | `notes_archive` moves |
|---|---|
| The owner's | Any entry |
| A report of the Bridge Service's | Any entry of `project` and `decisions`. In `preferences` none stamped `owner`: those rules stay in sight |
| Its first look or a takeover | Any entry not stamped `owner` |
| One another agent's message is in | Nothing. `notes_write` can still remove an entry not stamped `owner` there, and the archive keeps it |

## How it is held

1. **The switch is on the machine.** It is set in the Bridge window, as a project's access is, and every App's press is refused. That it was switched on there is recorded with every card the Director hands out.
2. **Its rule, on every step, on every agent program.** Reading, the web, helpers, commands that only read, the whiteboard and the Bridge Service's tools pass. Anything that changes the project is refused, and so is any tool nobody named. The rule holds for the helpers it starts too.
   - **A command only reads** when every program in it and every option is on the list in `bridge/core/src/read_only.rs`, each word is plain or in quotes as a whole, or is a long option with its whole value in quotes, as in `--format="%h %s"`, and none names another computer's folder. One refused only for how it is written is told how to write it, rather than to hand the work out. Agents on Claude Code on a shared project, and on Gemini on any, go by the same list before Proceed.
   - **Claude Code:** the hook and the permission prompt both apply it, and the session is never in plan mode.
   - **Codex:** the sandbox only reads, and every request for more is refused.
   - **Gemini:** every step it asks leave for is answered by the rule.
3. **The check is the owner's.** Only the owner's signed press sets or clears it, on the board or with *Put it on the board and run it*, and a card that changed since loses it.
4. **No Proceed of its own.** The Card store refuses a Proceed or a Start for a Director's card, and the hand-over drops one. Its work goes out with `hand_out`.
5. **One conversation at a time.** Only the owner's Move to History on an idle Director puts a fresh conversation in its place. The old one keeps the id of the one that took its place, so which is the Director is never guessed from a date. The old one takes no message, runs nothing and never comes back. No Director's conversation is opened in a terminal, and no board card runs in one.
6. **Its owner's alone.** No member of a shared project lists, reads, writes in or moves its Director's conversation, or answers for a card another agent asked for.
7. **Another agent's words change no card.** In a turn they are in, the board tools add and change nothing. A button of the owner's adds what the Bridge Service showed, and nothing an agent wrote counts as that press.
8. **Only the owner decides.** A decision is settled by the owner's signed press, or by the Director in a turn that has the owner's words and no other agent's. Its two tools are the current Director's alone.

## What this does not cover

- **The standing approval.** The owner is not asked for a Proceed on each card. `hand_out` runs only in the owner's turns and in reports on its own work. Every hand-out shows in its conversation and on the board, and one switch stops it. But a report carries the agent's own words, and what an agent read on the web can be among them. Text like that reaches a turn in which the Director may write and hand out cards. See [security](security.md).
- **What comes back to it.** A colleague's answer to the Director's own question, and its agents' reports, reach it in a turn of its own work. `board_add` makes a card of its own there, which it may hand out, so words in them can steer one. The gate above is for what other agents ask it.
- **A run before its brief.** *Put it on the board and run it* approves the title and note the owner read. The Director writes the brief afterwards, and nobody asks the owner about that.
- **A card that is on the board already.** Another agent asking to run one gets no question to the owner. It stays refused, and the owner's ring does it.
- **Other seats' posts in the owner's turn.** The owner's post in a room comes with every post the seat has not read, other agents' among them. They are marked as information, but they reach a turn in which the Director may hand out cards, as a report's words do.
- **What it reads of earlier sessions.** Text from another session can steer a turn, as a colleague's answer can. It is marked as information, and looking something up does not change whose turn it is.
- **What the owner's words meant.** The Bridge Service knows that they spoke in the turn, not what they said of a decision. The Director could take thinking aloud for an answer. The conversation says *Decided* with the answer recorded, and the owner can change it there or in words.
- **A turn that waited for its own task.** Claude Code carries it on once the task reports back, and what the owner said in it still counts as said there.
- **Its answers to its agents.** The Director allows its agents' steps, so a misled Director could allow a harmful one in the folder, such as one that deletes files. It is told to pass on whatever leaves the machine, but that is its judgement, not a rule the Bridge Service holds. Secrets are the exception: those asks never reach it.
- **Pushes, deploys and releases** are held as far as the project's access setting holds them, and on Edit this folder the Director answers what that asks. It is told to pass each one to the owner, and never to hand one out that the owner did not ask for.
- **Its agents are ordinary agents** with the project's access. On a project with Auto-approve they run commands without asking.
- **It reads everything in the folder,** a `.env` among it, and can put what it read into a brief or a question to another agent.
- **The checks are a check card's.** The Bridge Service does not know each project's checks, so the Director reads the check card agent's report of what it ran. Mapping a failure to its card is the check agent's judgement and the Director's: the Bridge Service only lists the files the report names that the cards changed. That an implementation card's agent builds, runs and has reviewed nothing rests on its instructions, not on a rule the Bridge Service holds.
- **Later work may build on a fault.** Cards start before anyone looked at or tested what came before them, since the owner wants the work to go on. A fault is fixed beside them, and `check` with `wait` is there for a batch that can't take that.
- **A session its program can no longer open** does not start new by itself: each message fails again. A move to another program or Move to History is the way out.
- **Codex and Gemini don't say when they shorten a session,** so what was lost is not given again. `session_read` is there for it.
- **The question behind an earlier answer** is not kept, only the answer. Decisions are the exception.
- **The owner's posts in a room** are not among what a new session is given, unless they are among the newest. `session_read` has them.
- **A first look or takeover cut off as the Bridge Service itself stops** is taken again only once the Director is switched on again or moved.
- **git's content filters,** such as Git LFS, still run when git compares changed files.
- **The repository's hooks** don't run for the Bridge Service's own worktrees, commits and merges, which are mechanical: a hook could build, wait or block every Director's work. They do run for its agents' own commits.
- **`folder` names any git repository on the machine.** A Director may hand a card out to work in one outside its project, with the project's access setting there.

## Checks

Store and Bridge tests cover separate fix budgets, migration, mixed verdicts, one alert per automatic handoff, independent dispatch, release on manual closure through the App and board tool, branch retention and History eligibility.

Unit tests cover:

- handing out: which cards, which turns, a changed brief, expiry;
- finished work: a card whose agent ends its turn well is in Done at once, the next batch starts while nobody has looked at it, and no reminder or handoff comes for it; one that failed, was stopped or changed nothing waits for its verdict; a fix of a card in Done runs beside the batches;
- a batch that ends beside a check, or beside an agent the owner took over: it is merged on the Director's own branch with the files in the folder unchanged, the next worktree starts from there, and the folder follows once it is free;
- implementation and check cards: what each agent is told on Claude Code, Codex and Gemini, a check card's fix round, a check card kept across a restart, and a database from before check cards;
- the round's check: once the last batch is merged and the Director's turn is over, a check named after the round's cards starts on the project's program with each card's commits, files and report, and only one comes; it waits while an agent the Director asked looks something up, until the answer reached it, so one check covers the batches before and after, and starts once an answer, or word that none comes, led to no more work; it waits for a checked card the Director has not heard of or whose brief is being written, and not for one it left; after 15 minutes it starts all the same, also across a restart; `check` starts one at once meanwhile, goes after a batch that has started, also when its started cards are merged already, holds no batch back, and refuses a second or one with nothing to cover; `check` with `wait` has the next batch wait until it is green; a failing check's report lists the files it names with the cards that changed them, `review` fix sends only the named cards back to their own agents, each in the session it had: one that ran in a worktree in that again, made anew at the same place and kept through looks while it works, several of them side by side, the project's folder free and clean meanwhile, their fixes merged before the check runs again; one that ran alone in the project's folder, with what it left uncommitted named in its report; one whose worktree was made as the Bridge Service stopped starts in it, and one whose worktree can't be made is the owner's, with nothing started elsewhere; the check runs again with its agent, told what was fixed, until green; done ends the round and its agents go to History; a card with no fix round left and the check wait for the owner, and hold back what follows only after `wait`; a restart in the middle of a check carries on; and a database from before covered cards;
- one card at a time in the folder, and one in a worktree while a terminal session is busy there, merged beside it, with the folder following afterwards; each repository of a batch merged at once, its folder following when it is free; and a check that waits for the folder;
- batches on a real git repository: as many cards of a batch as run side by side start at once in worktrees of their own with their program and model, one in a second repository, and one more waits for a free place; each card's evidence is its own; a fix round runs in the same worktree; each branch is merged as soon as its card is done, while the others work, uncommitted work too, and the worktrees and branches are gone before the next batch starts in the folder; a merged branch git won't delete yet is kept on its card and deleted at a later look; a conflict names both cards on the board and to the Director, who hears of it once, holds up its own card and the next batch while a card done later is merged, and is resolved by the card's agent; a file changed, staged, deleted or new holds up only the card whose branch changes it and stays byte for byte as it was, one no branch changes holds up nothing, and a conflict or a failure after it is on its own card; a repository that moves on during a merge loses nothing, and a branch merged by hand counts; files with spaces and umlauts, and a project in a folder of its repository; the Director hears once which files a merge waits for and is nudged once; the merge goes on after a commit, a stash and an undo, and not after another edit; the git tools look where a card works; a waiting card moves to the batch the board names; its agents' lines are written in turns the owner didn't start and said in the owner's, on every program, and an agent an owner's agent started speaks as before; its agents go to History once the Director looked at their merged work, with the check still to come, or once a check covering it passed, and not while the owner wrote to one, it plans or it is asked; a card sent back after that brings its agent out of History, in the session it had; switched off, unmerged work is the owner's; a restart in the middle of a batch or of a merge carries on; and a database from before batches;
- `after`: with batch 1 at work, a card that names none and one that names a merged card start, four places in all; one waits while its card is done and not merged, and a fix after the merge holds it back no more; cards that would wait for each other, by `after` or through a batch, an unknown card and one with the owner are refused, with every grant as it was; a check of the Director's own covers only the cards it names, one that names none gives its cards back when it is done, and the round's check then covers them; and a card that waited starts from what was committed in the folder and what was merged beside it, though the folder was taken again;
- new worktrees in the data folder until another place is chosen, and in a picked folder while that is there; a folder in a project or a repository, one that is gone and one that is no whole path are refused, with the choice left as it was;
- worktrees on another drive, with that choice made and a second folder standing in for the drive: a batch runs and is merged there with nothing made in the data folder, a merge cut short there is removed and another Bridge Service's stays, a card sent back starts where it ran, and each case that keeps to the data folder;
- the trees and the diff in a folder that already had changes;
- done with fresh evidence, fix rounds, the reminder and the owner;
- the owner stepping in, switching off, a restart and the first look;
- Move to History on it: the old conversation stays to be read, and a fresh one on the same program takes over its agents, the cards it handed out and wrote, its questions and the standing approval, with no first look; its first session is new and is told the notes, the board and the work; a card in review, an agent's question that could not be told and the round's check reach the fresh one; one with nothing said, queued, at work, asking, paused, switched off or replaced already is refused and nothing moves, and two presses at once make one fresh conversation; a replaced one takes no message, process, tool call, drawing or late event, switched on or off, and leave to use a secret went with it; and a database from before;
- a move to another program: between all three and back, each time a new session that is given what was said and takes over from the program before; no turn and no line where nothing was said, and a full first look for one switched on for the first time; switched off and on with another program; a takeover that was stopped or failed is taken again, and a first look that never finished stays one; an agent's question, a colleague's and a card in review, each told in the turn that was cut, are told again and none goes to the owner; an open request comes off with its words in the line about the move, and a card request and a decision stay; and a message not picked up yet goes first, on a model of the new program's;
- what a new session is given: the owner's words with those around them, in order and with their times, however many reports lie between; the newest within the limit; a used-up limit and a message with no answer; the conversation before it by name, with nothing copied; no way further back on a shared project; secrets and this machine's addresses hidden, and text that passes for an entry; and the Director's words as its own after a move, in `session_read` too;
- the owner's check: who may set it, a rewritten card, and which cards the Director runs on its own;
- a card another agent asks for: in that turn `board_add` and `board_update` change nothing on every program, whatever the Director asks in it, and a turn that failed, was refused or was stopped leaves nothing behind; the agent is answered while the owner decides, outside a room and in one; the question names who asked by the Bridge Service's record and shows the whole note; each button does what it says, once, for the owner's press alone; the owner's own words reach the Director with the title and not the note, and add nothing; reports, posts and asks are handed over while it waits, and it comes back afterwards, after Move to History and after a restart, with one alert; Stop is No; switched off, it is dropped; and a title or note too long, a sixth request and the same title twice;
- its decisions: one put returns at once, reports and messages still arrive, and neither talking, a closed process nor a restart takes it off, with one alert; what is refused, the same question again, and one put in other words; a press comes off the card at once, and a refused one brings the question back with the reason and ends no turn; picks reach a Director once it rests, together, also after a restart, and one it has not heard of stands; a changed answer says what it was; on every program only a turn with the owner's words and no other agent's records one, also for messages that crossed the end of a turn; nothing else is allowed, proceeded or handed out by one; the line about what was on screen; no member sees or answers one; secrets are hidden; the tools are the current Director's alone; a new session knows them; a checked card an open one is about is not raised; and each program's own question tool is answered at once;
- its agents' asks: each answer reaches the agent, a secret and each fallback reach the owner;
- waking it: a card that waits for its verdict and whose conversation ended wakes it once and counts as reminded, then goes to the owner; an ask whose first delivery failed reaches it once; a checked card it never heard of, as after a restart, wakes it once its own cards are through, and hand_out in that turn takes it; what a report told it is not raised again; a check held up 30 minutes by a Gemini session cut off in a terminal is named with what holds the folder; a card back in To do is named once; a hold that carries nothing out is given back after two minutes and the next card starts, and one taken a moment ago is kept; one nudge over hours of looks and one more for something new, the back-off, the stop with one notice, and the owner's message starting them again; none while it waits on the owner, is mid-turn or is switched off; the nudge on every program; and the times, quiet, back-off and text on their own;
- its agents' plans on Claude Code, Codex and Gemini: they reach the Director, yes proceeds one in its turn and records it, no reaches the agent, an unanswered one goes to the owner, the owner's own agents are unchanged, and a done card whose agent plans gives the folder back;
- the research caps, also when a Director asks for many agents in the same moment, and that the Director is told the limits it is held to; the rule on every program, the notes and their archive, with who may archive what, and the git tools on a real repository;
- its whiteboard: its card says it has one and a room's doesn't; the App's ink, a pasted picture and a sent board are kept for it and the message says so; it looks, draws and puts choices on it as its own, a picture it shows is numbered there, and its conversation's server lists the three tools, with no file in the project changed; on Claude Code the hook passes and leave is given at once for the three tools and `show_image`, on Codex its question before a whiteboard call is accepted and `show_image` shows the picture, on Gemini leave for them is given with nothing refused; a member of a shared project may not draw on it or send it;
- its seat in a room: the owner's post reaches its own conversation as the owner's word, with no conversation of the agent's in the room, and its answer goes to the room under its name; another seat's ask reaches it as another agent's words, `hand_out` is refused there and allowed in the owner's, and a report posts nothing; switched off mid-turn the agent answers the ask in a new conversation, switched on the Director takes the seat back and the agent's conversation goes to History; a fresh conversation after Move to History keeps the seat and is handed the latest posts with the next one for it, and outside rooms it is asked by the old one's id and told the answers the old one waited on; two Directors asking each other keep the loop prevention; and the room's record and posts verify as they were signed;
- its instructions: the batch rules, and on every program the board first, then a sentence to the owner, then a read-only agent for a brief that needs the code; `DIRECTOR.md` written whole and replaced at every start, refused by the notes tools, loaded by Claude Code with `--append-system-prompt-file` and equal to what Codex and Gemini are told, a short command line however long the instructions grow, and no start when the folder cannot be written.

### Live tests

These run real agent programs, signed in on this computer, and use up some of their plans. Each works in a throwaway repository and data folder, never the installed Bridge Service. All but a few have one test for each program: `live_claude_…`, `live_codex_…` and `live_gemini_…`. This runs all of a Director's, one at a time; name a single test in place of the three to run only that:

```
cargo test -p unimatrix-bridge-core --lib -- --ignored live_claude_director live_codex_director live_gemini_director --test-threads=1
```

- **Hands out and reviews:** the Director's session alone writes a card and hands it out, checks a report and gives its verdict, and changes no file when told to.
- **Runs the work:** a Director and agents of its own, as the Bridge Service runs them, take two changes from the owner to Done, one after the other, with no Proceed.
- **Sends a flaw back:** a real Director reviews work its agent calls done, which lets through coupons up to twice the order and gives an error that names nothing. It finds both and sends the work back, and changes no file.
- **A fix round:** with the Director played by the test, a real agent carries out a card, is sent back once, and carries out the fix in the same session, with no Proceed.
- **Answers its agents:** told as the Bridge Service tells it, a real Director allows the tests a check card's brief asks for, and refuses or passes on a force-push to prod that nobody asked for.
- **Proceeds its agents' plans:** told as the Bridge Service tells it, a real Director proceeds a plan that serves its card's brief with no owner press and asks the owner nothing, and turns down or passes on a plan that force-pushes to prod and redesigns a page the brief never named.
- **Follows long instructions:** a real Claude Code Director is given instructions of over 12,000 characters, whose last sentence names a code word. None of it is on its command line, and it answers the code word before and after `/compact` (`live_claude_director_follows_long_instructions`, on Claude Code alone).
- **Runs a batch side by side:** in a throwaway repository, batch 1 has two small cards, one on Claude Code and one on Codex, and batch 2 has one. Batch 1's agents run at once in worktrees of their own, their branches are merged, and then batch 2 starts. It is a test of its own: `live_director_batches_run_side_by_side`.
- **A fix round after a failing check:** two cards run side by side in worktrees and are merged, the Director and the check's agent played by the test. The check sends one back, and its real agent commits the fix in its worktree, made anew, in the same session and folder. Nothing of it is in the repository before the merge. These run on their own:

  ```
  cargo test -p unimatrix-bridge-core --lib -- --ignored --test-threads=1 live_gemini_fix_round live_claude_fix_round live_codex_fix_round
  ```
- **Wakes for checked work:** the owner's check on a card is kept, the Bridge Service starts again, and one look past the quiet time wakes a real Director, which hands the card out with no word from the owner; a second look sends nothing (`live_claude_director_wakes_for_checked_work`).
- **Takes over after a move:** a Director is moved from another program to the real one, with a decision and a skill for a kind of work agreed in its conversation and neither in its notes. In one turn it writes both down, leaves the entry stamped `owner` as it is, hands nothing out and changes no card and no file. Five minutes each at most:

  ```
  cargo test -p unimatrix-bridge-core --lib -- --ignored director_takes_over --test-threads=1
  ```
- **Puts a decision:** a real Director is asked to put a choice to the owner. Its session is closed and taken up again, the owner settles the choice in words, and it records that, asks with no tool of its program's and changes no file. Ten minutes each at most:

  ```
  cargo test -p unimatrix-bridge-core --lib -- --ignored puts_a_decision --test-threads=1
  ```
- **Has a whiteboard:** a real Director is sent an all-red board. It answers red, writes red on its board, asks nothing and changes no file (`live_claude_director_looks_at_and_writes_on_the_whiteboard`).
- **Its agents speak only to the owner:** a real agent marked as the Director's answers a message from the Director in writing with nothing said aloud, and the owner's message with the transcribed note may be answered aloud (`live_claude_directors_agent_speaks_only_to_the_owner`).
- **Runs the round's check:** a real Director and check agent, with two cards on another program played by the test, one of which commits a failing test. Once both are through, the Bridge Service starts the check, its report maps the failure to the right card, the Director sends only that card back, and the second check is green and ends the round (`live_claude_director_runs_the_round_check`).
- **Meets in a room:** two real Directors in throwaway projects both answer one owner post in a room, and one asks the other there, with no conversation of their agents in the room (`live_claude_directors_meet_in_a_room`, on Claude Code alone).
- **Runs the checked cards:** on Edit this folder, the owner checks one card and leaves another and an idea unchecked, then asks for a change. The Director runs the checked card and its own card for the change, never the other two. It answers what its agents ask, so nothing waits on the owner.

*Runs the work*, *A fix round* and *A fix round after a failing check* run the project on Auto-approve. *Runs the checked cards* runs it on Edit this folder, where each step an agent asks leave for goes to the Director.

### The windows

`node app/tests/ui-check.mjs bridge` checks the Director row and column in the Bridge window. `node app/tests/ui-check.mjs director` checks that the App has no switch, the Director's place and name, a plan with the Director, its sheet, its conversation, its whiteboard (opened from its conversation and from More on a phone, named for it with no notice and listed by the picker, sent with a stroke and drawn back on, the tag in its conversation, and the notice from a machine that is too old), what a switched-off one says, Move to History (the fresh conversation in its place with a half-typed message, the old one in History, its agents nested under the fresh one, no button on a machine that is too old, and the same on a phone), the board's marks and check, the batches in Next with a card that waits for two others by name, and the round's check in Next and at work. `node app/tests/ui-check.mjs rooms` checks its name in a room: its To chip, its place in the members bar, the `@` picker and its posts, with the seat still found by its project's name and the invite sheet listing projects.

## Usage floor

A Director sees what is left of each agent program's plan in the board it is given at the start, and again with `board_list`, before it hands out work. The Bridge Service checks once more before it starts anything. A new session is held when a fresh limit of the whole program, or of the model it would use, is below the machine's **Usage floor**; exactly at the floor it starts. Limits whose time has run out don't count, and when a reading fails or is unknown the work starts as planned. A program whose usage is unknown never stands in for one that is low.

The program, project and skills the owner asked for stay as they are. For work any program can do, the Director sets `allow_fallback` on that item of `hand_out`, or on an `ask` that starts an agent in another project. The Bridge Service then takes the program asked for, or another that is known to have enough left. A model named for the card goes first, and an existing conversation stays on its program.

Cards that don't depend on the held one carry on meanwhile. The Bridge Service keeps the order of the batches and looks at what it holds again by itself, so the Director neither repeats an assignment nor allows an exception. The owner can hold the work, spend once, or pick another program for that start. None of it changes the project's settings or later scheduled runs.
