# Gemini (Antigravity's `agy`)

UniMatrix's third agent program, beside Claude Code and Codex. The App calls it Gemini; its command, and its id on the wire, is `agy`. What is below was tried with `agy` 1.5.16 to 1.5.20 on Windows 10; where a point needs another version, it says so. The live tests try the main points again with the `agy` on your computer (`cargo test -p unimatrix-bridge-core -- --ignored live_gemini`).

## The program

- A native program, not an npm shim: `%LOCALAPPDATA%\agy\bin\agy.exe` on Windows, `~/.local/bin/agy` on Linux and a Mac, put on `PATH` by its installer. It updates itself.
- It uses its own sign-in: a Google login kept in the system's keyring, or `GEMINI_API_KEY` with `"modelProvider": "gemini"` in `~/.gemini/antigravity-cli/settings.json`, or Google Cloud's credentials with `AGY_ADC_AUTH=true`. The Bridge Service holds no key. A program it starts with another `USERPROFILE` is still signed in.
- `agy login --status` says whether it is signed in, from 1.5.28 on: it ends with 0 if it is and with 1 if not. 1.5.20 does not know it and ends with 2.

## How a conversation runs it

`agy acp --cli_dir_name unimatrix`, its Agent Client Protocol server: JSON-RPC 2.0 over its pipes (`agent.rs`, `struct Agy`).

Passing `--cli_dir_name unimatrix` isolates CLI settings into `~/.gemini/antigravity-cli/unimatrix/settings.json` while still sharing `conversation_summaries.db`, `brain/` and sign-in with regular `agy`. UniMatrix copies the user's provider, custom models, GCP, credits and proxy settings there, strips `permissions` and `model`, and sets `toolPermission: "request-review"`, `agentMode: ""`, `allowNonWorkspaceAccess: false` and `enableTerminalSandbox: false`. That keeps user-configured allow rules or `always-proceed` from bypassing plan mode or skipping `session/request_permission` on `secret` and `board_start`. Where that file can't be written, Gemini doesn't start, and the conversation says why.

No switch keeps `agy` from running what a project brings in `.agents/`, `.agent/`, `_agents/` and `_agent/` as it starts, so it doesn't start in such a project until the owner trusts [those commands](security.md#a-projects-own-start-up-commands).

Its print mode (`agy -p --output-format stream-json`) is not used for conversations. Run that way it approves its own plan, settles questions itself, and sends no event for a question or a request for leave, so nothing would wait for the user.

| What | How `agy acp` does it |
| --- | --- |
| Start | `initialize` (advertising `clientCapabilities.elicitation.form`), then `session/new` with the folder, the MCP servers and `_meta.antigravity.systemPrompt.append`, which carries UniMatrix's instructions. About 1.2 s. |
| Carry a session on | `session/resume` with its ID, in about 1.2 s, without replaying it. It takes the instructions and MCP servers again, and remembers what was said. |
| Modes | `default`, `accept-edits` and `plan`, set with `session/set_mode`. No `auto` on Windows 10. |
| Model | `session/set_model`; `session/new` answers with the list and `currentModelId`. |
| A prompt | `session/prompt`, answered with its `stopReason` when the turn ends. |
| A message while it works | Another `session/prompt`: the earlier one is answered at once with `end_turn`, and the newest one's answer ends the turn. |
| Stop | `session/cancel`; the prompt is answered with `cancelled`. |
| Close | `session/close` before closing stdin, so background tasks stop and conversation state flushes cleanly. |
| What it does | `session/update`: `agent_message_chunk`, `agent_thought_chunk`, `current_mode_update`, and `tool_call` / `tool_call_update` with the tool's `name`, `kind`, `status`, `rawInput` and `content` diffs. |
| Leave for a step | `session/request_permission` with two options, `allow` (`allow_once`) and `deny` (`reject_once`). No Always: UniMatrix keeps that itself. Concurrent requests (such as from subagents) queue rather than overwriting one another, and each is judged when its turn comes, by what was allowed meanwhile. A request held four minutes still goes on. |
| A question | `elicitation/create` (form mode) mid-turn, including from subagents. Answers go back in the same turn (`accept` with `qN` / `qN_other`; `decline` when the user types instead; `cancel` on Stop). Falls back to the end-of-turn `ask_question` path on older `agy`. |

**Before Proceed** a turn runs in `plan` mode:
- It reads its folder's files with `read_file` without asking. It asks before reading a file it guards there, such as `.env`, and any file outside: the first goes ahead, and the second goes by the rule every step does.
- An edit to a project file asks, as in `default` mode. Told the plan was approved, it tried `edit_file` on a file in its folder; the request came, was refused, and the file was left as it was. Told only to edit at once, it kept to its plan instead.
- Every command asks, even `Get-ChildItem`, since `enableTerminalSandbox` is off. UniMatrix lets through those that only read (`bridge/core/src/read_only.rs`) and refuses the rest.
- **A refusal ends its turn at once, without a word to it.** So the turn is carried on with a message saying why (`AGY_READ_ONLY`), up to three times. A turn that still ends on a refusal after that fails, naming the step.
- **A refusal also cancels the steps asked for alongside it**, and those still come as `tool_call` updates, often after the refusal. So only its own words after a refusal, or a plan, mean it went on. A turn that took such a `tool_call` for progress would end without a word and wait until the user asked.
- Most refusals are compound commands (`;`, `{ … }`, `$_`), so its instructions say a command runs only on its own.
- Its plan is a file of its own outside the project: a `write_file` or `edit_file` call with `ArtifactMetadata.RequestFeedback` into `~/.gemini/antigravity-cli/brain/<conversation>/implementation_plan.md`. The full plan text comes from `tool_call_update`'s diff (`newText`, covering revisions made with `edit_file` as well as `write_file`) or `Content`. Then the turn ends. As with Codex, the plan follows the turn, and Proceed starts the next one.

**After Proceed** the turn runs in `accept-edits` mode. Edits in the folder go ahead without asking, and commands ask: the user, or nobody with Full access. Only completed edits outside Gemini's `brain/` folder mark the project changed (`Event::Changed`). Plan mode is set again as soon as that turn ends or fails. A mode or model it does not take fails the turn rather than letting it run on.

**A question** is its `ask_question` tool (`questions[]` with `question`, `options` as text, `is_multi_select`). Because UniMatrix advertises `clientCapabilities.elicitation.form`, `agy acp` sends `elicitation/create` mid-turn with `q1`, `q2`, … (and `qN_other` for custom write-in answers), keeping the answer inside the same turn. An option it recommends starts with `(Recommended)`.

**A Director's question** is asked of nobody, since it would hold the Director's turn up until the owner answered. The Bridge Service declines it at once. A decline has no room for words, so they go into the message that carries the turn on, as after a refused step: use `decision_put`, which returns at once ([decisions](director.md#decisions)). A question from an older `agy`, which comes at the end of its turn, is answered the same way.

## The Bridge Service's tools

Gemini takes `say`, `show_image`, `secret`, the board's tools, `ask`, the whiteboard's tools (`whiteboard_look`, `whiteboard_edit`, `whiteboard_choices`), those for pictures and text files sent with a message (`picture_look`, `file_read`), those for earlier sessions (`sessions_list`, `session_read`) and, for a Director, those for its decisions (`decision_put`, `decision_settle`) from an MCP server over HTTP. Each conversation has its own server, at `http://127.0.0.1:<port>/mcp/<conversation token>`, served by the vault's address (`vault.rs`, `conversation_mcp`). The whiteboard's tools, `picture_look`, `file_read`, those for earlier sessions and those for decisions are answered by the Bridge Service itself, with a picture where one helps, and the same server gives them to Claude Code and Codex (`docs/whiteboard.md`).

- Gemini speaks MCP 2025-11-25 over Streamable HTTP. It tries `server/discover` first, and takes the refusal as a sign to fall back to `initialize`.
- Its calls of these tools come as `mcp_<server>_<tool>`, or through `call_mcp_tool` with `ServerName` and `ToolName`. Each asks leave first, as every MCP tool does.
- It gives up on a call after three minutes ("context deadline exceeded"). So what waits for the user, an Ask me secret or a board start, waits at the request for leave instead, and the call that follows carries the answer.
- **Each process has a server name of its own:** `unimatrix-bridge-<8 hex>`, the first 4 bytes of the SHA-256 of its token (`agy_server_for`), so the name says nothing of the token. A server the user added under the same name wins over the session's, and the one Add to Gemini adds for terminals is `unimatrix`, so the two never collide. agy keeps tool descriptions by server name (below), so a name per process keeps a Director's tools apart from its agents', and one process's from the next. Claude Code and Codex keep `unimatrix-bridge`, and the server answers `initialize` with `serverInfo.name` `unimatrix-bridge` for all three.
- Gemini is told to use only its own server, never a tool or tool description of another server whose name starts with unimatrix, and to say so when its own has not loaded.
- Every call's `_meta` names the conversation: `antigravity.google/root_conversation_id` and `antigravity.google/conversation_id`. UniMatrix checks `root_conversation_id` first so subagents in a terminal session resolve to their parent conversation.

**The tool descriptions it keeps**, seen with `agy` 1.5.20:
- Every time a session connects to an MCP server, agy writes that server's tool descriptions to `~/.gemini/antigravity-cli/mcp/<server>/<tool>.json`, with `instructions.md` when the server has them. Each connect writes the folder again.
- `mcp/` sits under the app data folder, not under `--cli_dir_name unimatrix`, so every Gemini session on the machine shares it: every Bridge Service's, every test's and every build's.
- The model reads these files itself, with `read_file`, before `call_mcp_tool`. Healthy sessions do it too.
- A session's own server can fail to load. agy then logs `Failed to preload the session's MCP servers: context deadline exceeded`, and `still connecting` for up to 5 minutes. The model may then list `mcp/` and read the descriptions an earlier session left there, which can be out of date.

So the Bridge Service deletes `mcp/<the process's name>/` when a process ends (`AgyToolFolder`). As it starts, it deletes any folder named `unimatrix-bridge` or `unimatrix-bridge-<8 hex>` whose files were all last written more than 7 days ago (`sweep_agy_tool_folders`), and touches nothing else in `mcp/`. A process ends after 2 hours without a message, unless a plan or a question waits, and agy writes its folder on every connect, so only a dead process's folder gets that old. The bare `unimatrix-bridge` of older builds goes once none has connected under it for a week.

The folder appears to take the name `session/new` gives the server in `mcpServers`, not its `serverInfo.name`: other servers' folders carry the names they were configured with. The live test `live_gemini_resumes_its_session` checks it.

`--app-data-dir` and `--gemini-dir` would move `mcp/`, but they also move `conversations/`, `brain/` and `conversation_summaries.db`, which the Bridge Service reads and `session/resume` needs. So they are not used.

## In a terminal

- **Add to Gemini** runs `agy mcp add --type http unimatrix <url>`. Its flags have to come before the name. That writes `~/.gemini/config/mcp_config.json` (`serverUrl`), and UniMatrix then sets `timeoutSeconds` to 3600 there.
- A terminal's call names its conversation, so its request waits on that conversation, if it started in the project's folder.

## Its sessions on disk

| Where | What |
| --- | --- |
| `~/.gemini/antigravity-cli/conversation_summaries.db` | SQLite, one row per conversation: `conversation_id`, `title`, `workspace_uris` (JSON list of `file:///` addresses, the drive letter in either case), `status` (`CASCADE_RUN_STATUS_RUNNING` while a turn runs, then `CASCADE_RUN_STATUS_IDLE`), `parent_conversation_id` (set for a helper agent), `app_data_dir` (`antigravity-cli`; its IDE's conversations say `antigravity`). Read only. |
| `~/.gemini/antigravity-cli/brain/<id>/.system_generated/logs/transcript.jsonl` | One step a line: `step_index`, `source` (`USER_EXPLICIT`, `MODEL`, `SYSTEM`), `type` (`USER_INPUT`, `PLANNER_RESPONSE`, `GENERIC`, `SYSTEM_MESSAGE`), `status`, `created_at`, `content`, and on an answer `tool_calls[]` whose arguments are each written as JSON in a string. What the user typed is inside `<USER_REQUEST>`. A turn ends with a `PLANNER_RESPONSE` that has words and no tool call. |
| `~/.gemini/antigravity-cli/conversations/<id>.db` | Its own store, in protobuf. Not read. |
| `~/.gemini/antigravity-cli/mcp/<server>/` | Each MCP server's tool descriptions, one `<tool>.json` each and `instructions.md`, written on every connect and shared by every session on the machine. Not read. A process's own folder is deleted when it ends, and week-old ones as the Bridge Service starts. |

The sessions a program starts, through ACP or `-p`, are written the same way as a terminal's. UniMatrix tells its own apart by its own records, as it does for Claude Code and Codex. `session/new` without a prompt leaves an empty conversation behind, which is why the models are read from `agy models` instead.

## Models

`agy models` prints a line, then `id<TAB>name` for each model. The first one is what `agy acp` runs when none is picked (`gemini-4-neon-high`). There are Gemini 4 Neon, Carbon, Argon and Hydrogen, each at several efforts, the Orchestrators, Gemini 3.8 Flash, Claude Opus 5.5 and Sonnet 5.5, and GPT-OSS 120B. Flash and GPT-OSS are left out with Haiku (`model_refused`).

## Usage

What is left of the plan is read in print mode, about 3 s for an answer, with no turn and nothing used:

```
agy --log-file <data folder>/agy-usage.log -p /usage --output-format json
```

- An `agy` that does not know `/usage` in print mode takes it for a prompt and spends the plan on it. Versions from 1.1.11 on know it, so `agy --version` is asked first, every time since `agy` updates itself. An older version, or one whose version can't be read, is never asked.
- The answer counts only with `num_turns` 0 and `command.name` `usage`. Any other answer means it was taken for a prompt: that version is not asked again while the Bridge Service runs, **Refresh** included, and a newer one is tried again.
- `command.data.groups` has the limits as `buckets`. `remaining_fraction` is what is left. Those whose id starts with `gemini-` cover Gemini as a whole; the others, for the Claude and GPT models, go by their group's name. A `reset_time` in 1970 means there is none.
- It ends with exit code 2 when it is signed in with an API key, which has no plan. The answer names no account, so machines on one account are told by the time their weekly limit resets.
- `--log-file` keeps it from leaving one more log in its own folder each time. Use this form, not `agy usage`.

`bridge/core/src/usage.rs` reads all three programs.

## Briefs

On a machine with neither Claude Code nor Codex, Gemini writes a card's brief through the same driver. It starts in a folder of the Bridge Service's (`unimatrix-run/briefs` in its data folder), so its conversation is never one of the project's, and is told where the project is. Reading the project's files goes ahead, and every step that could change something is refused, as before any Proceed. If it writes the brief as its plan, the plan is the brief.

Print mode would take the prompt only on its command line (`-p` needs a value), or as stream-json on its input. In plan mode it approves its own plan, and with auto mode, where a machine has it, it may then edit files in a Git repository outside its folder without asking. That is why briefs don't use it.
