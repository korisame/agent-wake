# Agent Wake 1.9.0 technical disclosure

**Subject.** Durable event delivery to a specific agent session, with local classification, generation checks, and a return signal tied to a human-operated browser tab.

**Origin.** [Agent Wake](https://github.com/korisame/agent-wake) by [korisame](https://github.com/korisame). This document describes the accompanying source, lockfile and tests. The [original 1.8.0 disclosure](https://github.com/korisame/agent-wake/blob/v1.8.0/docs/technical-disclosure.md) is preserved at its own tag. See the [release history](https://github.com/korisame/agent-wake/releases) for publication times, versioned source archives and SHA-256 checksums. Each description applies to the implementation at that revision.

The purpose of publishing these details is to make the implementation reproducible and available to cite as prior art. This document makes no claim about patentability, priority over other work or freedom to operate. The [license](../LICENSE) permits commercial use subject to its conditions.

## What happens during one wait

Consider a user who needs to confirm an account before an agent can export a report. The confirmation takes an unknown amount of time. The export tool might finish while the agent is offline. The client might even crash after receiving the result but before acknowledging it.

1. Before yielding, bind a watch to its source, scope, target, working context, deadline and completion rule. Assign an ID and start generation 1. Capture the initial source position or a known earlier checkpoint.
2. Observe the selected source locally. Register for change events before checking the current state so a change during setup triggers another evaluation. A wake from the kernel merely invalidates an observation. Several writes can produce one notification.
3. Match against the saved scope and cursor. For a manual return, check a particular public control in the original tab. For a repeat notification, decide locally whether it warrants a client turn. For an output, check its identity, stability and optional digest.
4. Commit the new observation against the expected watch version. A local waiter can read a durable result. A direct target instead gets a dispatch attempt for that session. The event carries no grant of authority to act.
5. Confirm the underlying result in the original context. Close the specific generation, or advance once with its cursor intact. A late completion from an earlier generation cannot acknowledge the next one when callers supply the expected generation.

A browser return and a subsequent export are separate watches. When the agent controls the producer it registers a signal before starting that producer, saves the real outcome, then emits the signal. It can observe the final artifact separately and require both. A failed producer can deliver a perfectly valid event.

## Local state and delivery protocol

The [event backend](../service/src/events.rs) uses macOS kqueue with held file descriptors, process notifications and readable local sockets. A directory subscription detects replacement of a path. The [listener](../service/src/listener.rs) coordinates ordinary sources, per-session work and deadlines. A [host observer](../service/src/observer.rs) can remain in an authorized context for protected inputs. The observer's identity includes the current boot, process ID and process birth time.

The [store](../service/src/store.rs) separates pending records from results. A writer serializes a bounded record into a temporary file, synchronizes it, publishes it by replacement, synchronizes the destination directory, then retires obsolete state. On recovery, a result at the same or a newer generation wins over an older pending entry. A group of records can share a directory synchronization barrier. Each ID is recoverable independently.

A waiter reads the state and subscribes to its inode under the state lock. The [group observer](../service/src/scope.rs) does this for 2 to 64 distinct ID and generation pairs in one snapshot. It reports every slot. A blocked member takes precedence over a successful subset. Otherwise it can return on the first match or after all members match. The read-only [MCP adapter](../service/src/mcp.rs) binds these references at startup. The caller passes no selectors to the tool.

A local producer can repeat a signal with the same outcome while the generation exists. Conflicting outcomes are rejected. Direct delivery is different. The service marks dispatch before invoking a client and tracks its worker. A lost in-flight delivery can become uncertain. The service avoids blind replay because the external client may already have acted. A fresh session check is necessary before a retry.

## Recognizing a manual return

The [rule](../service/src/handoff.rs) identifies a browser instance, exact return origin, public role and normalized accessible control name. The [native observer](../service/src/return_ui/mod.rs) pins the selected window and tab or document. Preflight checks the initial view. For example, the target button can start absent or disabled. A separate starting origin or waiting landmark can restrict where observation begins.

The [reader](../service/src/return_ui/reader.rs) subscribes to Accessibility changes. A positive observation creates a candidate with a 500 ms stability deadline. A disappearing control clears it. A different element starts a fresh interval. Incomplete views discard the candidate and permit bounded retries. At confirmation the same native element must still satisfy the rule. The observer signals a match over a local socket. The browser step remains entirely with the person.

The source is one-shot and expires within a day. It will not pick a substitute tab after the original reader is lost. Direct dispatch and local consuming waits recheck the handoff. An asynchronous client can run a fresh verification before continuing. The marker cannot establish the account identity or the business result. See the [manual return experiment](handoff.md#reproduce-the-browser-tests).

## Filtering before a model turn

For a recurring direct Mail watch an operator can choose a message previously observed within that watch. The [classifier](../service/src/quiet.rs) fingerprints the normalized sender and full subject, or a deliberately selected delimited topic. The [policy update](../service/src/routine.rs) checks the expected generation and state again after reading the mailbox. Guessable fingerprints still require private storage.

| New batch in generation G | State stored | Client consequence |
| --- | --- | --- |
| Only recognized routine rows | Advance the cursor, record counts, arm G + 1 | No client invocation |
| Routine and unfamiliar rows | Keep the unfamiliar references, record counts | Deliver the remaining batch in G |
| An already seen copy within the deduplication window | Retain the observation checkpoint | No repeat delivery |

The bounded decision record contains counts and times. A reviewed local signal can take a similar silent path. Counting uses a distinct [per-message queue](../service/src/messages.rs) of references and fingerprints. Splitting a batch and advancing the source cursor happen together. Subsequent generations drain the queue without rewinding the source, and a configured count truncates excess references. Routine filtering is disabled for counters and local waits.

## File arrivals, status and selective cancellation

The [foreground consumer](../service/src/listen.rs) can bind a passive source without allocating a durable job. It subscribes before the first comparison and after each event. Interruption wakes the kernel wait so the caller's client lease can close. The saved implementation can also observe a [folder with a variable final filename](../service/src/arrival.rs). It pins the directory, excludes an initial set of matching file objects and tracks each new candidate independently. Subscribing to the file as well as the directory detects a writer filling an initially empty file. An object that survives rearm remains eligible unless it was already handled. The selected path is resolved against a fresh fingerprint only when requested.

The [dashboard projection](../service/src/dashboard.rs) separates current technical state from optional bounded history. A watch can change while the user is considering a stop. The dashboard supplies the generation and requires a still-pending watch with no recorded event under the same lock as removal. An event observed before that check remains available for handling.

The [direct message reader](../service/src/whatsapp.rs) takes the committed high-water mark separately from reservations. It checks a bounded overlap for late changes and deduplicates stanza identifiers. An [application notification](../service/src/alerts.rs) or [native window title](../service/src/return_ui/window.rs) instead records a hint to revisit the actual source. A [quota producer](../service/src/agy_usage.rs) can react to completed turns and submit fractional thresholds without importing client credentials.

## Session boundaries and callbacks

The [turn observer](../service/src/turn.rs) binds a particular local session and establishes a cursor before reporting readiness. The producer can record several tool responses during one task. Each supported format has its own completion rule. For example, an [OpenCode 1 assistant update](../service/src/opencode.rs) needs a completion time and a final outcome. A later update for the same message can be suppressed by its stored fingerprint. Version 2 instead emits a separate idle outcome. Database identity, session creation time and sequence progression are checked before accepting new entries.

Where the log does not establish completion, a [native callback](../service/src/turn_hook.rs) can address one pending signal. The invoking profile selects the session, watch and generation. The receiver ignores unrelated fields, rejects a retry or subagent marker and writes the accepted transition under the local state lock. An old callback cannot advance a new generation. A stopped watch cannot be recreated by a later callback. A client that exits without running its hook leaves the outcome unknown.

The [relative duration parser](../service/src/duration.rs) converts a requested span into seconds. Registration records an absolute end and retains the span for retry comparison. The saved end governs expiry after restart or rearm. A caller's independent timeout can return control while the same event is still pending.

## Reproduce the boundaries

Use a macOS user session with the [build prerequisites](../README.md#quick-start). From the root of the tagged checkout run the following. These checks use synthetic data and disposable homes. They need no live agent account.

```sh
cd service
sh verify.sh
cargo build --locked --release --example burst
release="${CARGO_TARGET_DIR:-target}/release"
sh packaging/timeout.sh 120 "$release/examples/burst" "$release/agent-wake" 4
```

The burst exercise holds an anchor watch, uses 63 more across four generations, alternates delivery with and without the listener running, and checks that the final count is 252 with no residual watches. Inspect the following executable examples for specific edge cases.

| Behavior | Evidence |
| --- | --- |
| Interrupted dispatch, stale producers, reused PID, one consumer | [Lifecycle tests](../service/tests/lifecycle.rs) |
| Equal-size corrupt file, identity change, cancellation while hashing | [Artifact tests](../service/tests/artifact.rs) and [candidate tracking](../service/src/artifact.rs) |
| Late mailbox label, duplicate row, silent pages before an update | [Mailbox tests](../service/tests/mail.rs) |
| Read-only group scope and invalid references | [Set tests](../service/tests/sets.rs) |
| Original tab, unexpected controls and expiry | [Browser tests](../service/tests/handoff.rs) and [opt-in local browser fixture](../service/tests/support/browser.rs) |
| Visible client tokens compared with local suppression | [Opt-in transcript test](quiet.md#repeat-the-desktop-check) |
| Foreground cancellation and independent arrival timers | [Foreground tests](../service/tests/listen.rs) and [folder tests](../service/tests/arrival.rs) |
| Scoped private dashboard, raced delivery and stop | [Projection tests](../service/tests/dashboard.rs) and [native tests](../service/tests/DashboardTests.swift) |
| Late message updates and notification withdrawal | [WhatsApp tests](../service/tests/whatsapp.rs) and [alert tests](../service/tests/alerts.rs) |
| Scoped Hermes routing and quota samples | [Profile tests](../service/tests/hermes_profiles.rs) and [Antigravity tests](../service/tests/agy_usage.rs) |
| Terminal markers, duplicates and native stop callbacks | [Turn tests](../service/tests/turn.rs) and [callback tests](../service/tests/turn_hook.rs) |
| Original deadline across repeated registration and rearm | [Duration tests](../service/tests/durations.rs) |
| Time limit and process cleanup | [Watchdog tests](../service/tests/timeout.rs) |

Recovery is limited to state the source still exposes. A transient file can disappear while offline. A source can lose permission or change its schema. A UI marker can become stale after delivery. A receipt proves a particular stage of the protocol, never the success of the user's underlying task.
