# Keep routine events out of a chat

A normal Codex desktop turn can display both commentary and the final answer. A heartbeat's silence token is ordinary text there. Once the client owns a turn, filtering its final line cannot undo earlier updates. Agent Wake decides locally **before** entering a client queue. It leaves the existing conversation and its history alone.

## Review one Mail rule

Use this for recurring direct delivery to Codex, Antigravity CLI or Hermes. Keep the default of forwarding every unfamiliar item. First check the user's request, the correct account, the watch ID, generation and the actual notice in the original source. Only exclude notices the user regards as routine.

Suppose the user wants decisions on an application and has excluded automatic subscription receipts. In this watch you have checked a reference in `cursor.matches`. Its exact sender and subject identify only that receipt. Use that reference as `row`, never the subject, a message body or an address.

```sh
agent-wake show "$id"
agent-wake quiet "$id" --generation "$gen" --exact "$row"
# Review the proposed rule count and scope before committing.
agent-wake quiet "$id" --generation "$gen" --exact "$row" --apply
agent-wake quiet "$id" --generation "$gen"
```

- The first call with `--exact` is a read-only preview. Repeating the same change is idempotent. The reference must resolve to a non-deleted message in the same account and selected folders, match the original predicate and identify a recent observation. Only the last 128 distinct identities are retained. Recheck the watch if its state changed during review.
- `--exact` matches the full, trimmed, case-sensitive subject and the same sender address with ASCII case folding. `--topic` is broader. For example, learning `Digest notice: Monday` will also exclude `Digest notice: Tuesday` from that sender. It requires a fixed heading before the first colon and a nonempty suffix. A reply with an added prefix will still pass. Use this only when **every** issue of that topic is out of scope. Do not use common reply threads, human messages or subjects shared by confirmations and decisions.
- Repeat either option for multiple references, up to 32 rules per watch. Each rule is a local fingerprint. There are no wildcards or content-based instructions. A malformed subject or an unknown template passes through if the original watch matches.
- Edit an armed, undelivered watch from the authorized Mail host, or a queued or resumed watch before rearming. Configuration preserves the generation and does not remove an item already queued. During a cold model turn, complete the normal rearm first and verify the current generation. A running dedicated reader uses a fixed snapshot. Reattach from a permitted host before changing an active reader's policy.
- `agent-wake quiet "$id" --generation "$gen" --clear --apply` removes all the watch's rules and retains its counters. Future matching notices can wake the client again. Review the original mailbox directly for any earlier messages. To switch to counting, finish the old watch and register a separate one at the verified checkpoint.

## What reaches the client

| Arrival | Local result | Client delivery |
| --- | --- | --- |
| Copy already seen in another folder | Deduplicated within the recent window | None |
| Two recognized notices together | Increase the skipped count by two and advance one generation, still armed | None |
| One recognized notice and one new decision | Record one skipped and one forwarded in the same generation | One delivery for the decision |
| Unfamiliar subject or different sender matching the watch | Normal handling | Normal delivery |
| Dedicated reader with no routine support | Keep the rules, mark the watch `unfiltered` | Forward every original match |

A silent batch updates the checkpoint, generation and counters in one state replacement. No assistant, extra heartbeat, placeholder or message deletion is involved. A full page is followed by a fresh read so the next page can still deliver. In mixed batches the handler checks only the remaining `cursor.matches` and follows the original termination condition. Avoid posting progress or control tokens. If the requested outcome is complete use `finish`. If the watch is still needed use `rearm`. Pass the verified generation to either command. A silent generation needs neither command.

Use `show` for `cursor.quiet` with totals and the last 16 decisions, each with a timestamp, skipped count and forwarded count. `list` reports a summary without rule hashes. No body, address or subject is added to the rule record. Existing selectors and scope data remain private. Fingerprints do not provide secrecy against guessing. When the dedicated helper is needed, check `reader-check` for routine support and `doctor` for `unfiltered`. [Mail access and recovery](operations.md#optional-mail-reader) describe the consent boundary.

## Let a local producer classify a signal

A trusted local job that has already determined an intermediate result is routine can acknowledge its own signal without starting a turn.

```sh
agent-wake emit "$id" --generation "$gen" --routine
agent-wake show "$id"
# Use the newly confirmed generation for the next real outcome.
agent-wake emit "$id" --generation "$next" --ending completed
```

This path requires an armed recurring direct `signal`. A stale producer cannot advance a second time. Keep errors, interruptions and terminal results explicit. Both forms of suppression reject local `wait` consumers, fixed delivery counts and per-message counting. A normal signal works unchanged. Once routine handling is in use, supply the generation on subsequent signals and lifecycle commands.

## Repeat the desktop check

From `service/` on macOS with the Codex CLI installed, leave a single Apple Mail process running for the observer lifetime check. This opt-in test creates a synthetic SQLite index, an isolated Codex profile and a loopback responder. It neither reads the live Mail index nor contacts a hosted model.

```sh
sh packaging/timeout.sh 110 cargo test --release --locked --features mail-tests \
  --test codex quiet:: -- --ignored --test-threads=1
```

The first scripted turn deliberately records a progress message and a literal heartbeat token. The test then learns two rules, verifies an unchanged transcript across the next silent generation, restarts the listener and checks that a mixed batch yields exactly one useful final answer. It verifies the persisted client transcript. Window styling and the appearance of past messages are outside this test.
