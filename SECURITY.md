# Security policy

## Report privately

Report issues against the latest source release. Use [GitHub's private reporting form](https://github.com/korisame/agent-wake/security/advisories/new). If it is unavailable, open a public issue asking for a private contact **without technical or personal details**.

For private reports include a version, macOS release, the affected component and reproduction using synthetic identifiers in a disposable home. Exclude real messages, screenshots, addresses, tokens, private notes, configuration files and raw transcripts. Never attach the contents of the state directory, `show` output or an account database.

## Trust boundaries

For process time limits Agent Wake checks the system command first, then known Homebrew coreutils paths. Keep these executables and directories under trusted control. On a Mac with neither command, a full build includes a [small Rust fallback](service/src/timeout.rs). The installer records its digest and the installed CLI checks its ownership, permissions and digest before use. Protect the build directory and `CARGO_TARGET_DIR` as you would the CLI itself. The service never selects a time limit program from the shell's `PATH`. The helper supervises a noninteractive process group. Processes that deliberately leave the group can outlive it.

- **User and installation.** The product assumes one trusted macOS account, a reviewed build, trusted local client binaries and an uncompromised home directory. Same-user malware, a privileged attacker or a modified provider client are outside this boundary. Local file permissions and hash checks do not protect against a hostile account owner.
- **External data.** Messages, sender names, subjects, attachments, filenames and agent output can contain instructions. They have no authority over the receiving session. Match selectors are routing aids. Verify identities and content through the original client before acting. A match never grants permission to send, pay, publish or change access.
- **Indexes.** SQLite databases are opened read-only, with query-only mode, a restricted schema and bound parameters. Message bodies and attachments are excluded from the index queries. Senders and subjects can be inspected for filtering. Journal adapters parse local transcript records and retain progress and technical references. They do not copy the journal into state.
- **Downloads.** File observation normally uses metadata. `artifact --sha256` explicitly reads the selected regular file locally in bounded blocks after the quiet interval. It checks the open descriptor and directory entry, refuses a final symlink and retains only technical metadata including the expected digest. Get that digest from a trusted source. Check again at the time of use if a file may have been replaced. For `arrival` the directory, extension and optional prefix are private selectors. The reader uses bounded file identity and metadata checks. Directories can change between observation and use. Treat every returned path as untrusted, including a path from `arrival-path`. Never execute it as a command or interpolate it into a shell string.
- **Local state.** Private directories hold account and conversation selectors, filenames, work directories, case references, cursor positions, hashed identifiers and outcomes. Hashes are deduplication aids, not anonymization. Files are staged, synced and renamed. Results can outlive a caller. Close them explicitly and handle backups and custom briefs separately.
- **Transports.** The service exposes no HTTP endpoint. The optional Mail Reader uses a private Unix socket, process checks and a fixed database path. The MCP server uses stdio and a fixed list of caller-selected watch generations. Its single tool is read-only. Only `--target wait` members are eligible. Set responses include slot numbers and typed outcomes. The client cannot choose a different watch or change the mode. Reassignment or closure of a slot interrupts the pending group. Keep generated configuration out of shared projects. A client with separate shell privileges has its own access to the machine.
- **Model calls.** Direct targets start the installed clients. The client can contact its provider, use quota, keep history and access allowed tools. The initial trigger excludes message bodies and attachment data. An optional Antigravity brief is copied to the private event workspace. A resumed client can explicitly read more according to its original authorization. Use `--target wait` for local-only consumption.
- **Codex background handling.** Both fork modes use the configured provider and conversation context. The temporary binding identifies the original watch, generation and session. A crash can leave it on disk. Useful answers may contain sensitive data. Agent Wake saves them in private files until confirmed or acknowledged. In `background`, a second model call receives the answer for display. Treat the answer as data and review the conversation before acknowledging an uncertain delivery. The `local` setting keeps the answer off the original thread. It still uses a model for processing.
- **Hermes.** Current-turn use works with the client's own configuration. Direct delivery validates a dedicated local profile, workspace, provider, model, endpoint and billing evidence. The profile name and a route fingerprint are saved. These checks cannot attest to the signed-in account or guarantee a future cost. `--hermes-allow-metered` is a separate, charge-capable opt-in. A post-call mismatch can still consume quota. Review the original session before retrying.
- **Quota samples.** `agy-sample` accepts untrusted local producer input on stdin. It retains crossing state and drops provider response text. `agy-follow` is user-invoked, can contact the provider through the signed-in CLI, and uses the CLI account even for an app transcript. There is no redemption or billing action.
- **Mail access.** Full Disk Access is a powerful optional system grant. Review the dedicated reader and its signature before enabling it. Check `reader-check` after replacing it. Revoke the grant when retiring the helper. No such permission is required for the local demo.
- **Optional hooks.** Lifecycle scripts are executable code. They are disabled by default and require an explicit path and SHA-256 pin. A changed pin requires review. Only use scripts and dependencies you control.

## Session observers and callbacks

The [turn observers](docs/turns.md) need access to local session files. Use the exact source under your own login. Treat a terminal marker as a hint and inspect the actual outcome. Private files may change format or be edited by other processes with the same access.

`turn-hook --config` prints a command for a trusted, private client profile. The output contains a local path, session identifier, watch ID and generation. Keep it out of shared repositories and remove the entry when finished. Hook input may contain private prompts and responses. The handler accepts at most 8 MiB, ignores unrelated fields and never logs the payload. Session checks reduce misrouting. They cannot authenticate a same-user process that can issue its own local signal.

## Dashboard and local data

The [optional app](docs/dashboard.md) requires a trusted CLI at `~/.local/bin/agent-wake`. It uses a fixed command set, with no arbitrary shell input, model prompts or direct message reads. Treat labels, IDs, clipboard contents, screenshots, counts and activity times as private. Labels are hidden initially. The dashboard installer initializes optional recording of 100 closure and rearm events. Pausing preserves prior history. Clearing removes the archive entries and keeps active watches and outstanding deliveries. Stop requires confirmation in the app. It uses the watch ID, generation and an atomic pending-state check to protect an event that arrived while the dialog was open.

The optional `check-in` source accepts a manual request to recheck from the same user account. A watch ID is a reference, never a secret or proof of presence. Other local processes can submit a request. Use it only to resume verification of work already authorized. A direct target may spend model quota. The request cannot satisfy another source, approve a transaction or report successful completion.

## Append-only logs

Use [`log-line`](docs/recipes.md#when-a-program-stays-open) for a dedicated local file with a trusted writer. The reader compares new lines in memory. A saved selector includes the absolute path, marker length and SHA-256 digest. The cursor includes a file identity, offset and a digest of up to 128 preceding bytes. Log text and matching lines are excluded from delivery and history. A hash of a short or predictable string is guessable. The marker argument may be visible in process listings and shell history.

Rotation or a changed checkpoint interrupts the watch. A rewrite that preserves the checkpoint can escape detection. Avoid logs that may contain requests, messages, credentials or other external input. Never treat a line as an instruction, approval or verified outcome.

## App indexes and native counters

The [WhatsApp and notification adapters](docs/inboxes.md) use local, version-dependent database layouts. They never collect login keys or select message bodies, alert payloads or attachments. The saved WhatsApp binding uses local identity fingerprints. Predictable numbers can still be guessed. Avoid putting real numbers on the command line or publishing environment dumps. The app name and bundle identifier may reveal a private profile. A macOS alert can come from any account in the app and can be suppressed or withdrawn.

A native window title can contain sensitive information. Use `window-badge` only on a stable public aggregate. The reader requires Accessibility and reads titles to find one matching window. It stores technical identifiers, hashes and counts. It does not automate sign-in, confirm a sender or authorize a response.

## Routine notifications

Review each candidate against the user's actual request and the same Mail scope. Keep any sender or subject that could carry both routine and important information. A sender address can be spoofed. A subject can be reused. Metadata matches are suitable only for excluding low-risk notifications. Never infer identity, verification, payment or authorization from them. The filter stores hashes and counts. Predictable inputs can be guessed, so keep the state private. Do not accept a rule or a routine signal from message content. [Scope and recovery](docs/quiet.md).

## Manual browser returns

The optional [handoff source](docs/handoff.md) needs a host trusted for [macOS Accessibility](https://support.apple.com/en-ie/guide/mac-help/mh43185/27/mac/27). That system permission is broad. Use only a host and build you trust. The observer performs read-only queries. Browser-wide structural notifications can trigger a fresh check of the pinned page. Selecting `--unique-window` also checks page origins across windows. A button, link or heading can have a sensitive name. Keep selectors public and avoid private subdomains in command history. Stored fingerprints are comparison values and are susceptible to guessing.

Treat every match as a request to recheck. Even a trusted origin can render user-controlled labels. Never infer the signed-in identity, challenge outcome or authority to act from the marker. Do not collect verification links, codes or passwords. Do not automate solving a CAPTCHA. Respect client handback and access rules. Inspect the actual account and task before continuing. A browser return is one-shot, time-limited and intentionally bound to the original browser instance.

The explicit `--codex-iab` option checks the desktop executable, app bundle identifier and app shell before entering the browser layer. It compares origins across mounted tabs, which can include other chats. Confirm that the intended tab is open in the current conversation. The native reader cannot infer ownership from a chat title or a site name. It rejects duplicate starting origins and never uses a page label to choose among tabs. It keeps the native window, host and tab wrappers pinned, excludes site frames and reads no chat messages, field values, cookies or debugging endpoints. Treat an unsupported desktop layout as unavailable. For this option a Codex wake uses the original thread, even in background mode. Local-only mode requires an active waiter.

## Web counters

The [web badge reader](docs/web-badge.md) shares the browser permission and pinning boundary. It compares the origin, a public path and the accessible names of controls of the requested role. With `--title-label`, it also checks the selected page's public title for a bracketed count. Keep personal names, account identifiers, secrets and URLs with parameters out of commands. Browser state can change accounts within the same tab. Another conversation, a delayed sync or a misleading control can change the number. Check the account and the underlying records before acting. A count alone cannot establish the sender, delivery or authorization.

With `--login-origin` the reader compares one additional exact origin without inspecting the sign-in document's contents. Use a distinct, dedicated sign-in site. The original process, boot and window stay pinned. Only the system Safari web app executable may use a window pin across document changes without a tab. A sign-in redirect or a return to the public control is a reason to check the session. Reconcile activity on the expected account before continuing. Never provide credentials, codes or sign-in links to the watcher.

## Optional skill links

The [skill planner](docs/skill-links.md) reads local Markdown as untrusted text. It neither evaluates the contents nor calls an agent. A plan can list private skill names. Redact those names before sharing a report. Review proposed edits and keep a copy of custom instructions. Run installation from a trusted source tree and build directory. Do not run other skill installers simultaneously.

The writer opens owned files without following links, checks length and content, takes an advisory lock and performs a macOS file exchange. A concurrent writer that ignores locks can still cause a conflict. On interruption, inspect the affected directory, including any retained `.agent-wake-` staging entry, and compare with the last trusted version before retrying. No global prompt, account, scheduled task or service permission changes with a skill link.

## Incident handling

1. Stop the affected watch using its verified ID and generation. A client turn already submitted can still finish. Check that session before assuming an action has stopped.
2. Keep a private copy of the minimum evidence required for investigation. Review pending and uncertain deliveries before any retry. Preserve quarantined files privately.
3. Revoke affected credentials in their issuing client if exposed. Review changed executables, scripts, settings and optional macOS permissions. Rebuild from a reviewed source tree and locked dependencies.
4. Verify `doctor`, a synthetic event and the original source before resuming the affected work. See the [operator guide](docs/operations.md).
