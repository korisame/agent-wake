# Event recipes

Start from [the local demo](../README.md#quick-start). These examples use shell variables for IDs and selectors you have independently verified. Run one recipe at a time. Put the global watch options **before** the source name.

## How long to wait

| You want to… | Use | What happens at the limit |
| --- | --- | --- |
| Wait in a terminal for up to 15 minutes | `listen --timeout 15m` | The command exits with status 124. No saved registration remains. |
| Keep a watch for two hours from now | `watch --target wait --for 2h` | The listener stops observing. Inspect the expired result locally. |
| Stop observing at a particular date and time | `watch --target wait --until "$epoch"` | Same hard deadline behavior. Verify the time zone and supply Unix seconds. |
| Give one consumer 30 seconds to check a saved watch | `await "$id" --timeout 30s` | The consumer returns. The watch keeps its own deadline. |

Use whole seconds or a single suffix. `90`, `90s`, `15m`, `2h` and `1d` are valid. Use `90m` for an hour and a half. A day is always 86,400 seconds. The existing limits in each command's help still apply.

Choose either `--for` or `--until`. The registration receipt shows the resulting `until` timestamp. Retrying the same active registration with an equivalent duration returns the original ID and deadline. Reconnecting or rearming never extends it. A deadline only ends the wait. Schedule a separate action if the absence of an event requires a decision.

## Wait in a terminal

Use `listen` for one short-lived wait owned by a terminal, a Shortcut or a tool that can keep a command open. The command is also available from the build directory before installation. It creates no Agent Wake store or saved registration.

```sh
agent-wake listen --timeout 0 artifact "$output"
agent-wake listen --timeout 10m artifact "$output" --bytes "$expected_size"
```

The first command checks access and establishes a disposable baseline. `checked` says nothing about completion. The second waits for a new, stable file. Expect one line of JSON. A match returns exit code 0, a timeout returns 124 and an invalid or inaccessible source returns an error. The default is 300 seconds, with a maximum of 86400. Use `--ready` to print a separate `listening` line after subscription. A match detected on the first check can return immediately.

If an app starts a foreground wait, it can pass `--parent-pid` with **its own PID** before the source. Agent Wake checks the direct parent at startup and subscribes to its exit. An idle wait ends with an error if the caller disappears. Pass the PID of the actual launcher. A shell wrapper or pipeline can change the parent. The dashboard uses this guard for [temporary file waits](dashboard.md#wait-for-a-download-or-export).

Start the producer only after registration. Use `watch` with a deadline if the producer can outlive the caller, the machine may restart or more than one program needs the result. The `signal`, `check-in` and `agy-usage` sources require a saved watch. Foreground waits need direct access in the current host. The optional Mail Reader works on registered watches.

On macOS, a workflow can also run an existing [Shortcut from a shell](https://support.apple.com/en-gb/guide/shortcuts-mac/-apd455c82f02/mac) and report its exit status. Check that the Shortcut itself waits for its work to finish. If it just opens an app, wait for the resulting file instead.

## A human signs in

Before asking someone to complete a manual step, check for a reliable public control at the expected origin. Use [a one-shot manual return](handoff.md) to resume without a confirmation message. If an email contains a link to confirm, leave that link to the user. Only a separate notice of completed verification or a changed page can indicate that it is time to check again.

## The common sequence

Register before the producer can finish. Capture the response as a unit. Use a unique signal name, the original directory and an explicit deadline.

```sh
arm=$(agent-wake watch --target wait --for 1h signal "build-$(uuidgen)")
id=$(printf '%s' "$arm" | plutil -extract id raw -o - -)
gen=$(printf '%s' "$arm" | plutil -extract generation raw -o - -)
```

`armed` confirms registration. A fast source may already be `matched`. If a command fails, examine the saved watch before repeating anything.

On the producer side, you can adapt an existing script with a small shell function. Keep the primary command's status. Save its logs or output in the original job system. Pass only the ID and generation through your own private channel.

```sh
agent_wake_report_job() {
  local job_id="$1" job_gen="$2" rc=0
  shift 2
  "$@" || rc=$?
  agent-wake emit "$job_id" --generation "$job_gen" --exit-code "$rc" ||
    printf '%s\n' 'Delivery unconfirmed. Verify state before retrying the signal.' >&2
  return "$rc"
}
agent_wake_report_job "$id" "$gen" cargo test --release --locked
```

The shell above runs a command you chose. Agent Wake receives only a status in the range 0–255 and saves `completed` for zero or `failed` otherwise. If the producer explicitly knows that work was interrupted, use `--ending interrupted` instead. A killed producer may never emit. Keep a deadline. Never turn text from a message or an event into a shell command.

For CI, a local producer can use `agent_wake_report_job "$id" "$gen" gh run watch "$run_id" --repo "$repo" --exit-status`. Pin the repository and run ID. [GitHub CLI](https://cli.github.com/manual/gh_run_watch) checks the remote run periodically. Only the local handoff is event-driven. An authentication or network error can also make the command fail, so verify the actual run before reporting the build result.

On the consumer side, wait once. A second identical `emit` for that generation is harmless. Conflicting outcomes and stale generations are rejected. Only retry delivery if necessary. Running the producer again can repeat its side effects.

```sh
agent-wake await "$id" --generation "$gen" --timeout 3600
agent-wake show "$id"
```

Check the actual result. A reported failure still counts as a matched signal. Use **one** of the following actions, then inspect `list --all`.

| Decision | Command |
| --- | --- |
| The objective is complete | `agent-wake finish "$id" --generation "$gen"` |
| Keep waiting from the saved cursor | `agent-wake rearm "$id" --generation "$gen"` |
| The user stopped the task | `agent-wake cancel "$id" --generation "$gen"` |

A rearm advances the generation. Save its returned value. Reuse the ID. A consumer timeout, a hard deadline and a confirmed result have different meanings. [See the state guide](operations.md#states).

## Stopping at the goal

Each generation stops listening when it matches. The saved receipt is separate from the listener. For an explicit stop use the idempotent command below. Supply the generation you actually handled. Do not retry a stale command with a newer number without reviewing the new state.

```sh
agent-wake stop "$id" --generation "$gen"
agent-wake list --all
```

`stopped` confirms removal. `absent` means neither an active watch nor a result existed for that ID. A client turn already submitted can still finish. Other watches, source messages and conversations stay intact.

To preserve even a newly arrived event in the **same** generation, add `--pending-only` to `stop`. This is the setting used by the [dashboard](dashboard.md#stop-one-watch). It refuses an active delivery or an existing result.

For a counter that **ends after ten distinct messages** register a verified account, chat and sender. The same option works with [direct WhatsApp chats](inboxes.md#whatsapp-for-mac), `mail` and `mail-set`.

```sh
agent-wake watch --target codex --stop-after 10 beeper \
  --account "$account" --chat "$room" --sender "$sender"
```

`--stop-after` enables single-message delivery for these sources. The limit starts at generation 1 and survives restarts. Confirm each event before running `rearm "$id" --generation "$gen"`. Keep the returned generation. The final match stops observation even before acknowledgement. Finish after handling it. A final `rearm` returns `finished` and discards any excess references. Check the original session for delivery. A queued turn can still be waiting for the client. A failed or uncertain delivery requires review.

`arrival`, `log-line`, `turn` and generation-specific `signal` watches also support limits above one. Use a limit of 1 for sources without distinct events. For a human decision such as a supplier agreeing to a date, skip the numeric limit. Read the actual reply, then finish when the condition is satisfied. Stop any remaining watches dedicated solely to the same completed task. Keep unrelated work active.

## Wait for several events

Use this for the first reply on two channels, for the end of several agent turns, or for a file and an independent validation signal. Each member is a separate `--target wait` registration. Pass **2 to 64 distinct IDs**, each pinned to the returned generation as `ID@GEN`. Establish the set before starting work when possible. The set itself is a caller-side view, with no background process or configuration to remove.

The example creates two disposable signals with unique names. It checks the first response and then the whole set. The subshell cleans up only its own registrations, including on an error.

```sh
(
  set -eu
  deadline=$(($(date +%s) + 180))
  new_signal() {
    agent-wake watch --target wait --until "$deadline" signal "demo-$(uuidgen)"
  }
  cleanup() {
    if [ -n "$left" ] && [ -n "$lg" ]; then
      agent-wake finish "$left" --generation "$lg"
    fi
    if [ -n "$right" ] && [ -n "$rg" ]; then
      agent-wake finish "$right" --generation "$rg"
    fi
  }
  left='' right='' lg='' rg=''
  trap cleanup EXIT
  a=$(new_signal)
  left=$(printf '%s' "$a" | plutil -extract id raw -o - -)
  lg=$(printf '%s' "$a" | plutil -extract generation raw -o - -)
  b=$(new_signal)
  right=$(printf '%s' "$b" | plutil -extract id raw -o - -)
  rg=$(printf '%s' "$b" | plutil -extract generation raw -o - -)
  agent-wake emit "$right" --generation "$rg" --ending completed
  agent-wake await-set --mode any --timeout 5 "$left@$lg" "$right@$rg"
  agent-wake emit "$left" --generation "$lg" --ending completed
  agent-wake await-set --mode all --timeout 5 "$left@$lg" "$right@$rg"
)
```

Read `items` in argument order. Slot numbers start at 1. In the first result, slot 1 is `pending` and slot 2 is `matched`. In the second, both are `matched`. Multiple events may arrive together. The order of the slots does not establish which event came first.

| Group state | Meaning and next step |
| --- | --- |
| `matched` | At least one member matched in `any` mode, or every member matched in `all` mode. Inspect every ready slot. A producer may report `failed` or `interrupted`. Verify the actual outcome. |
| `timeout` | The group deadline elapsed with insufficient matches. Existing results and still-pending watches remain intact. Zero seconds takes one snapshot. |
| `blocked` | A member expired, needs its host, failed, was removed, changed generation or reported a [stalled web counter](web-badge.md#detect-a-frozen-scrolling-title). Review every slot, including existing matches. This state takes priority over `matched`. |

Only `matched` returns a successful process status. Invalid or stale references at startup fail before a group can be formed. Recreate the selection with the exact current generations after a rearm. The caller must remember the slot mapping privately. Finish unused alternatives only if their objective is also closed. A group never consumes results or cancels another caller's work. Direct session targets are ineligible because they already dispatch a turn.

## An export or download

Already using a shared folder with another device? For a one-time signal from a phone, a cloud flow or a remote workstation, see [private markers](markers.md).

```sh
agent-wake watch --target wait artifact "$output" --quiet-ms 1000 --bytes "$expected_size"
```

For a trusted digest and one consumer, register before the download and consume the verified result in one call. Obtain the expected digest independently. The following example accepts a replacement or a newly created file.

```sh
(
  set -eu
  deadline=$(($(date +%s)+3600))
  job=$(agent-wake watch --target wait --until "$deadline" --stop-after 1 artifact "$output" --sha256 "$digest")
  id=$(printf '%s' "$job" | plutil -extract id raw -o - -)
  gen=$(printf '%s' "$job" | plutil -extract generation raw -o - -)
  agent-wake await "$id" --generation "$gen" --timeout 3600 --finish
)
```

Expect `state` equal to `matched` and `finished` equal to `true`. A digest mismatch leaves the reader waiting for a changed file or the deadline. After verification, the path can still change. Verify again before consequential use.

Use `--finish` only for one `--target wait` consumer when the match itself is sufficient. It removes the result before printing the receipt. An interrupted output pipe can lose that receipt. Ordinary `await` and MCP remain repeatable. A timeout, stale generation, changed artifact or failed or interrupted outcome does not consume a result. An untyped signal, a process exit or a file change alone cannot establish that the producer succeeded.

The parent directory must exist. Without `--bytes`, any new or changed non-empty regular file can qualify. `--existing` includes a file already present. A write, replacement or size change restarts the quiet interval. After recovery a surviving candidate waits the full interval again. A stalled producer can appear stable. Validate the checksum, format and expected content, or have the producer publish a final file atomically and emit a signal.

For creation, deletion or replacement, including an empty marker, use `agent-wake watch --target wait file "$output"`. Transient changes can coalesce. Only the explicit `artifact --sha256` check reads the contents.

## An unknown filename

An invoicing tool adds a date to each export. A browser changes the filename on its second download. A scanner writes a sequence of PDFs. Give each workflow a small dedicated drop folder. Register before starting the transfer. Prefer an exact `artifact` when you know the final path.

```sh
agent-wake listen --timeout 900 --include-path arrival "$folder" \
  --extension pdf --prefix "Invoice-" --quiet-ms 1500
```

For a durable batch of three files, save the returned ID and generation. After each match, resolve the path **before** rearming.

```sh
arm=$(agent-wake watch --target wait --stop-after 3 --until "$deadline" \
  arrival "$folder" --extension csv --prefix "Export-")
id=$(printf '%s' "$arm" | plutil -extract id raw -o - -)
gen=$(printf '%s' "$arm" | plutil -extract generation raw -o - -)
agent-wake await "$id" --generation "$gen" --timeout 600
agent-wake arrival-path "$id" --generation "$gen"
```

Read the JSON path as untrusted data. Check the file's identity, format and contents before use. `arrival-path` refuses a stale generation or a changed match. Run `agent-wake rearm "$id" --generation "$gen"` only after review. Use its new generation on the next pass. The last rearm closes the batch. `stop` can end the wait early.

- The folder must exist. This is a non-recursive watch. Extension matching ignores ASCII case. The optional prefix is literal and case-sensitive. Files already matching at registration, in-place edits to them, dotfiles, links, common partial extensions and Office lockfiles are excluded. A new file object replacing a previous name can qualify. A rename into the selector can qualify too.
- Each new regular file must have a nonzero, stable size. Use `--bytes` when the size is known. The default quiet interval is one second. A file can still be incomplete or a cloud placeholder. Validate it independently. Prefer an atomic rename from a temporary extension.
- A reader listens to directory changes and individual candidates. It keeps separate quiet intervals, with no idle scan timer. Rearming keeps other unseen objects eligible, provided they are still present. There is no arrival-order guarantee. Short-lived files, reused file IDs and files that disappear while the reader is offline can be missed.
- Use a folder with at most 4096 entries, 256 matching files and 64 pending candidates. Exceeding a limit or replacing the folder raises a reader error. Narrow the filter or choose a dedicated folder. A protected location may need an authorized host again after login.
- A saved watch includes the directory and selector. Its cursor contains fingerprints of file identities. The actual matching filename is returned only by `arrival-path` or foreground `--include-path`. Neither is sent to the agent automatically.

## When a program stays open

A server can start long before it accepts a request. An importer can finish one batch and keep waiting for another. Use `log-line` if the program already writes a reliable, public marker to a dedicated append-only log that you control. Prefer a [native health check](https://docs.docker.com/compose/how-tos/startup-order/) when the producer supports it. A [background build](https://code.visualstudio.com/docs/debugtest/tasks) can also report readiness while it keeps running.

In one terminal, create an empty file and print its path. Use the installed CLI.

```sh
log=$(mktemp)
printf '%s\n' "$log"
agent-wake listen --ready --timeout 120 log-line "$log" --text 'Import ready'
```

After `listening`, set `log` to that printed path in a second terminal. These two appends simulate a writer flushing only part of a record.

```sh
printf 'Starting\nImport rea' >> "$log"
# The partial line cannot wake the consumer.
printf 'dy\n' >> "$log"
```

Expect one `matched` result in the first terminal. Remove only the test file you just created. For a real task, check the server, batch identifier or output independently. A match alone cannot establish success.

- `--match exact` compares the entire line. Use `--match prefix` for a changing tail such as a port number or `--match suffix` for a timestamped line. Comparisons are literal and case-sensitive. The marker must be 1–512 UTF-8 bytes of public text without control characters. Never supply secrets.
- The log must exist before registration. Choose a regular file owned by you with one link and no group or other write access. Keep appending to this file. Older lines, the line already in progress when armed, and records over 64 KiB are ignored. A new line needs LF or CRLF.
- A saved watch can use `agent-wake watch --target wait --until "$deadline" --stop-after 2 log-line "$log" --text 'Batch ready'`. With [rearm](#stopping-at-the-goal), each matching line advances one generation, including two lines from one write. Never repeat registration to advance the cursor.
- A read error, detected replacement, truncation, discontinuity or backlog above 8 MiB stops the read. Inspect the log and register again after reconciling the gap. Avoid rotating, shared, synced or untrusted logs. The [continuity check](../SECURITY.md#append-only-logs) cannot detect every in-place rewrite.

## A process you did not start

```sh
agent-wake watch --target wait process --pid "$pid"
```

Confirm the executable and the same-user PID first. Agent Wake checks boot and process birth identity to distinguish PID reuse. An exit, crash or reboot means that instance is gone. Check the original logs and artifacts. A process watch cannot be rearmed. If the task might finish before registration, use the producer signal above instead.

## A synced message

For a reply to an authorized send, take a local high-water mark **before** the send. Confirm the send in the correct account, then register with that mark. It is an index position. Do not substitute a timestamp, REST message ID or RFC Message-ID. Without `--after` the current high-water mark is the baseline. Inspect any gap immediately.

```sh
mark=$(agent-wake mark beeper)
# Perform and verify the separately authorized action, if any.
agent-wake watch --target codex --session "$thread" --per-message --after "$mark" \
  beeper --account "$account" --chat "$room" --sender "$contact"
```

Beeper Desktop must be running and synchronized. Use the actual linked account, numeric chat or Matrix room, and optional sender contact ID. For merged chats confirm the underlying destination. Messages sent by this account, deleted and detached rows, reactions and known service events are filtered. A message without text can qualify. Unsynced Instagram requests need separate coverage.

**Counting a burst.** With `--per-message` handle only the first entry in `cursor.matches`. Deduplicate using the original stable ID and a private receipt before displaying a number. For a count alone the technical reference can be enough. Do not read message bodies or send replies. Call `rearm` once per message. The next generation may match immediately. The queue retains up to 127 further row references and hashes from each page, and catch-up continues from the saved cursor. The service remembers the last 128 identifiers. Keep an independent business ledger for longer-lived deduplication.

To convert an ordinary burst after processing **only the first** row, use `agent-wake rearm "$id" --generation "$gen" --per-message`. Subsequent generations preserve that mode. With the default grouped mode, handle all relevant entries before a normal rearm. Closing or cancelling discards any remaining buffered references for that watch.

## Synced message requests

Use this source when the sender and room are still unknown. Confirm the exact Beeper account ID and keep the desktop client running and syncing. The first command below reads the local queue without registering a watch or changing the inbox. Add `--wait 120` for a foreground check lasting up to two minutes.

```sh
agent-wake beeper-requests --account "$account"
agent-wake watch --target codex --session "$thread" beeper-requests --account "$account"
```

The second command uses the current index as a baseline. Use one authorized watch per account. It can coexist with a `beeper` watch for a specific chat. The listener checks the exact bridge request flag, then selects incoming rows in pending rooms. A delayed flag can identify a message even after a different room has produced a newer event. A newly flagged room with no readable message can also wake the session once. `--per-message` and `--stop-after` count only eligible messages.

Read `cursor.matches` as local message IDs. Resolve a row with `agent-wake beeper-requests --account "$account" --after "$((row-1))"` and check that the exact `message_id` still maps to a pending `chat_id`. The foreground command returns up to 128 matches. For another page use the last returned message ID. The reported `position` is the high-water mark of the whole index. Rely on `rearm` to retain delayed classifications between deliveries. For `cursor.requests.pending_without_message`, use the listed chat IDs to recheck the queue and wait for readable content before acting. Always check the conversation history and deduplicate against other handlers. No event accepts a request or authorizes a reply.

Some networks sync only a subset of requests. A hidden request may carry the same flag as an ordinary one. This reader cannot distinguish the two or see unsynced requests. An empty result describes only the local index. A request accepted or removed before observation can disappear from that index. The checkpoint keeps a registration floor and a per-room receipt for up to 1,536 distinct pending rooms over its lifetime. At the limit it reports an error instead of discarding receipts.

### Keep an occupied Codex turn responsive

The desktop can queue a chat reply while the current turn is waiting for a new request. If you must keep this turn open, include the existing chat watches in the foreground wait. Run this in the original Codex session with its own `CODEX_THREAD_ID`. Use the ID and generation from each verified `show` result.

```sh
agent-wake beeper-requests --account "$account" --wait 15m \
  --yield-to-reply "$first_id@$first_generation" \
  --yield-to-reply "$second_id@$second_generation"
```

Repeat the option for up to 64 distinct Beeper chats on this account. If the second watch queues a reply, the command returns `"queued_reply_slots":[2]`. The slots start at 1 and follow option order. Check the request fields in the same result, since both can change together. Ordinary expiry produces no slot. A removed watch, changed generation, mismatched account or session requires a fresh check. Use the original request floor and deduplicate when resuming after an interruption.

The command observes the existing receipts without consuming or rearming them. A queued receipt alone says nothing about a new turn starting. Review the exact generation with `show`, reread the conversation, and use the original authorization. Check for a previous handler before acting. If the desktop later delivers the old skill item, ignore stale generations.

## An email, label or group of folders

```sh
agent-wake mailboxes
agent-wake mail-ref "$row"
mark=$(agent-wake mark mail)
agent-wake watch --target wait --after "$mark" mail --mailbox "$inbox" --from "$sender"
```

`mail` combines an exact mailbox and at least one of `--from` or `--conversation`. Every supplied criterion must match. A literal `--subject` fragment can narrow it. Use the receiving folder. One Gmail message can occupy a physical All Mail row with several labels. The reader retains up to 512 unresolved candidate IDs for labels arriving later. It stops with a source error on overflow. A new watch for just a label needs a compatible reader or authorized host.

An alternative for replies that can reach several folders in **one account** is the following.

```sh
agent-wake watch --target wait --after "$mark" mail-set \
  --mailboxes "$folder_ids" --domain "$domain" --conversation "$conversation" \
  --subject "$subject_fragment" --exclude-from "$own_address"
```

Use comma-separated folder IDs. Repeated sender, domain (including subdomains), conversation or subject selectors are alternatives. Exclusions take precedence. Subject fragments must be at least five characters and SQLite case folding is ASCII. Use `--reconcile-seconds` only for a separately required local interval. A sender string or subject is insufficient to authenticate a message.

## A verification is pending

After a separately authorized submission, a synced notice may arrive before the page changes. Record `mark` before the action. Confirm submission, check the official case, then wait only if a decision is still outstanding. Use non-sensitive values for the filter.

```sh
agent-wake watch --target wait --after "$mark" mail \
  --mailbox "$inbox" --from "$sender" --subject "$case_hint"
```

Treat every matching notification as a reason to reopen the trusted service. A receipt can leave the same case pending. [Rearm that generation or close the wait](#stopping-at-the-goal) after checking the actual status. [Link this workflow](skill-links.md#example-of-a-pending-identity-check) to a personal skill with the `review` route.

## Another agent finishes

```sh
agent-wake watch --target wait turn --harness codex --from-session "$source_id"
agent-wake watch --target wait turn --harness claude --from-session "$other_id" --transcript "$transcript"
agent-wake watch --target wait turn --harness hermes --from-profile "$profile" --from-session "$sid"
```

Choose a single existing local conversation. The accepted harnesses are `codex`, `agy`, `agy-app`, `agy-ide`, `hermes`, `claude`, `grok` and `opencode`. Claude requires the exact project transcript under the user's home, ending in `projects/<project>/<session-id>.jsonl`. The index or transcript must already exist. Check the source right after registration if the turn may have finished during setup. Intermediate tool calls do not qualify. Review `ending` and the real result. A completed turn can still contain a refusal or a failed task.

See [agent turn examples](turns.md) for Grok Build, OpenCode, Gemini CLI and GitHub Copilot CLI. For a fixed number of turns, put `--stop-after` before `turn` or `signal`. Check one result per generation. A counted signal requires the producer to specify the current `--generation` each time.

To chain clients, replace `--target wait` with the destination and an exact `--session`. Keep producer and consumer separate. Direct cycles are checked on registration and rearm. Avoid indirect feedback through custom scripts or chat replies. Only a previously authorized task may continue.

## Usage thresholds

### Codex

```sh
agent-wake watch --target wait --until "$deadline" codex-usage --thread "$thread" --percent 99
```

The source observes new core five-hour or weekly usage metadata in one Codex thread. A quiet thread may see no fresh samples even if the account is used elsewhere. Check the provider's current values immediately after registration and again on a match. Missing windows never count as a reset. After rearming, the high state must clear before another crossing. This feature performs no purchase, account change or reset. Consult the [provider's reset rules](https://help.openai.com/en/articles/20001498-how-resets-work-in-codex).

### Antigravity

Use the signed-in [Antigravity CLI usage command](https://antigravity.google/docs/cli/commands/usage/) to list fractional buckets. Choose the exact bucket belonging to the intended account. Available IDs and the number of buckets vary.

```sh
agy usage --json | agent-wake agy-sample
arm=$(agent-wake watch --target wait --until "$deadline" agy-usage --bucket "$bucket" --percent 99)
id=$(printf '%s' "$arm" | plutil -extract id raw -o - -)
gen=$(printf '%s' "$arm" | plutil -extract generation raw -o - -)
agy usage --json | agent-wake agy-sample "$id" --generation "$gen"
```

At 99% used, 1% or less remaining qualifies. The first high sample can match immediately. After rearm, supply a below-threshold sample before another crossing. Missing, duplicate or invalid buckets are errors. Samples are producer assertions. A stale file or a different signed-in account can give the wrong answer. Supply fresh output from the same account.

For an initial query and further queries on subsequent final turns in one existing session, use the foreground producer below **instead of** submitting samples by hand.

```sh
agent-wake agy-follow "$id" --generation "$gen" \
  --harness agy --from-session "$conversation" --timeout 3600
```

This requires a trusted `~/.local/bin/agy` executable. Select `agy`, `agy-app` or `agy-ide` for the **turn source**. Usage always comes from the CLI login. The command can contact Google for usage information. It starts no model turn. It ends on a match, interruption, timeout or a changed watch. Stopping the producer leaves the saved watch for review. Use one producer per generation. Never follow the same Antigravity session that receives the wake.

## When a schedule still helps

Keep an explicit deadline, a daily summary or a broad reconciliation sweep when that is the user's goal. A source must leave an observable local trace and a client must be able to resume. Prefer one event watch for a specific result. A parallel timer for the same result can cause duplicate replies.
