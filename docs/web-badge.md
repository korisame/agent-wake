# Wait for an inbox counter

Use this source when an authorized web inbox updates a single accessible counter and you cannot rely on a native message event. A rise requests an inbox review. It can include unrelated conversations, and a simultaneous read can hide an arrival. Prefer a message index when you need every message.

## Choose the page

1. Use a trusted host that already has macOS Accessibility access. Check the account, recent messages, browser process and window. Review existing unread items before arming.
2. Keep the inbox selected in a window of its own. Another window can have focus. Avoid leaving a conversation selected if the site marks arrivals as read immediately.
3. Identify the exact public label, role, HTTPS origin and public path. For a toggle named `Unread 3`, use `--label Unread --role toggle`. The other roles are `button` and `tab`. Use the accessible name in the site's current language. A bare label counts as zero. A number needs a space before it and up to six decimal digits. A saturated display such as `99+` is unsuitable.
4. Use public selectors only. The path starts with a slash and uses ASCII letters, digits, slash, dot, underscore, hyphen or tilde. Omit query parameters and fragments. An inbox whose identity depends on these, or whose path contains confidential data, needs another source.

Some inboxes replace the number with a dot when no conversation is open. If the same count also appears in the public document title, add `--title-label 'New mail'` for a title such as `【3】New mail`. The reader compares the whole label after a single bracketed number. It understands `[3]`, `(3)`, `【3】` and cyclic rotations of the same title. An exact title with a count takes precedence. Otherwise the reader uses the numeric control. Verify the two indicators mean the same thing before using this option. Omit it for titles containing names or message previews.

With `--title-label` a bare control can mean the site is still synchronizing. This pauses observation and preserves the previous count until a number returns. Only an explicit zero in the control or the matching title resets the count to zero. If a site never displays zero, clearing the inbox can leave a pause that hides the next arrival. Reconcile any pending items and verify the new baseline before relying on the watch.

For sites where a verified empty inbox shows both an unnumbered link and an unnumbered public title, `--zero-on-bare-link` allows that exact pair to establish zero. It requires `--role link` and `--title-label`. A missing label or different title does not qualify. Opt in only after observing a fully synchronized empty state. A site that temporarily presents the same pair during a reload can cause a false reset. See the [Instagram web app example](inboxes.md#instagram-web-app).

## Register once

In this example the selected page is the only window at the example origin and path. Replace every selector with verified values. Omit `--unique-window` to start from the focused window instead. Use the PID of the chosen browser.

```sh
pid=$(pgrep -x Safari)
set -- --pid "$pid" --unique-window --origin https://example.org \
  --path /messages/inbox --role toggle --label Unread
agent-wake web-badge-check "$@"
```

Verify that the returned count matches the visible counter. This check leaves no watch. For a caller that stays open, register and confirm the reader, generation and `counter_available`.

```sh
arm=$(agent-wake watch --target wait web-badge "$@")
id=$(printf '%s' "$arm" | plutil -extract id raw -o - -)
gen=$(printf '%s' "$arm" | plutil -extract generation raw -o - -)
agent-wake show "$id"
agent-wake await "$id" --generation "$gen" --timeout 3600
```

Use `--target codex` instead of `--target wait` for direct return to an already verified Codex session. Add an absolute `--until` before the source to set a deadline. A caller timeout leaves the watch registered.

In [direct mode](clients.md#codex-desktop-and-cli), add `--codex-idle-only` to `watch --target codex` to keep the event with Agent Wake while the thread is occupied. The same option on `rearm` requires the original session and generation. An existing foreground waiter still receives the event directly. Otherwise Agent Wake retries only delivery for up to twelve minutes, bounded by the watch deadline. A result marked `needs_host` still requires review. Both fork modes already avoid queued skills.

## Resume an inbox after sign-in

If a dedicated inbox redirects to a separate, verified sign-in origin, add `--login-origin` and `--unique-window` to both commands. Use an identifiable browser tab or a dedicated Safari web app. Verify the app, account and public control before relying on the watch.

```sh
set -- --pid "$pid" --unique-window --origin https://messages.example.org \
  --path /inbox --role toggle --label Unread \
  --login-origin https://login.example.org
agent-wake web-badge-check "$@"
agent-wake watch --target codex --codex-idle-only web-badge "$@"
```

The preview must identify one eligible view across both origins. The pin is a `tab` or the original `web-app-window` of the system Safari web app process. The latter survives document changes inside that window. Other tabless windows are unsupported. The reader never follows a replacement process. It compares only the top-level origin on the sign-in page. An in-page dialog, another window or a sign-in flow that stays on the inbox origin cannot be detected this way.

Check `access` on the receipt or `cursor.badge.access` in `show`. Use the same ID and exact generation for each transition.

| State | What to do |
| --- | --- |
| `login_required` | A redirect persisted for three seconds. Verify the interruption and run `agent-wake rearm "$id" --generation "$gen"` without a count. The first read catches a return during delivery. |
| `waiting_for_inbox` | Check for an armed reader. Ask once to sign in in the same window if still needed. Registration on the sign-in page starts here, with a null count. The last known number, if any, stays private and unavailable. |
| `inbox_returned` | The public counter at the exact inbox origin and path remained stable for two seconds. Check the account and reconcile all activity over the gap, including already read items. Rearm after review. |
| `source_lost` | The original pin could not be recovered. Check the app and permissions. If authorized, verify and register a fresh pin in the original session, then finish the old result. A lost pin cannot be rearmed. |

These are requests for review. The return wakes even at zero or the same count. Use a public counter that can be read independently of an animated title. A title alone cannot signal a return. A missing control never establishes a login. Keep `--stop-after 1` off when both events are needed.

An interrupted inbox returns a nonzero `await` status and preserves the result even with `--finish`. Scoped waiters report the interruption as `unavailable`. The service reports active return readers separately in `doctor.waiting_for_inbox`. A waiting reader observes only the return, with message coverage suspended. Close the watch when the original task ends.

## When it changes

Read `show` and verify ID, generation, session and phase. Compare `cursor.badge.previous` and `cursor.badge.count`. Confirm the account and review all relevant activity since the last verified item, including messages already read. Track stable message references in the private case. Only the original task can authorize a reply or another action.

For another arrival, use `agent-wake rearm "$id" --generation "$gen"`. Keep the new generation. Use `finish` when done or `stop` to cancel. Verify removal with `list --all`.

### A message arrives during review

If the count drops as you read, you can pass the last confirmed count from the synchronized inbox. For example, the watch matched at four and you verified three after reviewing the relevant items.

```sh
agent-wake rearm "$id" --generation "$gen" --reviewed-count 3
agent-wake show "$id"
```

If the first stable reading is already four again, the new generation signals an increase from three. This option applies once, requires the current generation and only accepts a web count at or below the saved value. A higher number calls for another review. Passing a number below the actual count can cause a false wake. Never infer zero from a missing number or reuse a fixed count across reviews.

Compare the new receipt and cursor with the inbox before returning to the wait. An aggregate cannot detect every replacement, especially if an arrival and a read cancel each other out before you verify the lower number. Reconcile recent activity against the private case.

## Detect a frozen scrolling title

Use this option only after observing that a public title keeps scrolling for as long as its count is positive. On a static title it will produce a false alarm. It is off by default. A moving title alone cannot establish that a site is receiving new data.

Add `--title-idle-seconds 300` alongside `--title-label` at registration. To enable it after handling an event on an existing watch with a title selector, use the same ID and current generation.

```sh
agent-wake rearm "$id" --generation "$gen" --title-idle-seconds 300
agent-wake show "$id"
```

The limit accepts 30 to 3600 seconds and persists across rearms. On rearm only, zero disables it. While the last confirmed count is positive, the reader tracks the position of the verified count in memory. A repeated position, an unrelated page event and a missing label cannot extend the deadline. A confirmed count of zero suspends it. The existing event loop performs one final pinned check at expiry. A confirmed increase takes priority. No new reader, scheduled reload or periodic inbox check is involved.

The health event sets `counter_stalled: true` and `counter_available: false` in a receipt. Inspect `cursor.badge.stalled` in `show`. The retained number is the last known count and `previous` is absent. `await` returns a nonzero status and preserves the event even with `--finish`. A foreground `listen` reports `stalled` and exits unsuccessfully. For session delivery, the same private case is resumed for review.

A scoped MCP call reports `unavailable` for that slot. With `await-set` or `mcp-set` the group reports `blocked`, even when another slot matched. Use `show` locally to verify why. The health check counts outstanding receipts under `stalled_web_badges`. The dashboard keeps them in **Needs review** until they are handled.

Reconcile the correct inbox and verify that the page is synchronized before rearming. If the site has stopped scrolling by design, disable the option. Repeatedly rearming a frozen page can cause redundant reviews.

If you set `--stop-after 1`, a health event uses that one delivery. Acknowledging it with `rearm` returns `finished`. Confirm the original objective separately and register a new watch if you still need it.

## Visibility and recovery

The reader subscribes to native Accessibility events before comparing the current state with its saved count. When a binding first becomes available or returns from a pause, the reader validates it once more after two seconds. This catches label changes during setup even when the browser omits a notification. It does not start a polling loop. The reader coalesces changes, confirms an increase for at least half a second and waits two seconds before lowering its baseline. A burst can produce one wake. It never opens a page, reloads a site, reads a browser profile or requests notification forwarding. State contains counts, comparison fingerprints and technical references. Predictable fingerprints can be guessed. Keep state and command history private.

Switching tabs, navigating away or losing the control can suspend coverage. Inspect `cursor.badge.available` and `doctor`'s `paused_web_badges`. A pause preserves the last count. On an interrupted local read the reader makes bounded reconnection attempts against the saved browser process, login, window and tab or document. A closed browser or missing original pin needs review. Use `recover` from an authorized host only when the same pin is still valid. For a closed tab in the same browser, see the reviewed replacement procedure below. Otherwise reconcile the inbox before replacing the registration.

After an interrupted read the observer retries after 2, 6, 20 and 60 seconds. If a failed read still takes at least 350 milliseconds, two additional delays of 90 and 180 seconds are available. Each requires another slow failure, the same browser instance and valid access. The existing deadline still applies. Normal operation has no periodic check.

If the next retry falls beyond the command's verification window, the command can return a `retrying` receipt and a nonzero exit status. Keep the ID and generation. Inspect `show` for `armed` and an available count or for a new result. Reconcile any arrivals during the gap before relying on the watch. Avoid a second registration.

The page must remain synchronized and the Mac must be awake for live observation. Some sites suppress updates in background windows or omit accessibility events. A frozen page can still display a valid counter. Test a real arrival before relying on coverage. The reader cannot reconstruct a count which rose and fell while the page or host was unavailable.

### Replace a closed tab in the same browser

Ordinary recovery never switches tabs. For a Codex web counter registered with `--unique-window`, the original session can review a replacement after the watch reaches `needs_host`. Reopen the intended inbox in one dedicated window. Verify the account, reconcile recent activity against the last handled message and check that the counter has finished synchronizing. A moving title alone is insufficient.

```sh
agent-wake rebind-web "$id" --generation "$gen"
```

The preview is read-only. Check its ID, generation and `count` against the verified inbox. Keep the private `confirm` value in a local variable. Apply only after review.

```sh
agent-wake rebind-web "$id" --generation "$gen" --confirm "$fingerprint"
agent-wake show "$id"
agent-wake doctor
```

Both steps require the same browser process and a single selection matching the saved origin, path and counter. A changed page, count, watch, competing binding or expired deadline invalidates confirmation. The reader keeps the ID, generation, destination and deadline. Its baseline is the smaller of the saved and reviewed counts. A rise can therefore deliver an event immediately. Check for that result before waiting again. If the original tab still exists, use `recover`. For another browser process, verify the backlog before replacing the watch. No browser handoff or already delivered event can be rebound.

## Reproduce the local test

From `service/`, use a running Safari, an authorized Accessibility host and an installed Codex CLI. The optional test uses a disposable local Codex home, a loopback page and a simulated model. With the following option, open the printed URL in a dedicated Safari window and close it after the test. Without it, the existing [Safari test harness](handoff.md#reproduce-the-browser-tests) manages a disposable window.

```sh
AGENT_WAKE_TEST_OPEN_MANUALLY=1 cargo test --locked --release \
  --features browser-tests --test codex browser::web_badge_arrival_rearm_and_delivery \
  -- --ignored --nocapture --test-threads=1
```

The test checks scoped matching, ambiguity, a slow sync, a lower baseline, a burst, rearm, cancellation, listener restart and delivery to the original isolated Codex thread. It exercises both a rotated title with a hidden control count and a name change during registration without a title change. A later change with no native event may remain undetected until the next browser event.
