# Resume after a manual browser step

Ask once. A person completes the step in their browser. A new public control on the expected page wakes the original session. The assistant checks the account and outcome before continuing the authorized task.

For example, a user signs in while an export is blocked. The original tab returns to the project and shows **Open project**. Agent Wake observes that button. It never clicks it.

## Choose the return condition

| Situation | Good evidence to recheck | Insufficient evidence |
| --- | --- | --- |
| Sign-in or single sign-on | A specific new button or heading at the expected application origin in the original tab | A closed sign-in dialog or any redirect |
| A person completes a CAPTCHA | A previously disabled, unique submit button becomes enabled, or a known next step appears | A challenge frame disappears |
| Email confirmation on another device | The original page updates to show a specific verified state, or the official service separately sends a reliable notice of completed verification | A verification link, one-time code, generic receipt or a different tab |
| A portal later decides a case | A scoped [Mail notification](recipes.md) followed by an official status check | A submitted form, silence or an unchanged tab |

Use ordinary browser callbacks when they already meet the need. If there is no trusted return condition, keep the manual handback. A separate [dashboard check-in](dashboard.md#ask-the-task-to-check-again) can ask the original task to recheck without a chat message. A check-in cannot satisfy a browser watch or take control back from a person. Never arm a guess based on arbitrary page text.

## Before asking the person

1. Confirm the original task, trusted service, browser process, account context, selected window and tab. Keep the browser's normal human takeover and consent flow. Do not access a browser while its controlling interface requires you to wait for a manual return.
2. Use a trusted host with [macOS Accessibility access](https://support.apple.com/en-ie/guide/mac-help/mh43185/27/mac/27). The CLI [checks access](https://developer.apple.com/documentation/applicationservices/1460720-axisprocesstrusted) without asking for it. Never enable a permission on someone's behalf. The Mail Reader has no role in this check.
3. Set `pid` to the verified process ID, `origin` to the exact HTTPS origin without a path, and `control` to the public accessible name of one specific button. These are command arguments. Do not supply credentials, private names, tokens, addresses, codes or verification URLs.

The following example uses a local caller in the same shell. Replace the sample origin and button. If multiple Safari processes exist, select the verified browser PID yourself. The preflight is a read. Only `watch` opens a listener.

```sh
set -eu
pid=$(pgrep -x Safari)
origin='https://app.example.org'
control='Open project'
agent-wake handoff-check --pid "$pid" --origin "$origin" --ready "$control"
arm=$(agent-wake watch --target wait handoff \
  --pid "$pid" --origin "$origin" --ready "$control")
id=$(printf '%s' "$arm" | plutil -extract id raw -o - -)
gen=$(printf '%s' "$arm" | plutil -extract generation raw -o - -)
printf '%s\n' "$arm"
```

The preflight reports `waiting` and `observing: false`. A tab pin can follow navigation within that tab. A document pin is useful only while the same document remains available. If the control is already present, inspect the current state before considering another wait.

Verify `armed` and the reader in the registration. If the event already arrived, check the result now. Otherwise ask the person to complete just the human step, leaving the original tab open. For example, “Please sign in here. I’ll continue when Open project appears.” No reply is needed when the client can return automatically.

```sh
agent-wake await "$id" --generation "$gen" --timeout 1800
agent-wake handoff-verify "$id" --generation "$gen"
```

Check the actual account and the result on the trusted site with an authorized interface. Once the wait is resolved, run `agent-wake finish "$id" --generation "$gen"` and verify its absence from `list --all`. Continue only the previously authorized work. A return never authorizes a submission, purchase, payment, message or change of account.

## Match options

Use the same source arguments in the preflight and registration. Global watch options such as `--until` go before `handoff`.

| Option | Meaning |
| --- | --- |
| `--origin` | Exact return origin, including any nondefault port. No wildcard or subdomain matching. Plain HTTP is allowed only for `127.0.0.1` with an explicit test port. |
| `--from-origin` | A different, known starting origin for a redirect back to the application. Other origins cannot satisfy the return condition. Use a tab pin. |
| `--role button`, `link` or `heading` | Require one matching accessible role and name. Names are case sensitive with whitespace normalized. A button is the default. |
| `--pending` | Require this public button, link or heading at registration and its absence on return. This supplements the positive check. |
| `--when-enabled` | Start from a single, explicitly disabled button on the same origin and wait for an enabled button with the same name. A replacement control with that name can qualify. |
| `--unique-window` | Inspect selected tabs across the browser’s windows, failing on ambiguity. The default uses the browser's focused window. |
| `--reconcile-seconds 3` | Optional only for pages with unreliable events. Reinspect locally after 2–60 quiet seconds, in the same observer. The default is off. |

The native reader uses [Accessibility notifications](https://developer.apple.com/documentation/applicationservices/1462089-axobserveraddnotification). A structural event in the browser can prompt another read of the pinned view. It ignores notification payloads. It coalesces bursts and confirms the same candidate after at least half a second. Missing or ambiguous controls do not count. Public control names are inspected locally. Form values, nested web documents, challenge frames, cookies, screenshots and full URL strings are outside this reader's matching logic. The browser can still label controls with private data. The source persists fingerprints of the requested origins, labels and selection, plus the process identity and options. Fingerprints can be guessed. Protect state and shell history.

## Clients and recovery

- In a verified local Codex thread, replace `--target wait` with `--target codex` to return to that thread. Use the current `CODEX_THREAD_ID`. Verify the generation on receipt. A tool event or a skill queue entry can appear in the client history.
- In a client that can stay open, use `--target wait` with `await` or [scoped MCP](clients.md). A client that can only display text needs a separate authorized caller for verification. For the Antigravity CLI use its native receipt protocol. Preserve client-specific handback rules. A browser that requires the user to return control explicitly still requires that step.
- A handoff lasts 30 minutes by default. Set an absolute Unix deadline with `--until` for another duration up to 24 hours. One match ends observation. `await` timing out does not cancel a registration. `await --finish` rechecks the view and leaves an unconfirmed result available for review. Use separate verification when the account matters.
- Selecting another tab pauses inspection. Return to the original tab for a fresh check. If a required window, reader, document or browser instance is lost, review the task. Do not rebind after login or reboot. Finish or stop a live browser handoff before upgrading. Use `agent-wake stop "$id" --generation "$gen"` to cancel. Confirm `stopped` or `absent`. A one-shot handoff cannot be rearmed.
- A page may hide controls from Accessibility or omit change events. In local tests Safari reported in-place changes. Chromium missed some dynamic replacements. Prefer a native completion event if available. Otherwise use the explicit local reconciliation option only when appropriate. It does not reload a page, query the service or call a model. If the browser cannot expose the state, keep manual return.

## Reproduce the browser tests

For a background run, optionally reserve an empty Safari window containing only `about:blank`. Set `AGENT_WAKE_TEST_SAFARI_WINDOW` to that window's numeric ID for this test command only. The test rejects a nonempty window and restores the blank tab on completion. This option belongs to the opt-in tests. The installed listener never navigates a browser.

Use an already running Safari and an installed Codex CLI. The opt-in tests need Accessibility for the test host and permission for Apple Events to manage test windows. From `service/` run the following in a normal graphical session.

```sh
cargo test --release --locked --features browser-tests --test codex \
  browser:: -- --ignored --test-threads=1
```

The tests use disposable homes, unique loopback pages, the installed Codex executable and a simulated loopback model. They check a disabled button, a different starting origin, rejection of the same label at the wrong origin, stale results and a single tool event in the original conversation. They verify that the wake adds no user text to that test history. The tests close only their own unchanged Safari windows. No account login or real CAPTCHA is performed.
