# Secrets

API keys and tokens an agent needs—such as an OpenRouter or GitHub key—are kept in the Bridge Service on your machine under **Secrets**, never inside project files or prompts. An agent requests a secret by name using its `secret` tool, and you decide whether and how it may be used.

## Modes and permissions

- **Ask me:** every use waits for your approval. The request originates from the Bridge Service (not the agent), so it never appears in chat text: the agent's Home card gets an amber **Secret** badge (*Waiting for OPENROUTER_API_KEY*), **Decisions** counts it, and phones show *Asks for a secret*.
  - Open the badge, **Decisions**, or **Requests** in the Bridge Service window to see the secret name, requester, and reason, with **Deny**, **Always**, and **Allow**.
  - **Allow** grants access for the current turn (and into the turn executing the plan it was requested for); **Always** grants access for the rest of the conversation or until revoked.
  - Allowing from the App is cryptographically signed and requires biometrics/screen lock on a phone. Neither **Auto-approve** nor read-only plan mode bypasses **Ask me**.
  - The agent's tool call waits up to 5 minutes for your decision; if still unanswered, the agent regains control knowing the request remains open and can rejoin it later without asking twice. Requests are automatically withdrawn (logged as *Withdrawn*) when the turn finishes with no call waiting, when you press **Stop**, when you message the agent instead of answering, or when it asks something else.
- **Tell me:** the agent uses the secret without prompting. The first use in a conversation is logged and shown on phones as *Used a secret*.
- **Proxy only (recommended for API keys):** works with either *Ask me* or *Tell me*, and **the agent never receives the key value**. Instead, the agent sends HTTP requests to a local Bridge endpoint (`http://127.0.0.1:<port>/<conversation>/OPENROUTER_API_KEY` in place of `https://openrouter.ai/api/v1`), and the Bridge Service forwards the request to the single configured destination URL with the auth header injected (e.g., `Authorization: Bearer <key>`) and streams the response back.
  - Works with any SDK or `curl` that accepts a custom base URL, without needing custom TLS certificates.
  - Redirects are returned rather than followed, and the target URL must be `https://` or localhost.
- **Project scoping:** each secret specifies which projects' agents can see it (all projects by default unless unchecked).

## Requests, revocation, and audit log

In the App, what waits is under **Decisions**, and the other two are under its **Secrets**. The Bridge Service window has all three under **Requests**:

1. **Waiting:** pending secret requests.
2. **Allowed now:** every active *Always* grant and in-progress turn *Allow*, with secret name, project, duration, and tooltip showing holder and approver. Press **Take back** (`DELETE /v1/cards/<card>/secret-grants/<name>`) to revoke immediately—the agent's next fetch or proxy call is refused (takes effect without phone biometrics since it only removes access).
3. **Log:** newest-first audit log of every event (*Asked*, *Allowed for the turn*, *Allowed for the conversation*, *Denied*, *Withdrawn*, *Used*, *Handed over*, *Sent through*, *Refused*, *Taken back*). Repeated proxy calls collapse into one row (*Sent through ×14*). Each machine stores its newest 1,000 log entries in its own database (`GET /v1/secret-uses`); secret values are never logged.

A phone's alert about a secret opens **Decisions**: a request on **Waiting**, and a use on **Secrets**. The number on **Decisions** counts secrets with everything else that waits.

## How values are delivered

The `secret` tool response never contains the raw secret value. Instead:

- For **Proxy only**, it returns the local proxy base URL to call.
- For **direct values**, it tells the agent to fetch the value inline inside the command that needs it—for example `GITHUB_TOKEN="$(curl -fsS "$UNIMATRIX_VAULT/GITHUB_TOKEN")" gh pr create …` (or PowerShell for Codex and Gemini on Windows).

`UNIMATRIX_VAULT` is a per-conversation localhost-only endpoint injected by the Bridge Service when starting the agent. It serves only secrets explicitly granted to that conversation and rejects requests targeting any other host so browser pages cannot reach it. (It is named `UNIMATRIX_VAULT` because Codex strips environment variables containing `KEY`, `SECRET`, or `TOKEN`.)

## Agents in a terminal

Terminal sessions can request secrets and use the [Board](board.md) in the exact same way. In the Bridge Service, press **Add** beside *Claude Code in a terminal*, *Codex in a terminal*, or *Gemini in a terminal* to register the local `unimatrix` MCP server (`claude mcp add --scope user`, `codex mcp add`, or `agy mcp add --type http`) at `http://127.0.0.1:<port>/mcp/<machine token>` (the port persists across restarts).

- Ask any terminal session to *"get the OpenRouter key from the unimatrix MCP"* or *"put this idea on the board"*.
- The session must have been started in a registered project's own folder (subfolders are refused). Claude Code identifies its call ID, Gemini identifies its conversation, and Codex matches the active session in that folder.
- That terminal session appears as a conversation in the App, and **Ask me** prompts wait for your **Allow** there.
- With `sessions_list` and `session_read` it can look up the project's other sessions. That only reads, so no conversation appears in the App for it. See [Security](security.md#earlier-sessions).
- Bridge-managed conversations always use their own isolated MCP endpoint, named `unimatrix-bridge` so the user-level `unimatrix` server doesn't shadow it. Gemini's is `unimatrix-bridge-<8 hex>`, its own per process, since Gemini keeps every server's tool descriptions in a folder every session on the machine shares ([Gemini](agy.md)).

## Storage, redaction, and boundaries

- **At rest:** secret values are stored in the Bridge Service database—protected for your Windows user via DPAPI, and on a Mac and Linux with user-only permissions in your data folder. The Bridge window never displays a saved value again (leave **Value** empty when editing to keep it unchanged).
- **Redaction:** before keeping or displaying anything an agent wrote, said, or did, the Bridge Service replaces any known secret value with `[SECRET_NAME]`.

**What the vault does not do:**

- **An agent runs as you.** An agent given Full access or Auto-approve could still read files your user can read. The vault keeps keys out of repos, prompts, and Apps and mediates normal access—it is not an OS sandbox.
- **Handed-over values can leak.** A command that prints a fetched secret writes it into the agent's session log and sends it to the model provider. Always prefer **Proxy only** for API keys.
- **Older Codex threads:** a Codex conversation started before the MCP server existed does not gain the tool retroactively, since Codex threads keep the tools they launched with.
