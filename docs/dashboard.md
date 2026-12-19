# Agent Wake dashboard

A small AppKit window for macOS 14 or later. Use it to see what is waiting, check a delivery or stop one pending watch. The menu bar icon is optional. The app uses the same local state as the CLI.

![Example of the light dashboard with eight synthetic watches and local names enabled](dashboard.png)

## Install or update

Install the CLI from the same checkout first. For an existing service follow the [upgrade procedure](operations.md#upgrade-and-remove). From `service/` run the following as the current user.

```sh
sh packaging/dashboard.sh install
open "$HOME/Applications/Agent Wake.app"
```

The installer builds the app using the local Swift compiler and signs it locally. It verifies the contents of the installed bundle before replacing anything. An unmanaged application, a modified file or a symbolic link stops installation. Quit the dashboard before updating it. The listener can keep working during a dashboard-only update.

Installing the app enables a bounded local archive on the first install. An existing pause is respected. No login item, network endpoint, model connection or message permission is added.

## Choose a language

Agent Wake follows your preferred languages on macOS and falls back to English. For a different language in this app alone, go to **System Settings → General → Language & Region → Applications**. Add Agent Wake or select its existing entry, choose a language and reopen the app. [Apple’s language settings guide](https://support.apple.com/guide/mac-help/change-the-system-language-mh26684/mac) covers the system controls.

The window, menu bar, search prompts, file controls, confirmation dialogs and accessibility labels use the same language. Available choices are English, Italiano, Español, Français, Deutsch, Português (Brasil), Türkçe, 日本語, 한국어, 简体中文 and 繁體中文. Agent Wake bundles the translations for offline use. Your labels, IDs, command names and JSON fields stay unchanged.

If you have a temporary file watch running, let it finish before quitting. Saved watches continue during a language change.

## Read the window

| Section | What it shows |
| --- | --- |
| Active | Registered watches, including ones waiting for permission, retrying or being delivered. The listening count includes only armed watches. |
| Needs review | Readers needing attention, uncertain or failed outcomes, overdue work and unconfirmed deliveries. A queued result can still be waiting for its client. |
| History | Outstanding local results plus a short record of closed, stopped and rearmed generations, when recorded. |

Select a source on the left. Click a row to see its route, cycle, timestamps, deadline and relevant next step. **Copy ID** puts the full watch ID on the system clipboard. Treat it as private. The same watch may appear in more than one section. A process can be idle when no pending work remains.

Use ⌘1, ⌘2 or ⌘3 to change sections, ⌘F to search and ⌘R to refresh. App changes refresh the view from local filesystem events. An in-memory timer updates a deadline or a review threshold only when it is due. The dashboard never polls an inbox or invokes a model.

Enable **Menu bar icon** to keep a small status item after closing the window. Its menu shows counts and lets you reopen a section. Turn the switch off to return to window-only use. Closing the last window then exits the app. ⌘Q always quits the dashboard. Neither action stops any watch.

A [stalled scrolling title](web-badge.md#detect-a-frozen-scrolling-title) appears under **Needs review**. Check the inbox directly before rearming. The last known number might be out of date.

For [inboxes with sign-in detection](web-badge.md#resume-an-inbox-after-sign-in), **Sign-in required** indicates a confirmed redirect. **Waiting for sign-in** means the reader is listening for the inbox in the same window. Leave that inbox open after signing in. **Inbox available** confirms the return even if the unread count stayed the same. If you see **Window lost**, check the original browser before registering a replacement. The dashboard receives only the access state. It does not record sign-in details.

### Start with just the menu bar

With the app closed, start the status item without loading a window or showing a Dock icon.

```sh
open -g "$HOME/Applications/Agent Wake.app" --args --menu-bar
```

Choose a section from the icon or open the app normally to show the window. This launch option applies to that session and leaves the saved switch unchanged. The menu shows counts only. Quit the dashboard from its menu when you finish.

### Wait for a download or export

After installation you can try a temporary wait without a terminal, account or model.

1. Choose **File → Wait for a file…** (⌘N) or use the folder button. Select a small local folder, a final extension such as `pdf` or `csv`, and a time limit. The default is one hour. You can type an extension.
2. Wait for **Listening** in the banner before starting the download or export. The first new, nonempty matching file that stays unchanged for 1.5 seconds ends the wait. Existing files and subfolders are ignored. Prefer a dedicated folder when other downloads might match.
3. Check the result. **Show in Finder** selects the path without opening the file. A pause between writes can look like a complete file, and the path may have changed since detection. Verify the file before you use it. For strict size and checksum checks, use an [artifact watch](recipes.md#an-export-or-download).

The app shows one temporary wait above the saved list. The Dock and optional menu bar indicate a result. Other warnings take priority in the menu bar. **Stop** cancels the wait without interrupting any transfer. If the menu bar icon is enabled, closing the window keeps listening. Quitting the dashboard always ends this temporary wait. Use a [saved arrival watch](recipes.md#an-unknown-filename) to survive logout or resume an agent.

The app runs one local `listen` process while waiting. The dashboard counts this wait as active until it ends. It never appears in the CLI's saved list or Agent Wake history. The folder and extension are visible to programs that can inspect its arguments. The matched path stays in memory until you dismiss the result or quit. The menu shows status only. macOS may remember folders selected in its standard chooser.

### Ask the task to check again

If a person is working in another app or on a phone and there is no reliable return event, register a separate, one-time check-in. Prefer [automatic return](handoff.md) when the page has a reliable public control. Choose exactly one route.

```sh
agent-wake watch --target wait check-in device-setup
```

Save the ID and generation. For a waiting terminal use `agent-wake await "$id" --generation "$gen" --timeout 1800`. For a supported agent use the [original session as the target](clients.md) at registration instead. Tell the person the short ID and what to do. The label is local. Use at most 64 ASCII letters, digits, hyphens or underscores, starting with a letter or digit.

After the manual step, open the matching **Your turn** row, choose **Request a recheck…**, verify the ID and destination, then confirm. Cancel is the default. The same user can also submit the signal in Terminal.

```sh
agent-wake check-in "$id" --generation "$gen"
```

The original task can now check the real account and outcome. Finish the watch after verification. A check-in never grants permission, completes a browser challenge, or proves that a person was present. Other programs running as this user can also submit it. A direct agent target may start a model turn under that client's billing policy.

Check-ins expire after 30 minutes by default. Set `--until` before `check-in` for a shorter or longer wait, up to one day. Only this specific source accepts a manual signal. A duplicate click cannot send a second event. A stopped or expired watch cannot be reopened with an old ID.

### Stop one watch

Open a pending row, choose **Stop…**, check the source, short ID and cycle, then confirm. Cancel is the default. The command checks the same generation under the state lock and refuses an event that has already matched or entered delivery. A stale window cannot silently cancel a later cycle. The dashboard refreshes after the request.

```sh
agent-wake stop "$id" --generation "$gen" --pending-only
```

Stopping monitoring leaves the underlying process, download and conversations alone. For a delivered result, verify the source and [finish or rearm it from its original context](recipes.md#stopping-at-the-goal). The dashboard cannot resend or acknowledge a delivery.

## Privacy and retention

Names start hidden. The eye button reveals local case or check-in labels for current records when present. Hiding them clears the search field. The menu bar never lists names. An archived event has no label, address, phone number, conversation text, file path, model prompt or raw error. It can contain the watch ID, generation, source and target categories, outcome, filtered count and timestamps. Those details can still reveal patterns of activity.

The dashboard invokes the installed CLI to obtain a small status projection. You can inspect the same data from a terminal.

```sh
agent-wake dashboard
agent-wake dashboard --names
```

The optional archive is `~/Library/Application Support/Agent Wake/dashboard-history.json`. At most 100 closures and rearms are retained, newest first. It cannot reconstruct events removed before recording began. An unavailable archive never prevents a watch from completing. The regular results directory has its own [state and retention rules](operations.md#states).

Use the **…** menu to pause recording, resume it or clear saved entries. The equivalent CLI commands work even if the dashboard is closed.

```sh
agent-wake dashboard --history pause
agent-wake dashboard --history enable
agent-wake dashboard --history clear
```

Pausing keeps earlier entries. Clearing erases the archive and leaves the recording setting unchanged. Current watches and outstanding results remain available. Foreground `listen` calls create no saved entry and do not appear here.

## Remove

Quit the dashboard. From `service/` run `sh packaging/dashboard.sh uninstall` before removing the main CLI. This removes the managed app and pauses recording when the CLI is available. The private archive and preferences remain. Use the clear command above if you also intend to erase the saved archive. The optional Mail Reader is a separate app with separate consent.
