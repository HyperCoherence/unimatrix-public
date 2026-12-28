# Voice

## The orb and voice screen

Every conversation is also a voice screen. On a desktop the **orb** sits at the start of the bar along the bottom of the window, and on a phone in the tab bar under it. Its color reflects the current state:

- **Slate:** ready
- **Blue:** recording your voice, or waiting on your turn
- **Violet:** agent thinking
- **Teal:** agent actively working (with current steps rising out of the orb)
- **Green:** the agent you talk to speaking aloud
- **Grey (still):** machine offline

On **Home**, the large orb in the middle talks to whichever agents you picked, on Home or in the side menu. On other screens, it shrinks into the start of the bar along the bottom of the window (desktop) or the center of the tab bar (phone) and continues talking to the same selected agents. Nothing an agent does changes whom the orb addresses. When that agent's conversation goes to History, the orb talks to a new conversation in the same project, or, with another agent open there, to nobody: it says **No agent picked** until you pick one. Each agent also has its own small orb in the same colours, amber while it waits for you (see [Using UniMatrix](using-unimatrix.md)).

**Tap the orb to record, and tap again to send.** **Cancel** discards the recording. While recording, the orb shows who will hear it, solid blue, and the elapsed time (for example, *To Storefront* and *0:12*). That name stays until your words go out, also when you open another conversation or pick another agent meanwhile, and switching screens does not interrupt the recording. Tapping the orb while an agent is speaking stops that line and begins recording immediately.

## Agent voices and your own voices

Spoken answers play sequentially across the App in the order they were generated, never talking over each other.

- Each project gets one of eight built-in voice slots (four lower, four higher): **Default**, **Miles**, **Hugh**, **Edwin**, **Maeve**, **Bryony**, **Delia**, and **Pippa**. Each slot automatically speaks with a native voice of matching register in the line's spoken language (`en`, `de`, `fr`, `es`, or `pt`).
- Voices are assigned deterministically from each project's ID (picking the next unused built-in voice if taken), so every device hears the same voice per project automatically. On a project's sheet in the App (when **Answers aloud** is enabled), pick another voice beside its **Voice** switch to change it on that device, and press **Play** to hear it. Any voices you imported on that computer appear first in the picker, followed by the eight built-in voices.
- Voices are imported and removed, and the voice model is chosen, in the **Bridge Service** only—the App picks from each computer's list and has no button to manage them.
- With **Phonon 40M** (the default), each built-in voice profile is a 256 KB file fetched on first use and verified by SHA-256. With **NeuTTS Mini 1**, all built-in voices and the announcer are bundled with the Bridge Service.
- Voices of your own require **NeuTTS Mini 1** (picked under **Voice model**) and speak in all five languages (`en`, `de`, `fr`, `es`, `pt`). While a computer speaks with **Phonon 40M**, its own voices rest: they are not offered in the App's picker, cannot be played, and any agent assigned one speaks in its built-in voice while your choice is kept for when **NeuTTS Mini 1** is picked.
- When a different agent speaks than the last one, an announcer voice introduces the project name first. The orb only ever shows the agent you talk to. When another one speaks, a line at the top of the window names it: **Answer Storefront #2** makes it the one you talk to, without recording yet. An agent heard in a room is answered in that room.
- **Skip** stops the current spoken line and advances to the next, and **Again** replays the last line for up to two minutes. Both are at the orb for the agent you talk to, and in the line at the top for another one. **Mute** on a Home card silences that agent on the current device while keeping its text. Queued lines pause while you record, and lines waiting over a minute remain as text.
- **Spoken** in the side menu lists every line agents said aloud, with who said it and when, and plays any of them again, however old (see [Spoken](using-unimatrix.md#spoken)).

### Importing your own voices

You may only import a voice whose speaker has explicitly agreed to have their voice cloned. Everything stays on your computer—no account and no upload. Your own voices are for your devices only: people a project is shared with hear the built-in voices, because the speaker agreed to your use alone.

1. In the Bridge Service window, open **Settings → Voice** and pick **NeuTTS Mini 1** under **Voice model** (wait until it finishes downloading if it is not on this computer yet). Your own voices appear at the top of the list (with **Play** and **Remove**), above the eight built-in voices.
2. Press **Import** (or drop a `.wav` file onto the list).
3. Press **Choose** to pick an uncompressed WAV recording of clear speech (3 to 15 seconds; 5 to 8 seconds works best), and press **Play** to listen to it.
4. Check **Name** (pre-filled from the file name; names are unique ignoring case, and the eight built-in names are reserved), pick the **Language** spoken in the recording (`en`, `de`, `fr`, `es`, `pt`), and check or correct **Words** (auto-filled by local speech-to-text).
5. Confirm that you have the speaker's explicit consent, then press **Import**. The Bridge Service normalizes and copies the recording as `<name>.wav` into its own local voices folder (`<data_dir>/voices/<id>/`, so the original file can be moved or deleted afterwards), downloads the 49 MB NeuTTS voice encoder on demand the first time, and encodes `voice.mtv` locally. Any quality warnings from the encoder appear on that voice's row.

Press an existing voice of your own in the list to rename it or to re-encode it from its kept recording after changing its words or language. Removing a voice asks for confirmation first and returns any agents using it to their built-in voice. Your own voices are kept across model switches and even if you switch **Voice** off and back on.

On a headless server (`unimatrix-bridge-server`):

- `unimatrix-bridge-server voices` lists the voices on that server.
- `unimatrix-bridge-server voice add <wav> --name <name> [--text <words>] [--lang en|de|fr|es|pt] --consent` imports one recording (auto-transcribing if `--text` is omitted, and refusing without `--consent`).
- `unimatrix-bridge-server voice remove <name-or-id>` removes one.

## Answers aloud

Agents answer aloud automatically when you speak to them, and also on typed messages whenever **Answers aloud** is switched on for that device. In a [room](rooms.md#what-you-see-and-hear) they do so only when you speak.

- Spoken recordings include a note that the text was transcribed from speech; typed messages with **Answers aloud** on include a hidden note using your name (for example, *(Robin is listening.)*). Either tells the agent to speak aloud for the remainder of that turn, including follow-ups after questions, Allow, and Proceed.
- The Bridge Service provides each agent a `say` tool (via MCP for Claude Code and Gemini, or a client tool for Codex). Agents are instructed to call `say` at the start, occasionally during long tasks, and at the end with the outcome in plain sentences—never reading file paths or code aloud—and must pass `lang` (`en`, `de`, `fr`, `es`, or `pt`) for every spoken line. An agent a Director started keeps the tool, but its lines are spoken only in a turn the owner started; in a turn the Director or the Bridge Service started they are written in its conversation instead ([the Director](director.md#its-agents-speak-only-to-the-owner)).
- The Bridge strips Markdown, caps spoken lines around 300 characters, and rate-limits mid-turn speech to once every 20 seconds (speaking the last held line when the turn finishes). Spoken lines stay visible in the conversation in a lighter style.
- The App says a line in parts, so its first words come soon: it is cut at the ends of its sentences and, where a sentence is long or opens the line, at a dash, semicolon, colon or comma inside it. The next part is made while one plays. Abbreviations, dates, and short quotes and brackets are not cut.

The agent's machine synthesizes speech locally in `en`, `de`, `fr`, `es`, and `pt` using either of two local models, chosen under **Voice model** in Bridge Service **Settings → Voice** (or `unimatrix-bridge-server voice model phonon|neutts`):

- **Phonon 40M Multilingual by Gradium** *(default)*: **4-bit** (`q4k`, 60 MB, default) or **8-bit** (`q8`, 75 MB). The 4-bit and 8-bit **Voice quality** choice can be changed only while Phonon 40M is picked, in Bridge Settings and with `unimatrix-bridge-server voice quality 4-bit|8-bit`.
- **NeuTTS Mini 1 by Neuphonic** *(optional, for voices of your own)*: ~79 MB (54 MB backbone + 24 MB decoder, Q8_0, verified by SHA-256), run in the isolated `unimatrix-voice` helper process (requires AVX2 on x86-64). Built-in voices and text front-end tables come bundled with the Bridge Service; the 49 MB voice encoder downloads on demand the first time you import a voice and runs one-shot so its memory is freed immediately.

Only the picked model is downloaded; switching models keeps already downloaded files on disk so switching back needs no download, takes effect without restarting the Bridge Service, and never cuts off a sentence being spoken. If the picked model's files are not on the computer yet or it cannot be started there, the other model speaks in the meantime as long as its files are present, and the Bridge Service says why. Parts are sent one at a time, each once it is whole, packed with **Opus** (~3 KB/s) so phones on weak mobile links stay ahead of playback. (Machines older than `0.3.76` send raw samples at ~64 KB/s.)

**Notice sound:** a soft local chime plays once whenever an agent needs you (a Brief, Confirm, Question, or Secret). Toggle **Notice sound** in App Settings to turn it off on that device.

## Voice messages (on-machine speech-to-text)

Voice input requires no API key or cloud transcription service.

- **Voice** is on from the start: at its first start a new Bridge Service, with a window or on a server, downloads **Fluid Speech Pro** by FluidVoice (941 MB, based on NVIDIA Parakeet TDT 0.6B v3) followed by the picked speaking voice (**Phonon 40M Multilingual**, 60 MB in 4-bit / 75 MB in 8-bit by default, or **NeuTTS Mini 1**, ~79 MB) into the Bridge Service's local data folder, verified by SHA-256. If only the speaking voice can't be downloaded, the machine still hears recordings, agents' lines stay text, and Settings and `unimatrix-bridge-server status` say why; it is tried again with **Try again** and at each start of the Bridge Service. Switching **Voice** off in Bridge Service **Settings** (after confirmation), or with `unimatrix-bridge-server voice off`, deletes the downloaded speech and speaking models while keeping any voices you imported, and Voice stays off. A machine that ran an earlier version keeps Voice as it was: an update never switches it on.
- The orb records up to five minutes. In the last 30 seconds its clock turns amber, and at the end the recording is sent by itself. The audio goes sealed to the target machine.
- With an older Bridge Service, a recording ends at two minutes.
- **A recording is heard whole after the stop.** Four and a half minutes take about 50 seconds on a desktop with 16 cores, with up to about 5 GB of memory meanwhile. The speech program would keep that memory, so after a recording longer than two minutes it is ended and started afresh. Your message does not wait for that, and a recording that comes meanwhile is heard as soon as the model is loaded.
- **Hearing it in pieces is built but switched off.** The App's client library (`crates/client/src/recording.rs`) can cut a long recording and have each piece heard while the next one is recorded, so only the last one is left at the stop. But the speech engine leaves out a stretch when a piece begins in the middle of speech: 144 cuts through recordings of people talking lost 77 words, up to 13 in a row, and added 3, and no setting was surely free of it. [How it is tested](development.md#speech-rooms-and-mdns-tests) decides before it is switched on.
- `unimatrix-speech` (built on `parakeet.cpp`) transcribes locally on the CPU (~0.2 s for a 2-second clip, under 1 s for 10 seconds on a 16-core desktop; uses ~1 GB RAM idle and up to ~2 GB while transcribing a short message), preserving punctuation and capitalization.
- The resulting text is sent immediately to the agent, marked as transcribed and signed like any typed message. Neither the recording nor the transcription is kept on disk.
- The Task Hub cannot read any voice recording or spoken reply.

## Apps with their own audio

An App that makes its own speech, and does its own speech-to-text, needs nothing from the Bridge Service's voice. **Voice** is on from the start, so switch it off there, which stops the download and deletes the models:

- Every line an agent says aloud reaches its conversation as text, Voice on or off: a message whose `role` is `said`, read with the conversation as the other messages are. `GET /v1/spoken` lists those of all conversations on a machine, the newest 200 first. The oldest line of a page has `more` set when there are lines before it: `until=<its created_at>` asks for the page up to there, and `project=<id>` for one project's. The Bridge has already stripped its Markdown, capped it around 300 characters and held mid-turn lines to one every 20 seconds.
- Audio is only made when an App asks for it with `POST /v1/projects/{project}/voice/speak`. An App with its own voice never calls it. `voice_speaks` on a conversation says whether this machine would.
- The App's own transcript goes to the agent as a typed message ending in the transcribed note (`TRANSCRIBED_NOTE` in `unimatrix-protocol`), so the agent answers aloud for the rest of its turn, as with a recording.
