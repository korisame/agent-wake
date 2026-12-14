# Event recipes

Start from [the local demo](../README.md#quick-start). These examples use shell variables for IDs and selectors you have independently verified. Run one recipe at a time. Put the global watch options **before** the source name.

## A human signs in

Before asking someone to complete a manual step, check for a reliable public control at the expected origin. Use [a one-shot manual return](handoff.md) to resume without a confirmation message. If an email contains a link to confirm, leave that link to the user. Only a separate notice of completed verification or a changed page can indicate that it is time to check again.

## The common sequence

Register before the producer can finish. Capture the response as a unit. Use a unique signal name, the original directory and an explicit deadline.

```sh
arm=$(agent-wake watch --target wait --until "$(($(date +%s)+3600))" signal "build-$(uuidgen)")
id=$(printf '%s' "$arm" | plutil -extract id raw -o - -)
gen=$(printf '%s' "$arm" | plutil -extract generation raw -o - -)
```

`armed` confirms registration. A fast source may already be `matched`. If a command fails, examine the saved watch before repeating anything.

On the producer side, you can adapt an existing script with a small shell function. Keep the primary command's status. Save its logs or output in the original job system. Pass only the ID and generation through your own private channel.

```sh
run_and_report() {
  local job_id="$1" job_gen="$2" rc=0 outcome=completed
  shift 2
  "$@" || rc=$?
  if [ "$rc" -ne 0 ]; then outcome=failed; fi
  if [ "$rc" -eq 130 ] || [ "$rc" -eq 143 ]; then outcome=interrupted; fi
  agent-wake emit "$job_id" --generation "$job_gen" --ending "$outcome" ||
    printf '%s\n' 'Delivery unconfirmed. Verify state before retrying the signal.' >&2
  return "$rc"
}
run_and_report "$id" "$gen" cargo test --release --locked
```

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

For a counter that **ends after ten distinct messages** register a verified account, chat and sender. The same option works with `mail` and `mail-set`.

```sh
agent-wake watch --target codex --stop-after 10 beeper \
  --account "$account" --chat "$room" --sender "$sender"
```

`--stop-after` enables single-message delivery for these sources. The limit starts at generation 1 and survives restarts. Confirm each event before running `rearm "$id" --generation "$gen"`. Keep the returned generation. The final match stops observation even before acknowledgement. Finish after handling it. A final `rearm` returns `finished` and discards any excess references. Check the original session for delivery. A queued turn can still be waiting for the client. A failed or uncertain delivery requires review.

For any other source use a limit of 1. For a human decision such as a supplier agreeing to a date, skip the numeric limit. Read the actual reply, then finish when the condition is satisfied. Stop any remaining watches dedicated solely to the same completed task. Keep unrelated work active.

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
| `blocked` | A member expired, needs its host, failed, was removed or changed generation during the wait. Review every slot, including existing matches. This state takes priority over `matched`. |

Only `matched` returns a successful process status. Invalid or stale references at startup fail before a group can be formed. Recreate the selection with the exact current generations after a rearm. The caller must remember the slot mapping privately. Finish unused alternatives only if their objective is also closed. A group never consumes results or cancels another caller's work. Direct session targets are ineligible because they already dispatch a turn.

## An export or download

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

For creation, deletion or replacement, including an empty marker, use `agent-wake watch --target wait file "$output"`. Transient changes can coalesce. Neither file adapter reads the file's contents.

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
```

Choose a single existing local conversation. The accepted harnesses are `codex`, `agy`, `agy-app`, `agy-ide`, `hermes` and `claude`. Claude requires the exact project transcript under the user's home, ending in `projects/<project>/<session-id>.jsonl`. The index or transcript must already exist. Check the source right after registration if the turn may have finished during setup. Intermediate tool calls do not qualify. Review `ending` and the real result. A completed turn can still contain a refusal or a failed task.

To chain clients, replace `--target wait` with the destination and an exact `--session`. Keep producer and consumer separate. Direct cycles are checked on registration and rearm. Avoid indirect feedback through custom scripts or chat replies. Only a previously authorized task may continue.

## A usage threshold

```sh
agent-wake watch --target wait --until "$deadline" codex-usage --thread "$thread" --percent 99
```

The source observes new core five-hour or weekly usage metadata in one Codex thread. A quiet thread may see no fresh samples even if the account is used elsewhere. Check the provider's current values immediately after registration and again on a match. Missing windows never count as a reset. After rearming, the high state must clear before another crossing. This feature performs no purchase, account change or reset. Consult the [provider's reset rules](https://help.openai.com/en/articles/20001498-how-resets-work-in-codex).

## When a schedule still helps

Keep an explicit deadline, a daily summary or a broad reconciliation sweep when that is the user's goal. A source must leave an observable local trace and a client must be able to resume. Prefer one event watch for a specific result. A parallel timer for the same result can cause duplicate replies.
