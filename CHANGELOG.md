# Change log

## Unreleased

- Let `agent-wake recover` reattach `retrying` watches (such as `host source` observers stuck in backoff) while preserving cursors and generations. Transiently reconnecting pinned counters remain untouched during blanket recovery unless named explicitly by ID.

- Add native Antigravity Desktop App delivery (`--target agy-app`). Discovers the verified local `language_server` hub (`hub_*.json` + `proc_pidpath`), queries `ConversationService/GetConversation` over loopback HTTP/1.1, waits cleanly while a turn or queued draft is active, wakes idle conversations via `agentapi send-message` as a native `SYSTEM_MESSAGE` (no fake user prompt, no hanging timer), supports `ANTIGRAVITY_CONVERSATION_ID` auto-detection, `agent-wake current`, foreground `await`, `agy_app` in `doctor`, and dashboard review thresholds.

- Observe Beeper `mx_poll_responses` alongside `mx_room_messages` on ordinary `beeper` watches (including vote edits, sender/room/deletion filters, and deduplication). `--per-message` and `--stop-after` message-counting watches keep message-only cursors.

- Wait for launchd to release the listener label before replacing or restoring the service during upgrades.

- Retry background Codex results on writer release even when it happens after turn completion. Let an open turn receive its own deferred result and verify the actual assistant message before clearing it.

- Add an optional sign-in origin to web inbox counters. Wake once when sign-in is required and again when the pinned inbox returns, including at the same unread count. Report a lost browser separately after a restart. Show each state in the dashboard.

- Preserve active waits and pending deliveries when the installer cannot read either queue.

- Keep `doctor --wait` waiting for listener recovery and active watches still starting, retrying or respawning a dead reader even when unrelated pre-existing `needs_host` watches exist (while stopping immediately once recovery settles), adopt running-listener worker ownership for newly degraded `needs_host` watches (including 4-failure observer degradation), install graceful `SIGTERM`/`SIGINT` cancellation across `host-events`, pre-submission Codex RPCs (`Rpc::open`/`queue_empty`/`resume`/`fork`), `Hermes`/`Agy` pre-spawn setup, `bridge::Peer::start`, and AX startup waits, clear exiting `host-events` reader birth tokens on stop deferral (in a drop guard that runs even on early error) so a live listener never re-dispatches to a dying PID during `Drop for Lease`, release listener leases before shutdown drain, stop spawning new readers mid-shutdown, and retry `EINTR` in `Events::register`.

- Preserve same-tick Codex turn completions during rollout rotation, retry transient `state_5.sqlite` errors cleanly across direct and background delivery without false `needs_host` or `uncertain` states, defer pre-spawn `Hermes`/`Agy` setup errors and `SIGTERM`-interrupted Codex `prepare`/`fork`/outbox RPCs cleanly without stealing the thread writer or starting new dispatches during shutdown, make non-idle-only Codex writer locks nonblocking so `SIGTERM`, deadlines and turn budgets are honored promptly, close the `Rpc::drop` exit-registration race while surviving `EINTR`, preserve confirmed `listen` matches at and after deadline-boundary wakeups, handle `EINTR` in MCP stdin, long-line journal reads, advisory `flock` calls and Mail Reader accept loops, guard short `proc_pidinfo` reads and treat `EPERM` PID reuse as departed in process watches, and mirror Codex `matched` review thresholds in the macOS dashboard.

- Wake deferred Codex outbox publication and idle-only delivery immediately when an occupied thread finishes or aborts a turn (with immediate recovery after rollout rotation), check the Codex queue before calling `thread/resume` in idle-only mode, enforce turn deadlines before writing to the RPC pipe, defer unsent idle-only waits cleanly on `SIGTERM`, handle explicit null JSON-RPC fields and `EINTR`, serialize original-thread writers across background publication and direct delivery, and harden `doctor` PID checks, lease lookups, upgrade lock gates, long transcript reads, page draining and advisory lock cleanup.

- Keep Codex background results eligible for delivery after a long active turn or a listener restart, without adding anything to the conversation queue. Preserve uncertain submissions for private review.

- Add `handoff --codex-iab` to resume after a human step in the original Codex Desktop browser tab. Verify one exact starting origin, retain the tab through navigation and return directly to the originating thread when free. Preserve local-only delivery and existing browser watches.

- Let Codex handle automatic events in a temporary fork while the original conversation stays writable. Prefer an existing matching waiter, including in persistent mode. Choose a final reply when the chat is free or a private local result with no writer on the original. Neither option queues a skill.

- Add an opt-in Codex delivery mode that retains an event while the thread is busy and never submits a queued skill. An active waiter in the original session can still receive the event.

- Let the original Codex session review and replace a closed browser tab on one blocked web counter without replacing the watch or absorbing new arrivals. Ordinary recovery keeps its original tab binding.

- Deliver a Codex event directly to an open turn waiting on the same watch and generation. When the event arrives first, a same-session acknowledgement can retire the exact pending skill. Preserve user input and other sessions.

- Allow a foreground Beeper request check to return as soon as the occupied Codex session queues a reply for a selected chat. The optional `--yield-to-reply ID@GEN` uses existing watches and reports simultaneous requests separately.

## 1.9.0

### First run and dashboard

- Try a real export event in a disposable folder with `sh packaging/first-wake.sh`. Use `--for 30m` to set a fixed lifetime from registration and short units such as `--timeout 15m` on foreground waits.
- Add a small optional macOS dashboard with active watches, a review queue, bounded local history and an opt-in menu bar icon. Keep names hidden initially. A confirmed stop preserves a newer cycle or a result that arrived during confirmation.
- Localize the dashboard, file picker controls, menus and confirmations in 11 languages and regional variants. Pick a language per app in macOS. Verify the signed language tables on installation, upgrade and removal.
- Wait for one new download or export from the dashboard with ⌘N. Add optional direct-parent exit detection to `listen` so a temporary wait can stop when its caller exits.
- Let a person request a one-time recheck from the dashboard or CLI when there is no reliable automatic return event. A manual check-in cannot mark a browser watch as complete.
- Add `listen` for a single foreground wait without installing a listener. Support one-time checks, cancellation with client cleanup and `arrival` for new stable files when a producer chooses the final name. Accept shell status via `emit --exit-code`.
- Wait for a public marker in new complete lines of an append-only log. Keep directory access off the dashboard’s main thread and allow a menu-only launch without creating a window.

### Chat, email and web counters

- Read a direct WhatsApp for Mac chat using metadata, including late row updates. Add `window-badge` for a visible native counter and `app-alert` for app-wide macOS hints. Document Telegram Lite, Instagram web, Outlook and Exchange separately from Beeper.
- Add `beeper-requests` for a single account's synced message requests, including new chats. Inspect local queue IDs without registering a watch, or observe new arrivals with the existing delivery and rearm workflow. Only requests exposed by the bridge are visible.
- Let `rearm --reviewed-count` use the count verified after reading a web inbox. A new arrival that restores the old total before the reader starts can now trigger the next generation.
- Add `web-badge` and `web-badge-check` for an increasing counter on a pinned browser page. Confirm changes using local Accessibility events, retain the last stable count across pauses and expose paused counters in `doctor`.
- Add an opt-in empty-link rule for web inboxes. Test the zero-to-one transition in Safari and fix temporary window identification on hosts returning live window specifiers.
- Let a web counter report one loss of expected title motion. Keep the last confirmed count and flag the gap separately from an increase.
- Flag frozen web counters for review in the dashboard and health report. A stalled counter cannot satisfy a wait set or a scoped MCP call.
- Document private, single-use file signals for workflows on another device. Test the local reader with synthetic cloud folder layouts.

### Agents and skills

- Observe a local Grok Build or OpenCode turn. Generate session-specific completion hooks for Gemini CLI and GitHub Copilot CLI. Bound a sequence of turns or generation-specific signals with `--stop-after`.
- Generate scoped MCP settings for Gemini CLI, GitHub Copilot CLI, Grok Build and both OpenCode configuration formats. Use `--config stdio` for a minimal `mcpServers` fragment. Single waits and groups use the same selectors.
- Install one shared skill with `sh packaging/skill.sh agents install`. Preview shared guidance independently of Codex and opt into native Gemini, Copilot, Grok or OpenCode folders with `--include`.
- Offer an explicit `packaging/skill.sh CLIENT upgrade` for unmodified earlier core skills. Preserve edited personal instructions, independently managed files and links.
- Support explicit Antigravity quota samples and a foreground producer triggered by completed turns. Separate listener readiness from the full delivery verdict in `doctor`.
- Verify the profile, provider, model, workspace and billing evidence for a dedicated Hermes session. Keep current-turn waits independent of provider. Update reviewed skill guidance for chat, Mail, downloads and long jobs.

### Reliability and upgrades

- Include a Rust time limit helper for Macs without a usable system command or Homebrew coreutils. Check its integrity on use, test migration and restore it on failed upgrades.
- Preserve the actual exit status when a very short command finishes during registration with the bundled time limit helper.
- Run host readers from the private state directory so a live upgrade can release the installation folder. Keep the original workspace for delivery.
- Preserve blocked readers during a live upgrade while transferring their deadline ownership to the new listener.

## 1.8.0

First standalone public source release. See the [technical disclosure](docs/technical-disclosure.md) for the design, limitations and reproduction steps. Commercial use is allowed under the [Agent Wake License 1.0](LICENSE).

- Support macOS systems that lack the native timeout command through a fixed Homebrew coreutils installation. Check the same executable for isolated clients and installation scripts.
- Compare signing requirements before replacing a Mail Reader and check access after a compatible upgrade. A changed identity needs an explicit `replace-for-consent` and owner verification. Support moving an active watch from an older reader to a Mail-authorized host.
- Keep known routine events out of normal client turns. Add previewable, watch-specific Mail rules and a generation-checked routine signal. Preserve a bounded technical record and forward unfamiliar messages in mixed batches. Expose older readers that cannot filter.
- Resume after a manual browser step with `handoff` on macOS. Pin the browser instance, original tab or document, exact return origin and a specific public control. Support a previously disabled button, a known starting origin and an optional waiting landmark.
- Check the initial state without registration with `handoff-check`. Recheck before direct delivery and before consuming a local result with `await --finish`. Use `handoff-verify` for a fresh read after queueing. Decline to pick a new tab after a crash, sign-out or reboot.
- Keep the default observer event driven. Limit every handoff to one generation and at most one day. Offer explicit local reconciliation for browsers with incomplete notifications.
- Add the `handoff` skill route for explicit manual returns and opt-in Safari tests with an isolated local Codex conversation. Preserve ordinary authentication flows.

## 1.7.1

- Recognize an explicit wait for another agent to finish a turn and a subagent to finish a run. A reference to an agent alone is insufficient.
- Cover more English and Italian descriptions of identity checks, replies and CI runs. Keep login prompts, examples, scheduled reports and explicit opt-outs outside the proposed changes.
- Test the new phrases through planning, application, reapplication and removal in an isolated home directory.

## 1.7.0

- Added an optional local skill plan for Codex, Antigravity, Claude Code and Hermes. Inspect a table or the exact Markdown before selecting any edits.
- Added eight kinds of event guidance, including case decisions, message replies, long-running jobs and file delivery. The plan distinguishes user-authored instructions, shared aliases, protected files and weaker suggestions.
- Added scoped application, verification and removal. A changed block prevents a batch write. The editor checks file identity, preserves unrelated edits and attempts rollback on failure. Single-skill installation remains available.
- Added disposable installation tests for four clients and a simulated Mail review with immediate, unrelated and delayed notifications. The notification prompts an independent check of the actual decision.

## 1.6.0

- Stop one watch with a generation check and an explicit `stopped` or `absent` receipt. Keep the existing `finish` and `cancel` commands.
- Set `--stop-after 1` for a single event or bound a Beeper or Mail counter to N distinct messages. Discard excess references from a burst. After the last delivery even an accidental rearm cannot start another listener.
- Wait for a stable download with an optional trusted SHA-256 digest. The dedicated reader checks the file identity during the read and ignores mismatches until the file changes.
- Let a single local consumer use `await --finish` to close a matched generation. Keep failed or interrupted outcomes available for review. Ordinary waits and MCP remain read-only.
- Use the standard launchd process class for user-requested work. Exercise a closed download across file replacement and a real disposable service restart.

## 1.5.1

- Preserve the next Codex event when a handler rearms before its own turn ends. A new local observer waits for the previous Agent Wake client to exit before opening the same thread. Separate sessions can progress independently.
- Recheck the watch and deadline after waiting. Keep the existing skill-only queue for a thread owned by the desktop app. Never retry a submission automatically after an uncertain result.
- Add a regression test with the real Codex CLI and a loopback model. It holds the first turn open, rearms and emits the second generation, then checks the exact two tool results and completion.

## 1.5.0

- Wait for a reply on any of several channels, or for all required results, with `await-set` and `mcp-set`. One call observes 2 to 64 existing local watch generations. Named sources remain private.
- Report all ready slots in argument order, with independent typed outcomes. Report a blocked member even if another member matched. Timeouts and disconnected clients leave all watches intact.
- Generate configurations for the four supported MCP clients. Keep the existing single-watch response format and storage layout.
- Add a [local demo](docs/recipes.md#wait-for-several-events), an at-capacity test and concurrent checks for stale, removed and rearmed members in both MCP handshakes.
- Check the exact file list, executable bits and Git object hashes in a local source release. Generate a separate CycloneDX dependency inventory without build paths or author details.
- Exercise real queue activation and recovery on macOS with an opt-in temporary launchd job. The test leaves the installed listener in place.

## 1.4.0

- Wait for a stable download, a process instance exiting, a producer-reported outcome, an agent's final turn or a Codex usage threshold.
- Use one generation per distinct message with `--per-message`. A saved burst can be drained without discarding the watch ID or rewinding the source cursor.
- Expose one read-only `wait_for_event` tool over stdio. Generate temporary configurations for Codex, Claude Code, Antigravity and Hermes. Cancellation and client timeouts leave local state available.
- Resume a dedicated Hermes text session. Deliver Antigravity CLI events with a short visible trigger and a private receipt file. Reject incomplete or denied deliveries.
- Track late Gmail labels, preserve unresolved row references and support existing Mail Readers for physical folders. Check the optional helper's label support after upgrading.
- Replace incidental client script discovery with explicit private pins. Install or check one skill copy at a time. Review existing local integrations before updating.
- Observe each watch's own state changes, group durable result commits and wake on delivery completion. A busy session can retain its matched event until a slot opens. Add bounded burst and restart checks.
- Bundle SQLite through the locked Rust dependencies. See [operations](docs/operations.md) for upgrade and recovery instructions.

## 1.3.0

Codex delivery can use a tool result or a skill-only desktop queue entry. The current-turn check ties the queued entry to the expected watch and generation. See [Codex delivery](docs/clients.md#codex-desktop-and-cli) for version-sensitive behavior.

## 1.2.0

Added login recovery, process identity checks, live upgrades, a separately permissioned Mail Reader and a manual reboot test. Interrupted client deliveries require reconciliation.

## 1.1.0

Improved local wake latency and added release verification for installation and recovery.

## 1.0.0

Initial macOS listener and CLI for one-shot local waits.
