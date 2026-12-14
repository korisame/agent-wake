# Wait for a reply on macOS

Choose the narrowest source the Mac can actually observe. Start with the exact account and conversation. If you only have an app counter or a notification, use it to decide **when to look**. It cannot tell you who wrote, what they said or whether a task was approved. An alert never authorizes a reply.

| Situation | First choice | What was exercised |
| --- | --- | --- |
| Existing one-to-one chat in WhatsApp for Mac | `whatsapp` | Live inbound delivery, including a delayed local record. The app notification also arrived. |
| Telegram Lite with an unread total in the window title | `window-badge` | A live title increase, duplicate registration and one-shot close. The separate Telegram for macOS build needs its own check. |
| Instagram inbox in a Safari web app | `web-badge` | A live unread increase from zero. The optional empty-link rule also has a repeatable Safari test on a local page. |
| Outlook mailbox also synchronized into Apple Mail | `mail` or `mail-set` | Live Exchange delivery to a matched physical mailbox, verified against the message. |
| Outlook for Mac alone | `app-alert` or a separate producer | The installed app had a retained delivery. The live test with Outlook closed produced no new alert. No claim of direct Outlook inbox access. |
| Multiple networks or a room with a specific sender | [`beeper`](recipes.md#a-synced-message) | Requires a connected, synchronized Beeper Desktop account. The other routes above work independently. |

These are individual observations on macOS. App updates, notification settings, synchronization, language and permissions can change the result. Run a controlled test with your own accounts before depending on a source. Overlapping sources for the same event can wake twice. Use one primary route.

## WhatsApp for Mac

Use an existing direct chat on the Mac and verify the signed-in receiving account. Supply the other person's international number, including country code, without separators. The optional leading `+` is accepted. Set `phone` privately in the shell. Avoid putting a real number in shell history.

```sh
AGENT_WAKE_WHATSAPP_PHONE="$phone" agent-wake listen --timeout 0 whatsapp
mark=$(agent-wake mark whatsapp)
AGENT_WAKE_WHATSAPP_PHONE="$phone" agent-wake watch \
  --target wait --until "$deadline" --after "$mark" --stop-after 1 whatsapp
```

Take a fresh mark just before the action likely to cause a reply. Register before that action if possible. Without `--after`, the current committed message index becomes the baseline. Store the returned ID and generation. Wait with `agent-wake await "$id" --generation "$gen" --timeout 600`. Verify the conversation and then `finish`. To count individual messages use [a delivery limit](recipes.md#stopping-at-the-goal) and rearm after each verified item.

This adapter reads local, version-dependent WhatsApp metadata. It resolves one existing chat, accepts inbound rows for that peer and deduplicates their identifiers. It does not select message bodies or attachments. The number supplied via the environment is still visible to a sufficiently privileged local process. Agent Wake replaces the selector with a fingerprint before saving the watch. Protect the local IDs and fingerprints as private data.

The Mac must synchronize the chat. There is no remote WhatsApp connection. Group chats, ambiguous identities and unavailable indexes need another route. A bounded overlap of 64 row numbers covers common late updates to newly inserted messages. Large backfills and changes outside that overlap can still be missed. Confirm the real history on wake.

## Telegram

Use Activity Monitor to identify the running app process. Check that a single window has a public title such as `Telegram (3)` and that the number changes when an unread message arrives. Use the exact title **without** the number. Do not use a person's name or a message preview.

```sh
agent-wake listen --timeout 0 window-badge --pid "$pid" --label Telegram
agent-wake watch --target wait --until "$deadline" --stop-after 1 \
  window-badge --pid "$pid" --label Telegram
```

Compare the preflight count to the visible title. This read-only source needs macOS Accessibility for the invoking host. It pins the process instance and selected window. An unnumbered exact title means zero. The app must expose title-change events. Closing, replacing or hiding the relevant window can interrupt observation. Recheck the original account before registering a replacement.

This is an aggregate count. Reading in another client, a muted conversation or a second message in the same already-unread chat may leave it unchanged. It cannot reliably count individual messages. The Telegram Lite test used the title because macOS banners were not a dependable signal on that Mac.

## Instagram web app

Open the intended profile in its own Safari web app, sign in manually and open the inbox. Use the web app process ID. Confirm the account, public inbox path, accessible link text and exact page title. These selectors are an example from an Italian interface. Labels can differ by account and locale.

```sh
(
  set -eu
  set -- --pid "$pid" --unique-window --origin https://www.instagram.com \
    --path /direct/inbox/ --role link --label 'Messaggi' \
    --title-label 'Instagram • Messaggi' --zero-on-bare-link
  agent-wake web-badge-check "$@"
)
```

Read the returned counter. If it agrees with the actual inbox, repeat the same selectors with `agent-wake watch --target wait --until "$deadline" web-badge "$@"` **inside** the subshell. Leave the selected inbox available. `--zero-on-bare-link` is an opt-in for a verified empty inbox where both the link and page title omit the number. Omit it if the site temporarily shows the same state while loading. A missing or different title must never establish an empty inbox.

See [web counter behavior](web-badge.md) for limitations and safe recovery. Check the inbox and separate request queues after a signal. The inbox counter may cover only one queue. This workflow needs no login cookie, private browser database or JavaScript injected into the site.

## Outlook and Exchange

For exact filtering, use the same receiving account synchronized with Apple Mail. Verify it appears under `agent-wake mailboxes` and select the actual receiving folder. A server rule may move mail away from the Inbox.

```sh
agent-wake mailboxes
mark=$(agent-wake mark mail)
agent-wake watch --target wait --until "$deadline" --after "$mark" \
  mail --mailbox "$folder" --from "$sender"
```

To watch several physical folders in one account, see [`mail-set`](recipes.md#an-email-label-or-group-of-folders). For access after login, see the [Mail Reader instructions](operations.md). Outlook can remain closed for this route. Mail must continue receiving the account. Verify the original message before taking action. Do not watch the same mailbox through two clients.

If your organization permits only Outlook, try the notification check below while Outlook is running. A successful check cannot prove the next banner will be recorded. Another option is a [one-time marker from Power Automate and OneDrive for Business](markers.md#outlook-without-apple-mail). This requires separate permissions and testing in your tenant. Agent Wake creates no cloud flow, Graph subscription or public endpoint.

## macOS notifications

Check one exact bundle before relying on it. The shortcuts `outlook`, `whatsapp`, `telegram` and `telegram-lite` address different application IDs. A full installed `.app` path also works for identifying a Safari web app. You can supply a bundle identifier directly.

```sh
agent-wake alert-check --app outlook
agent-wake listen --timeout 180 app-alert --app outlook
```

`registered` means the app has an entry in a recognized local delivery index. `recent_deliveries` counts retained entries up to the displayed sample limit, and `last_delivery` is in Unix seconds when available. Start a foreground wait before a controlled test delivery. If it matches, use `agent-wake watch --target wait --until "$deadline" app-alert --app outlook` for a durable hint.

The reader selects app identities, delivery timestamps and UUIDs from a private, version-dependent macOS index. It never selects the notification payload. Focus, app settings, foreground activity, retention and OS changes can suppress or remove entries. A burst can generate a single hint. Tests with Telegram Lite and the Instagram web app required the visible counter routes above. A timeout is inconclusive.

## Permissions and recovery

- A preflight failure means the host cannot currently verify the source. Check the app, account, permissions and client version. Prefer an accessible source over a broad permission grant. Do not grant the dashboard access to chats or mail.
- Check `agent-wake doctor` and the original source after login. Recover a paused reader with `agent-wake recover "$id"` only after confirming the binding. An app restart can invalidate a window or PID. Review any gap and replace a stale watch intentionally.
- Keep deadlines finite. Stop when the expected reply has been verified. A timeout, muted thread, unchanged badge or missing local row never proves that no reply arrived.
