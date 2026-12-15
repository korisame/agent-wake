# Operating Agent Wake

Run commands in `service/` unless noted otherwise. Use a standard Mac login, no `sudo`. This release targets macOS with a GUI launchd domain. Local verification used macOS 27.2 on Apple Silicon. The Intel build ran under Rosetta. macOS 26 is a CI target. Other operating systems require a different event backend.

## Install and check

`sh verify.sh` builds and checks the time limit helper along with the CLI. The installer prefers `/usr/bin/timeout` or a compatible `gtimeout` already installed in a standard Homebrew location. When neither is present, it installs `agent-wake-timeout` in the private Agent Wake state directory and records its SHA-256 digest. This small Rust executable starts only to bound a command, then exits. It adds no login item. After building, run `sh packaging/timeout.sh` to see the selected path.

```sh
xcode-select -p
rustc --version
cargo --version
sh verify.sh
sh packaging/timeout.sh
sh install.sh
export PATH="$HOME/.local/bin:$PATH"
agent-wake doctor --wait 45
agent-wake list --all
```

Rust 1.90 is the minimum tested compiler. Rust 1.98 is the release verification toolchain. The build uses a checked-in lockfile. `verify.sh` runs rustfmt, Clippy, release tests, local signing and installer checks. It builds the binaries but uses a temporary home and simulated registration for installation tests. It never submits a model turn. See [Contributing](../CONTRIBUTING.md) to work from a clean checkout.

The installer manages `~/.local/bin/agent-wake` and `~/Library/LaunchAgents/local.agent-wake.listener.plist`. It checks user ownership, writable ancestors and prior installation digests, and keeps private state in `~/Library/Application Support/Agent Wake`. Each Codex destination can leave an empty `codex-<digest>.lock` inside the private state directory. The kernel releases the lock on process exit. Leave the file in place so concurrent writers always use the same inode. The user LaunchAgent can be registered without a running process while idle. The process starts on pending work and exits when the queue and in-flight workers are empty.

A managed upgrade handles both the earlier two-file manifest and the optional helper. If you remove a selected external command, run the [upgrade procedure](#upgrade-and-remove) to install the bundled version. Keep the full release build together when using the CLI directly. For a failed integrity check, review the installation before making changes. Never put a substitute next to the CLI or edit a checksum to make it pass.

For optional client instructions, choose a client and run the matching helper. It checks the complete source package for the skill and preserves links, customizations and unrelated files.

```sh
sh packaging/skill.sh codex install
sh packaging/skill.sh codex check
```

| Client argument | Skill location |
| --- | --- |
| `agents` or `codex` | `~/.agents/skills/agent-wake/SKILL.md` (one shared copy) |
| `agy` | `~/.gemini/config/skills/agent-wake/SKILL.md` |
| `claude` | `~/.claude/skills/agent-wake/SKILL.md` |
| `hermes` | `~/.hermes/skills/agent-wake/SKILL.md` |

The [shared skill](skill-links.md#one-skill-for-several-clients) works with Gemini CLI, GitHub Copilot CLI, Grok Build, OpenCode and Codex. Uninstalling it affects all clients using that copy. Antigravity can discover a link but its sandbox may deny the linked file. Use a local copy. Installation does not enable models, change provider settings, create scheduled tasks, or grant access to data.

If other personal skills also wait for work, preview [skill links](skill-links.md) with `sh packaging/skill.sh codex plan --table`. The separate `install-linked` action opts in. Run `check-links` after a skill update. Before uninstalling the core, run `sh packaging/skill.sh codex unlink` to remove its intact managed links. Shared aliases can affect more than one client.

## Optional dashboard and foreground use

The [dashboard](dashboard.md) is a separate local application. From `service/` install it with `sh packaging/dashboard.sh install`. Quit it before an update. The window and optional status item can both be absent while the service handles registered watches. A one-time [foreground wait](recipes.md#wait-in-a-terminal) needs no installation and appears in neither the service nor the dashboard.

`agent-wake doctor --service-only --wait 30` checks registration, current login, configured hooks, quarantine and active reader health. In this mode `ok` follows `service_ready`, while `all_ok` preserves the full verdict and the report keeps earlier failure and unhandled counts. Use this only to check service readiness. Run the default `doctor` to review the whole operation. Neither command acknowledges a delivery.

## Data sources and consent

Keep Beeper Desktop or Apple Mail running and syncing for their respective watches. Their local databases must be owned by the current user, regular, unlinked files without group or public write access. The reader opens them read-only with bound selectors. If a database resets, a session is archived, an index layout changes or a folder points to another account, inspect the source before registering again.

The normal listener may need help for privacy-protected files. A separate observer inherits the authorized calling context for affected watches. A user-selected host can recover a watch with `agent-wake recover "$id"`. This conserves the generation and cursor. Do not broadly grant Full Disk Access to the shell or assistant to work around an inaccessible source.

For [WhatsApp, Telegram, Instagram and Outlook](inboxes.md), verify the precise local account and the narrowest available source. WhatsApp metadata, macOS alert metadata, native app counters, browser counters and drop folders use a reader in the original host. A counter can become temporarily unavailable and appear under `paused_web_badges` or `paused_window_badges`. Recheck the source before relying on it. Opening another app instance cannot restore an old window pin. The Antigravity usage producer runs separately in a foreground terminal. A saved watch does not restart the producer after logout.

### Optional Mail Reader

If the user wants Mail monitoring after login and the background process cannot read the index, a dedicated local reader is available. Register filters from a host that can already read the requested account.

```sh
sh packaging/reader.sh
agent-wake reader-check
```

If access is denied, the Mac owner can review the app, add `~/Applications/Agent Wake Mail Reader.app` in System Settings → Privacy & Security → Full Disk Access and enable its switch. This is a powerful permission. Confirm the result with `reader-check`. Skip this step if an authorized host is sufficient.

The helper reads the Mail V10 index. A private Unix socket checks process identities and the active registered reader before accepting a request. The helper sends technical references and cursor updates. It never runs a shell or a model. A label-only Gmail watch needs `label support: true` or an authorized host. An older reader can continue to serve physical folders. Replacing an ad hoc signed app can require renewed consent. Stop active helper use, verify code and signing identity and check access after a change.

For [reviewed routine notices](quiet.md), the dedicated reader also needs `routine support: true`. If the active reader predates this capability, `doctor` reports the number of `unfiltered` watches. Older readers forward all matches and leave the rules intact. To restore filtering, run from an authorized host or update the dedicated reader and confirm consent.

To upgrade a working reader, first install the matching CLI. With no active helper processes, run `sh packaging/reader.sh upgrade-checked`. It tests the old reader and compares the [designated requirements](https://developer.apple.com/documentation/technotes/tn3127-inside-code-signing-requirements) **before** swapping bundles. An unknown or changed identity stops the upgrade. After a compatible change it checks access and both capabilities. A failed test restores the previous files and probes again. Restoring files cannot restore a privacy grant.

When the build has a different identity, keep the existing reader until the owner can authorize the replacement. With the owner ready, run `sh packaging/reader.sh replace-for-consent`, review the app in System Settings and repeat `agent-wake reader-check`. This explicit command replaces the app even if permission will need to be granted again. It never changes the system permission. The plain install command refuses to overwrite a different build.

While the session is open, `agent-wake recover "$id"` from a Mail-authorized host can move a specific armed watch off a legacy helper while preserving its cursor. Confirm the transition with `show` and `doctor`. Recovery without an ID leaves healthy helpers alone.

### Optional client lifecycle hooks

By default Agent Wake expects an already running client. An operator with a reviewed local lease manager can opt in separately for each app. `doctor.lifecycle` reports `disabled`, `pinned` or `invalid`. A changed pin is an error. Inspect changes before updating a digest.

Place `beeper-lifecycle.json` or `mail-lifecycle.json` under the private state directory, mode `0600`. Each object has exactly two keys. `script` is the canonical absolute path to a user-owned `.py` file under the user's home. `sha256` is its lowercase hex digest. Both files must be regular, single-link and safe from writes by others. No hooks are shipped or discovered by path guessing. Only this integration needs the system Python interpreter.

The script receives `begin --holder <pid>` and for Mail the extra arguments `--app mail` before `begin` and `--operation read` at the end. It must return a single hexadecimal lease token on stdout. `end <token>` releases that lease, also with the leading `--app mail` for Mail. The interpreter runs the verified bytes in isolated mode. The digest covers the script itself. Review its dependencies and any subprocesses independently. A lifecycle hook runs with the caller's authority. It is not a sandbox.

## States

```text
watch   → starting → armed → matched                   (CLI or MCP)
                           → dispatching → queued       (client queue)
                                         → resumed      (client receipt)
                                         → uncertain    (review history)
rearm   → same ID, next generation, retained cursor
finish  → remove the handled record
stop    → remove this exact generation or report absence
cancel  → remove the watch
```

| State or diagnostic | Action |
| --- | --- |
| `starting` or `retrying` | Check access, sync and client availability. Transient reads back off for 2, 10, 60, 300 and 900 seconds |
| `armed` | The watch has registered. It is waiting for its one match or delivery slot |
| `matched` | A local event is saved. Verify the source and reported outcome |
| `dispatching` | A client invocation is in progress. Do not replay. Removal cannot recall a turn that has begun |
| `queued` | The desktop accepted the queued input. Check history for a response |
| `resumed` | The adapter received a client completion. Check the real task result |
| `needs_host` | Restore the correct client, skill or access and use `recover` from the authorized host |
| `failed` or `uncertain` | Inspect both the original source and session. Reconcile any effect before a manual rearm or finish |
| `expired` | The deadline passed without starting a new turn. Decide whether a new watch is still needed |
| `unhandled` | A queue or completion receipt has had no acknowledgement for at least 15 minutes |
| `stalled_web_badges` | A saved health event needs an inbox check. Included in `attention`. The listener itself can be healthy. |
| `quarantined` | Inspect malformed state privately. Keep recovery copies and do not replay arbitrary JSON |

An idle listener has no scheduled model checks. Kernel subscriptions are attached before snapshots. SQLite sources allow a trailing read after a burst. Selections with an explicit reconciliation interval, retries, deadlines, artifact stability and client timeouts use bounded timers. A job may start later if the same session is busy. The listener limits ordinary direct delivery to four concurrent sessions and accepts up to 64 active watches.

## Restart and recovery

```sh
launchctl print "gui/$(id -u)/local.agent-wake.listener"
agent-wake doctor --wait 45
agent-wake list --all
agent-wake show "$id"
```

Check `registered`, `current_login` and `ok`. `restored` counts active watches that have been restored, `mail_readers` counts attached helpers. `doctor` checks local state. It cannot prove a remote model will answer. Healthy registration can coexist with a client that has not synced new mail yet.

After a reboot, unlock FileVault if enabled and log in. The [user LaunchAgent](https://developer.apple.com/library/archive/documentation/MacOSX/Conceptual/BPSystemStartup/Chapters/CreatingLaunchdJobs.html) checks the boot identity, process birth and saved cursor. Only changes that leave a readable trace can be recovered. The Mac cannot deliver events while off. During a live upgrade or a crash an in-progress dispatch may be uncertain. The listener avoids blind redelivery. A caller waiting on stdio or in a terminal must reconnect.

A match disarms that generation. `--stop-after` limits the number of deliveries across generations. When `generation` equals `stop_after`, a final acknowledgement ends the watch. For a bounded watch every CLI rearm needs the generation. Verify removal with `list --all`. A terminal match can leave a receipt while no observer is active. The MCP interface cannot remove receipts. [Choosing a stopping condition](recipes.md#stopping-at-the-goal).

Results are retained until closed or until cleanup at a later service start or registration after seven days. The source client's own history and operator-created briefs have independent retention. Keep the durable business receipt where the work is actually performed.

## Upgrade and remove

1. Save a private snapshot of active IDs, generations and cursors. Review new source and run `sh verify.sh`.
2. With no pending work, run `sh install.sh`. For a managed installation with the original configuration and no active dispatch use `sh install.sh upgrade-live`. Version 1.6.0 accepts the exact previous configuration and migrates `ProcessType` from `Background` to `Standard`. Other changes require review. It validates the existing digests and attempts rollback on failure. For pre-manifest installations only use `AGENT_WAKE_LEGACY_SHA256` after independent verification. An existing `.maintenance` directory requires review of any interrupted installation.
3. Compare changed skill files with the installed copy. The helper preserves differing files. Keep custom rules. Verify each client and run `doctor --wait 45` and `list --all` again. Inspect any cursor regression or missing ID before retrying. Rebuild the optional dashboard separately after a compatible CLI upgrade. Preserve a working Mail Reader installation and its system consent when the reader protocol is unchanged.
4. Quit the optional dashboard and run `sh packaging/dashboard.sh uninstall` if installed. To remove an unused matching skill, run `sh packaging/skill.sh codex uninstall` with the appropriate client name. For an unused Mail helper run `sh packaging/reader.sh uninstall` and revoke its system permission. With no pending work run `sh install.sh uninstall`. The installer leaves private data in place.

## Reproducible checks

For browser handoffs, read the [opt-in Safari test](handoff.md#reproduce-the-browser-tests). An active browser wait needs its original reader. Inspect or stop it before an upgrade. If its browser instance is lost, verify the task before creating a fresh registration. The service will not attach to an arbitrary replacement tab.

```sh
sh verify.sh --benchmark
cargo build --release --locked --example burst
release="${CARGO_TARGET_DIR:-target}/release"
sh packaging/timeout.sh 120 "$release/examples/burst" "$release/agent-wake" 4
```

These checks use disposable homes. The latency example reports 31 warm samples per event type, including CLI startup and local persistence. The burst example holds one anchor and 63 additional watches, alternates live and stopped delivery, and checks generation and cleanup. Network, provider latency and source synchronization are outside these numbers.

**Optional.** Each command below has different prerequisites. The last four exercises touch real client or login state. Read the script before using it.

- The [routine delivery test](quiet.md#repeat-the-desktop-check) uses a temporary Mail index and the installed Codex client with a loopback model. It checks the transcript before and after a silent generation.
- `cargo test --release --locked --test mail -- --ignored --test-threads=1` needs one running Mail process for lifetime tracking. Two synthetic indexes exercise a pending review and explicit recovery from an older reader, including refusal when the selected account changes.

- `sh packaging/timeout.sh 120 cargo test --release --locked --test codex -- --ignored --test-threads=2` uses the installed CLI, temporary profiles and a simulated model on loopback. It covers direct delivery, rearming during a turn, concurrent user input before and after a wake, persistent waits, preserving a queued draft, silent completion, a single final reply and private result review.
- `sh tests/antigravity.sh --live "$model"` uses a new conversation and three real model turns on the configured Google account. It checks two receipts, rearm, duplicate and late signals.
- `sh tests/hermes.sh --live "$model"` uses a dedicated ChatGPT-backed session and three real turns. It checks the persisted sequence and subscription receipts. Both client tests can consume quota and leave test conversations. The Hermes live script exercises one included route. `cargo test --locked --release --test hermes_profiles` exercises other providers and changed settings with local fixtures and no paid calls.
- With one Mail process and one Beeper Desktop process already running, `cargo test --locked --release --test mail --test beeper_requests -- --ignored --test-threads=1` uses synthetic indexes and tests a cancellation with a temporary lifecycle hook.
- `cargo test --locked --release --test agy_usage -- --ignored` queries the signed-in CLI. It can contact the provider for quota data. It performs no reset.
- To test an increasing native title with a development account, set `AGENT_WAKE_WINDOW_PID` and `AGENT_WAKE_WINDOW_LABEL` for one verified window. Run `cargo test --locked --release --test window_badge -- --ignored --nocapture` and cause a real counter increase when ready.
- `sh tests/dashboard.sh` uses a disposable home to verify installation, privacy, event coalescing, confirmed stop, history controls and removal. It requires the release CLI build and macOS 14 or later.
- `sh tests/launchd.sh --live` uses a separate, temporary GUI launchd job and a disposable home under the user's Caches directory. Build the release first. It verifies queue activation, an offline file arrival, automatic restart on a pending queue and two generations. It sends SIGTERM only to its own unique job, unregisters it and checks for residual test watches. It does not reboot the Mac or start a model.
- `sh tests/reboot.sh prepare` registers three local probes. Save open work and reboot normally. After login within 24 hours, run `sh tests/reboot.sh verify` and then `sh tests/reboot.sh clean`. The verifier rejects the same kernel boot, a changed executable or missing registration. The script never initiates a reboot.

The physical restart was exercised with 1.2.0. Service restarts, saved-state recovery, stale process identities and live upgrades were exercised again with 1.4.0 and 1.5.0. The isolated live launchd test also passed with 1.5.0. In 1.6.0 the listener uses standard launchd limits for user-requested work. The test verifies that a completed download stays closed after the file changes and the service restarts. On one Apple silicon Mac, running `burst` with 64 rounds on 1.5.0 verified all 4,032 events across 32 listener restarts. A group of 63 events took 537 ms at the median and 671 ms at the maximum. These are local observations. To reproduce the larger run, change the last argument from `4` to `64` and raise the outer timeout to `600` seconds.
