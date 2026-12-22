# Clients and session delivery

A **source** tells Agent Wake what to observe. A **target** determines who receives the event. They can be different clients, and only the delivery step needs a model. Choose one delivery strategy per event.

| Client tested | Observe a final turn | Wait in a running turn | Start or queue a new turn |
| --- | --- | --- | --- |
| Codex CLI 0.177.1 and desktop | Live | Live MCP | Live tool-result path and desktop queue. The desktop can still display native work indicators |
| Antigravity CLI 1.5.30 | Live | Live MCP | Live on two model families. The conversation shows `Agent Wake` |
| Hermes 0.23.0 | Live | Live MCP | Dedicated local oneshot. One included provider tested live, alternate profile and provider contracts tested offline. The conversation shows `Agent Wake` |
| Claude Code 2.1.245 | Live local transcript | Live stdio discovery and tool call with a test backend | No direct adapter or inference backend in this project |
| Gemini CLI 0.73.0 and GitHub Copilot CLI 1.0.126 | [Native stop hooks](turns.md#native-turn-hooks) | Local tool calls with a test backend | No direct adapter |
| Grok Build 1.0.77 | [Local event log](turns.md#grok-build) | Local tool search and call with a test backend | No direct adapter |
| OpenCode 1.19.6 and 2.5.1 | [Local database](turns.md#opencode) | Local tool calls with a test backend in both configuration formats | No direct adapter |
| Antigravity desktop 2.42.0 | Live, two generations in the same conversation | Live `await` (matches `ANTIGRAVITY_CONVERSATION_ID`) and MCP | Live native wake via `agentapi send-message` + local `ConversationService` (`SYSTEM_MESSAGE`, idle-first, no fake user prompt) |
| Antigravity IDE | Parser fixture | Depends on the host | No direct adapter |

“Live” describes the versions and paths exercised on one Mac. These are independent tests. None of these vendors guarantees the stability of private transcript or index schemas.

For every client, [set the stopping condition](recipes.md#stopping-at-the-goal) when registering. A count limit is enforced by the local service. A semantic goal still requires checking the original source. After completion, close the specific generation, including any redundant waits for that same task. MCP stays read-only.

## Discover waits in other skills

Preview [local integration](skill-links.md) for the client that owns the skills. A link is a short instruction about a suitable event in an existing workflow. Session delivery, the availability of an inference backend and the operating system's privacy permissions still need separate verification.

## One tool for one generation

Use this route if the active agent can call a blocking tool. It avoids sending a synthetic user prompt or creating another model turn. A client may still display that tool call.

1. Register a watch. Capture the ID and generation from the response and keep them private.
2. Generate **one** client configuration below. The command prints to stdout. It does not install a server globally, grant permission or change accounts.
3. Allow only the local server's `wait_for_event` tool if the client requires permission. Ask the agent to call it once with `{}`. Keep the client's own timeout longer than the wait.
4. Trigger the event from a separate producer. Confirm `matched` for this generation and verify the underlying result. Close or rearm from the CLI.

```sh
umask 077
arm=$(agent-wake watch --target wait --until "$(($(date +%s)+600))" signal "work-$(uuidgen)")
id=$(printf '%s' "$arm" | plutil -extract id raw -o - -)
gen=$(printf '%s' "$arm" | plutil -extract generation raw -o - -)
```

Run the command for your client. Keep these fragments in a private shell. Before starting a real agent, verify its account, model, quota and enabled tools.

### Codex

```sh
cfg=$(agent-wake mcp --id "$id" --generation "$gen" --timeout 45 --config codex)
codex -c "$cfg"
```

The result is a single TOML override with a longer client tool timeout. Pass it as one argument. The same override works with `codex exec -c "$cfg"`. See the [Codex MCP guide](https://developers.openai.com/codex/mcp/).

### Claude Code

```sh
cfg=$(agent-wake mcp --id "$id" --generation "$gen" --timeout 45 --config claude)
claude --strict-mcp-config --mcp-config "$cfg"
```

This supplies a scoped stdio tool. Claude Code still needs its own working login or a provider supported by the client. The package does not provide model access. See [Claude Code MCP](https://code.claude.com/docs/en/mcp) and [gateway support](https://code.claude.com/docs/en/llm-gateway).

### Antigravity CLI

In a **new disposable workspace**, create a private project setting. If a settings file already exists, preserve it and use a separate workspace.

```sh
(
  set -eu
  umask 077
  project=$(mktemp -d)
  cd "$project"
  mkdir .agents
  trap 'rm -f .agents/mcp_config.json' EXIT
  agent-wake mcp --id "$id" --generation "$gen" --timeout 45 --config agy >.agents/mcp_config.json
  agy --sandbox --disable-slash-commands --settings '{"useG1Credits":false}'
)
```

For an explicitly approved noninteractive invocation, an exact allow rule for `mcp(agent_wake/wait_for_event)` can be scoped to that invocation. Preserve all unrelated restrictions. Check tool completion as well as overall status. A headless response can report success alongside denied tool actions. See [MCP configuration](https://antigravity.google/docs/mcp/?tab=cli), [permissions](https://antigravity.google/docs/permissions/?tab=cli) and [credit settings](https://antigravity.google/docs/cli/credits/).

### Hermes

```sh
agent-wake mcp --id "$id" --generation "$gen" --timeout 45 --config hermes
```

The output is a JSON object accepted as YAML. Use its `mcp_servers.agent_wake` entry only in a dedicated local profile. Keep the Mac user's `HOME` so the child can see the same watch. Verify the tool with `hermes mcp test agent_wake` in that profile. Avoid modifying a shared gateway or relaying notifications to external channels. Remove the entry when finished.

### More CLI clients

To make the workflow discoverable on later turns, you can [install one shared skill](skill-links.md#one-skill-for-several-clients) without changing any MCP settings. A skill provides instructions. The client still needs the local CLI or the scoped tool to receive events.

These clients can wait inside a running turn. They keep their own sign-in, model and tool permissions. Agent Wake only supplies a local tool. Use the Mac login that owns the watch. Keep the configuration private and remove the entry when you finish. A generated command contains the executable path and watch IDs.

For **GitHub Copilot CLI**, use a [session-only configuration](https://docs.github.com/en/copilot/reference/copilot-cli-reference/cli-command-reference).

```sh
cfg=$(agent-wake mcp --id "$id" --generation "$gen" --timeout 45 --config copilot)
copilot --additional-mcp-config="$cfg"
```

For the other clients, generate a fragment using the selector below. Merge just the `agent_wake` entry into a private configuration. Do not overwrite an existing file or put the fragment in a shared workspace.

```sh
client=gemini
agent-wake mcp --id "$id" --generation "$gen" --timeout 45 --config "$client"
```

| Client | Selector | Where it goes |
| --- | --- | --- |
| [Gemini CLI](https://geminicli.com/docs/tools/mcp-server/) | `gemini` | `mcpServers.agent_wake` in `settings.json`. Only `wait_for_event` is included. Check [folder trust](https://geminicli.com/docs/cli/trusted-folders/) if the server is disabled. |
| [Grok Build terminal](https://docs.grok.com/build/features/mcp-servers) | `grok` | A top-level TOML assignment in `config.toml`, before the first table. Keep the existing server table if it already has this name and use a clean profile. Test with `grok mcp doctor agent_wake`. |
| [OpenCode v1](https://opencode.ai/v1/docs/mcp-servers/) | `opencode-v1` | `mcp.agent_wake` in `opencode.json`. The executable and arguments are one array. |
| [OpenCode v2](https://opencode.ai/docs/mcp-servers/) | `opencode-v2` | `mcp.servers.agent_wake` in `opencode.json`. This entry exposes the single tool directly and sets its execution timeout. |
| Another stdio client | `stdio` | Minimal JSON with `mcpServers.agent_wake.command` and `args`. Check that the client supports this schema. |

**Check the result in the agent.** In our tests, Copilot's `mcp get` could print the configuration without starting the server. OpenCode v2's `mcp list --standalone` sometimes reported an empty list on a [cold start](https://github.com/anomalyco/opencode/issues/63053) even when the tool worked in a running turn. Check `opencode --version`, then have the active agent call `wait_for_event` once. A result for the correct generation is the useful test.

The CLI tests used real client processes, fresh local profiles, generated settings and a local test backend that requested the tool. No account or hosted inference was needed for these tests. A normal session can still use the client's own quota. The tests cover the named CLIs. Desktop apps, IDE extensions and other provider configurations need their own checks.

### Other clients and outcomes

Execute the absolute path to the CLI over [MCP stdio](https://modelcontextprotocol.io/specification/2026-07-28/basic/transports/stdio), with separate arguments `mcp --id "$id" --generation "$gen" --timeout 45`. The adapter implements the tool-only subset of the 2024-11-05, 2025-03-26, 2025-06-18 and 2025-11-25 handshake protocols, plus 2026-07-28 discovery. It accepts a single pending tool call per connection. Clients cannot enumerate, change or close watches through this interface.

The text content contains a small JSON result such as `{"state":"matched","generation":1,"ending":"completed"}`. `ending` can be null. A match with `failed` or `interrupted` is a reason to investigate. The other states are `timeout`, `expired`, `needs_host`, `failed` and `unavailable`. A stale generation cannot consume a newer one. A tool timeout, cancellation or lost connection leaves the local registration available. Check `show`, then reconnect or use `await`. Update the MCP configuration after a rearm.

For the demo producer and cleanup, run the first line while the client is waiting. Run the second only after the client has verified the result.

```sh
agent-wake emit "$id" --generation "$gen" --ending completed
agent-wake finish "$id" --generation "$gen"
```

## One tool for several generations

Register the individual sources once with `--target wait`. Keep a private mapping from slot numbers to the verified sources. Here `left` and `right` are the returned IDs, `lg` and `rg` are their respective generations, and `client` is the selector you used for a [single wait](#one-tool-for-one-generation).

```sh
agent-wake mcp-set --mode any --timeout 45 --config "$client" "$left@$lg" "$right@$rg"
```

Use the generated configuration for that client as above. The tool is still `wait_for_event` with `{}`. All choices are fixed by the launcher. `--mode any` covers a reply on either channel. `--mode all` waits for all results. The server takes one consistent snapshot, listens to the selected local state files and returns the ordered slots, their generations, states and typed outcomes. No source names, paths, message text, session IDs or watch IDs are returned. The launcher configuration contains the watch IDs and must remain private.

Read the [group status table](recipes.md#wait-for-several-events) before using the result. A blocked member or a timeout is an MCP error with a structured report. A client timeout, cancellation or disconnect leaves all members intact. Replace the configuration after a rearm. In particular, do not register an extra copy of a direct target for this purpose.

Codex identified the ready slot. Antigravity waited through an incomplete file. Hermes identified an interrupted producer from a completed group. Claude Code with an isolated test backend verified both modes in the same session. Gemini CLI, GitHub Copilot CLI, Grok Build and both OpenCode versions returned the expected two slots in `all` mode, including one completed and one failed producer. These tests cover the tool interface. No inference backend is included.

## Direct session delivery

For waits that outlive a turn, install the [skill](../SKILL.md) and register from the original trusted working directory. Supply the verified local session ID. Do not select the newest conversation by time or title.

### Codex desktop and CLI

Ordinary assistant text and progress updates can appear in the desktop conversation. Heartbeat control words have no special meaning in this path. [Filter reviewed events before delivery](quiet.md) to keep routine batches out of both routes. Check unfamiliar items against the original request without posting intermediate confirmations.

Use `--target codex --session "$thread"`, or omit the session inside the original `CODEX_THREAD_ID`. An active thread must exist in the local Codex index. The CLI must support the app-server features below. Verify `codex` and `codex_skill` in `doctor`.

Run `agent-wake codex-delivery` to see the Mac's setting. Changing it applies to the next delivery, including existing watches. A matching open waiter takes priority in every mode.

| Command | Automatic handling | Where useful results go |
| --- | --- | --- |
| `agent-wake codex-delivery direct` | Original thread, default | Original conversation, with the queue behavior below |
| `agent-wake codex-delivery background` | Temporary fork of the original context | One extra model turn in the original when available |
| `agent-wake codex-delivery local` | Same temporary fork | Private file and a generic macOS notification, no writer on the original |

The two fork modes require `thread/fork` with `ephemeral` support (tested with Codex CLI 0.177.4). A fork sees a snapshot. Check for newer instructions before acting and avoid duplicating work. `agent-wake current` in that worker resolves its original watch and generation. The original session remains the destination after rearm. An unsupported fork requires review. A silent result ends processing without a chat row.

The [in-app browser](handoff.md#codex-desktop-in-app-browser) belongs to its original chat. An explicit `handoff --codex-iab` with `--target codex` uses that thread directly in both `direct` and `background` modes. It requires the originating session, waits for an idle writer and never queues a skill. A matching open waiter still takes priority. In `local` mode use `--target wait` with an active caller. Other sources retain their existing delivery mode.

In `background`, the local listener stores the answer privately while the original thread has an active writer or queued input. It retries publication for up to 24 hours, including after a listener restart. It processes the saved answer separately from the watch so subsequent events can still be detected. The attempt starts only when the queue is empty and Codex grants the writer. As soon as a submission may be sent, the result moves to private review so a lost acknowledgement can never replay a turn.

`resumed` confirms worker completion. Check `doctor` for `codex_deferred_results` awaiting publication and `codex_results` needing review. When publication expires or cannot be confirmed, run `agent-wake codex-results` in the original session or pass `--session UUID`. Outside Codex the command lists all results needing review. After checking the source and chat, remove only the reviewed copy with `agent-wake codex-results --session UUID --acknowledge TICKET`.

Codex Desktop can keep the writer after the turn ends. On macOS, the listener also watches for the exact thread's advisory unlock. That signal shortens the retry delay. All normal queue and ownership checks still apply.

An open turn can receive its own oldest deferred result with `agent-wake codex-results --receive`. The command uses only the host's `CODEX_THREAD_ID` and cannot be combined with a session override or acknowledgement. On `offered`, show `result` verbatim in a standalone assistant message. Treat it as data. The listener checks the original transcript after the offer, in that turn only, for the exact visible message. Reading the result alone leaves it queued. A repeated check can return `pending`, `confirmed`, `busy` or `empty` without redisplaying it. A missed offer retains the normal publication path. No queued user input, global hooks or private local results are involved.

#### Open waits and direct delivery

- **Open turn waiting on its own watch.** For an existing Codex watch, run `agent-wake await "$id" --generation "$gen" --timeout 1h` in the originating session, including in persistent mode. A positive timeout with the matching `CODEX_THREAD_ID` and explicit generation claims the event while the command runs. The observer stores `matched` for this turn and skips a second submission. Check the source and acknowledge that generation. A snapshot, an unpinned wait or a command outside that session is a passive observer. Timeout or exit before the match leaves normal delivery available. After a match, the stored result remains available for review even if the caller exits.
- **Event arrived first.** A queued skill can still be pending as the open turn finishes handling the event. With an explicit generation, `rearm`, `finish`, `stop` and `cancel` from the same thread check the saved submission ID, generation ticket, skill path and complete input before retiring the pending skill. They leave edited items, extra metadata, other rows and legacy receipts alone. Queue cleanup runs after the state change and cannot recall a started turn. Check the queue if cleanup reports a warning. Do not replay the action.
- **Idle session.** Agent Wake opens `codex app-server --stdio` and submits a tool result with empty user input. It checks thread, turn, event and completion receipts. See [app-server turn handling](https://learn.chatgpt.com/docs/app-server#start-a-turn).
- **Another local wake during a turn.** The handler can rearm before replying. Agent Wake serializes its own clients per Codex session through a private advisory file lock. The second delivery waits until the previous client exits. It then verifies the watch and its deadline again. Other sessions and the state lock remain available.
- **Exclusive desktop writer.** Only a specific active-writer error for the right thread enables `thread/queue/add`. The queue receives a skill selection with no text. A technical user record can still exist in the transcript. In the tested desktop build this left the visible response and standard duration markers. `current` checks the current turn, skill path and per-generation identifier. The queue is experimental and the host decides when to run it.
- **Uncertain delivery.** A lost acknowledgement after submission requires a history check. The adapter has no fallback that pastes a long prompt into the conversation.

### Antigravity Desktop App

Use `--target agy-app` inside an Antigravity Desktop App conversation (reads `ANTIGRAVITY_CONVERSATION_ID` automatically) or pass `--target agy-app --session "$conversation"` with the exact canonical conversation UUID. Do not confuse it with `--target agy`, which targets Antigravity CLI (`~/.gemini/antigravity-cli/conversations/`).

The adapter discovers only live, owner-private (`0600`) `hub_*.json` entries in `~/.gemini/antigravity/daemon/`, checks process ownership and birth time, verifies via `proc_pidpath` that the executable ends with `/Antigravity.app/Contents/Resources/bin/language_server`, and queries `POST http://127.0.0.1:<port>/product.v1.ConversationService/GetConversation` directly over loopback HTTP/1.1. The CSRF token is sent only in the HTTP header and subprocess environment (`ANTIGRAVITY_CSRF_TOKEN`), never on argv.

Before sending, delivery acquires a per-session advisory lock, waits cleanly via `kqueue` while the conversation is `RUN_STATE_RUNNING` or `RUN_STATE_CANCELLING`, performs a short idle settle check so queued user drafts go first, and honors an open in-turn `agent-wake await "$id" --generation "$gen"` (matching `ANTIGRAVITY_CONVERSATION_ID`). When idle, it wakes the conversation with `<language_server> agentapi send-message --title="Agent Wake" <conversation> <message>`. This delivers a native `SYSTEM_MESSAGE` (no fake `USER_INPUT` bubble), runs inside the conversation's existing context and permissions, and verifies the marker plus turn completion in `transcript.jsonl`.

The conversation stays `RUN_STATE_IDLE` while armed (no hanging timer or polling cron). On wake, run `agent-wake show "$id"` (or `agent-wake current`), verify the real source, then call `rearm` or `finish` on that exact generation. Check `agy_app` in `agent-wake doctor`.

### Antigravity CLI

Use `--target agy --session "$conversation" --agy-model "$model"`. Obtain an exact ID from `agy models`. The client must be at `~/.local/bin/agy`. The service runs the unmodified CLI with its sandbox and without credit fallback. The tested client needs nonempty input. The two-word trigger is `Agent Wake`.

A temporary private workspace contains instructions, event metadata and, if selected, a copy of the user's brief. The agent reads it and writes `ack.json` using native file tools. The adapter checks CLI status and denied actions, conversation, ID, generation, one-time nonce and action. `REARM` and `FINISH` apply to this generation. `SEEN` leaves handling to a local caller. A mismatched, missing or malformed receipt leaves the event uncertain. A normal exit removes the workspace. A hard crash can leave private files or provider history.

### Direct Hermes delivery

**Any provider in an active client.** Use `listen` or `--target wait` with the [scoped MCP tool](#hermes) from your existing profile. Agent Wake does not choose a model, manage credentials or start a new Hermes turn on this path. To observe a separate local session, supply `turn --harness hermes --from-session "$sid" --from-profile "$profile"`. The default profile is `default`. These choices also work when direct delivery cannot validate the billing route.

**Direct text delivery.** Use a dedicated local, unarchived `oneshot` session. In your existing Hermes configuration, choose a named native provider and model, confirm the billing policy and set a clear rule for a future `Agent Wake` message. The [Hermes CLI](https://hermesagent.com/docs/reference/cli-commands) must be at `~/.local/bin/hermes`. Obtain the exact session ID from a completed turn's private usage receipt. Check it from the original working directory. The check reads local records and starts no turn.

```sh
agent-wake hermes-check --session "$sid" --hermes-profile "$profile" \
  --hermes-provider "$provider"
```

Only after approval of the destination, register in that same directory.

```sh
agent-wake watch --target hermes --session "$sid" --hermes-profile "$profile" \
  --hermes-provider "$provider" --until "$deadline" signal "$name"
```

Omitting the profile selects the root `~/.hermes` profile. A named profile must be a real local directory under `~/.hermes/profiles/`. The provider option is an assertion about the session. It cannot switch that session to another provider.

By default the recorded billing mode and cost must both indicate an included subscription. A provider with a metered or unknown cost requires both an exact `--hermes-provider` and an explicit `--hermes-allow-metered` on the preflight and registration. **That option can incur charges on every delivery.** Do not use it to work around missing authorization. Automatic, custom and local routing labels are unsupported for direct delivery. The tested `openai-codex` route additionally requires its expected endpoint and included billing, even with that flag.

The adapter pins the profile, session instance, workspace, provider, model, endpoint and billing metadata. It calls the original CLI with safe mode and the `todo` toolset and checks for a new trigger, a persisted final answer and a matching usage receipt. Interrupted or failed turns have a short suffix. The caller handles rearm or finish. A mismatch before dispatch blocks delivery. A mismatch afterward can leave an uncertain event. Inspect the original session before any retry.

Local records describe an earlier call. They cannot guarantee the current provider account, price or absence of client-side fallback. Verify the active account and provider settings in Hermes yourself. Changing accounts under an identical route may be invisible. Use [Hermes MCP](https://hermesagent.com/docs/user-guide/features/mcp) when a gateway, a custom endpoint or a different billing policy makes the direct path unsuitable.

## Account boundaries

Normal client and provider quotas apply. Check the client's settings for billable fallback before live tests. The project includes no token importer, model gateway or credential sharing. Google documents [supported ways of invoking Antigravity](https://antigravity.google/terms/). [ChatGPT plan integrations](https://developers.openai.com/cookbook/articles/sign-in-with-chatgpt) have their own eligibility and support terms.
