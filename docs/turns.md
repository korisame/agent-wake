# Wake when another agent finishes

Use this when one agent is waiting on a specific task in a different session. For a build, download or file, prefer [the result itself](recipes.md) when it gives stronger evidence. A turn can end with a refusal, partial work or an error.

| Producer | Local source | What counts |
| --- | --- | --- |
| [Codex, Antigravity, Hermes or Claude Code](recipes.md#another-agent-finishes) | `turn` | A new terminal marker in the selected session |
| [Grok Build terminal](#grok-build) | `turn --harness grok` | A new `turn_ended` in one session's event log |
| [OpenCode CLI v1 or v2](#opencode) | `turn --harness opencode` | A completed assistant update in v1 or an idle outcome in v2 |
| [Gemini CLI](https://geminicli.com/docs/hooks/reference/) | [Native callback](#native-turn-hooks) | `AfterAgent` for the selected session |
| [GitHub Copilot CLI](https://docs.github.com/en/copilot/reference/hooks-reference) | [Native callback](#native-turn-hooks) | Main `agentStop` with `end_turn` for the selected session |

The observer never launches the producer or changes its provider. Use the producer's exact local session ID. Keep the producer, the waiting session and any direct target separate. Do not form cycles. Pick one delivery path per event.

## Grok Build

Use the UUID of an [existing session](https://docs.grok.com/build/features/sessions). Set `events` to its exact local `~/.grok/sessions/<project>/<uuid>/events.jsonl` path, including the project directory as stored. The CLI checks the directory and the session UUID. It does not search chat histories.

```sh
agent-wake listen --ready --timeout 1800 turn --harness grok \
  --from-session "$sid" --transcript "$events"
```

Wait for `listening`, then start the next turn in that session. Individual tool completions, phase changes and partial JSON lines do not qualify. The current log must exist and remain in place. If it rotates, inspect the original session before registering again.

## OpenCode

Select an existing local `ses_…` ID from the right project. The reader checks the standard `~/.local/share/opencode/opencode.db` file for the selected session. Custom data roots, cloud sessions, an empty history and unknown database formats are outside this adapter.

```sh
agent-wake listen --ready --timeout 1800 turn --harness opencode \
  --from-session "$sid"
```

The CLI uses a read-only SQLite connection. In v1 an assistant entry can say `stop` before the completion timestamp arrives. The observer waits for the timestamp, skips tool continuations and reports an explicit error as `failed`. In v2 a separate `idle` entry carries the outcome. The observer checks the database identity, session creation time and sequence. A detected reset or incompatible schema needs review.

For either client, use `watch --target wait --until "$deadline" --stop-after 2` in place of `listen --ready --timeout 1800` to save a wait for two turns. Set `deadline` to a future Unix timestamp. Inspect each result before rearming. If a turn could have ended before registration, check the session immediately. Existing history is the baseline.

## Native turn hooks

Use the [Gemini CLI hook configuration](https://geminicli.com/docs/hooks/writing-hooks/) or the [GitHub Copilot CLI hook configuration](https://docs.github.com/en/copilot/how-tos/copilot-cli/customize-copilot/use-hooks) when you control the producing profile. These hooks run a local command. Use a private, trusted profile. Avoid shared projects, automatic retries and other hooks that can block completion. A Copilot transcript can include `assistant.turn_end` after a tool call. An initial Gemini response can receive tools in a later update. Neither is a reliable final signal.

1. Start with the exact UUID of an existing producer session in `sid`. Choose one client. This example arms a single local wait with a deadline of 30 minutes.

```sh
client=gemini  # or copilot
deadline=$(($(date +%s) + 1800))
arm=$(agent-wake watch --target wait --until "$deadline" --stop-after 1 signal "turn-$(uuidgen)")
id=$(printf '%s' "$arm" | plutil -extract id raw -o - -)
gen=$(printf '%s' "$arm" | plutil -extract generation raw -o - -)
agent-wake turn-hook --client "$client" --from-session "$sid" \
  --id "$id" --generation "$gen" --config
```

2. Inspect the printed JSON. It contains a local executable path and private identifiers. Agent Wake writes no client settings. For Gemini, merge the new entry into `hooks.AfterAgent` in your private `~/.gemini/settings.json`. For Copilot, use a new private file under `~/.copilot/hooks/` and the generated `agentStop` format. Preserve existing hooks and settings. Never commit the fragment.
3. Reload the producing client as required and resume **the same session**. A new session has another ID. Let the next authorized task finish, then retrieve the saved result from the original waiting context.

```sh
agent-wake await "$id" --generation "$gen" --timeout 1800
```

4. Inspect the real task output. Remove only the temporary hook entry. After verifying the outcome, use `agent-wake finish "$id" --generation "$gen"`. If the experiment was cancelled, [stop the wait](recipes.md#stopping-at-the-goal). A client crash or provider error can prevent a hook from running. A timeout leaves the outcome unverified.

The handler reads at most 8 MiB plus a size check from standard input. Gemini can send a prompt and reply in the hook payload. Agent Wake ignores those fields and saves no payload. A valid callback returns an empty JSON object to the client. An unrelated session, subagent, retry, stale generation or repeated callback cannot deliver the same event twice. A local program with the same user's privileges can submit a signal. Always verify the producer before acting.

For several turns, set `--stop-after` to the intended count. After a verified event, use `rearm` with the current generation. If the result is `finished`, stop. Otherwise **regenerate and replace** the previous callback using the newly returned generation before starting the next turn. Keep the original deadline. A callback is tied to exactly one generation. A normal local producer using `emit` must also supply `--generation` for a counted signal.

## Verification scope

If the last counted result is `failed` or `interrupted`, automatic closure via `rearm` is refused. Review the result and run `finish` with the matching generation when you are done. Reaching the count cannot turn a failed task into a success.

The integration tests use disposable local accounts and synthetic input. The CLI exercises use fresh profiles, real clients and a local test model endpoint. No login, hosted inference or cloud session is required for those checks. Results describe the [versions tested](clients.md). Private transcript formats can change. Recheck your client after an upgrade.

Two successive turns were observed in each of the five CLI builds listed above, with a rearm between them and no remaining watches. A separate provider error produced a retained failure in Grok Build and OpenCode 1 and 2. Gemini CLI and Copilot CLI did not issue a successful callback on that error. Their watches stayed armed until explicitly stopped.
