# A private signal from another device

An Outlook cloud flow can report a new message even when Outlook is closed on the Mac. A phone can report a text message. A render farm can report an export. If both ends already share a folder, a small file can carry the signal. Agent Wake needs no cloud credentials or incoming network port.

**What was tested.** Local readers on macOS accepted a new, complete file at a specific path, rejected incorrect or incomplete data and returned once. The cloud workflows below are configuration examples. Test delivery with a harmless event on your own devices before relying on one. Sync can be delayed or unavailable. A marker is a reason to check the original source. It cannot prove who sent a message, whether the work succeeded or that an action was authorized.

## One event

1. Use a private folder accessible only to the two ends. Keep it downloaded on the Mac. Test that changes really reach Finder. Keep message text, subject lines, addresses, credentials and customer identifiers out of file names and contents.
2. Choose a new opaque name for **this wait only**. Use the same name on the producer. Have the producer save the five bytes `ready` as plain UTF-8 without a newline or byte-order mark. Disable the producer until the reader is ready.
3. In Terminal, set `folder` to the actual local folder. You can drag the folder from Finder after typing `folder=`. With the CLI installed, run the following commands.

```sh
marker="${folder:?Set folder to the local folder path}/$(uuidgen).txt"
digest=$(printf %s ready | shasum -a 256 | cut -d ' ' -f 1)
printf 'One-time file name  %s\n' "$(basename "$marker")"
agent-wake listen --ready --timeout 1800 artifact "$marker" \
  --quiet-ms 750 --bytes 5 --sha256 "$digest"
```

4. Once `listening` appears, enable the producer. On `matched`, reopen the original app and verify the event. An exit code of 124 means the local timeout expired. Other errors need investigation. A second delivery cannot trigger the same foreground command again.
5. Disable the temporary producer and remove only this test file once the original event is verified. For another wait use another name. For unattended delivery, follow the [saved artifact example](recipes.md#an-export-or-download) with the same checks and an explicit deadline. Protected sync folders may require a return to the authorized host after login.

**Local check.** To test without a cloud account, run `folder=$(mktemp -d)` and `printf '%s\n' "$folder"` first. In a second Terminal window, set `marker` to that folder path plus a slash and the printed one-time file name. Once listening, run `printf %s ready > "$marker"` in the second window. Remove the test file and the empty temporary directory after use. The [foreground tests](../service/tests/listen.rs) exercise this path with synthetic folders and temporary homes.

## Outlook without Apple Mail

Use this route only if your organization permits the relevant Microsoft connectors, sync and cloud processing. The cloud service handles the trigger data even when the local file is anonymous.

- In Power Automate use the Office 365 Outlook [new email trigger (V3)](https://learn.microsoft.com/en-us/power-automate/email-triggers). Select the intended account, folder and narrow filters. Leave attachments out. Avoid changing read status or forwarding mail.
- In OneDrive for Business select [Create file](https://learn.microsoft.com/en-us/connectors/onedriveforbusinessconnector/#create-file). Use the private folder, one-time file name and constant content above. Keep the folder [available on the Mac](https://support.microsoft.com/en-us/office/save-disk-space-with-onedrive-files-on-demand-for-mac-529f6d53-e572-4922-a585-e7a318c135f0). Keep a single purpose per folder.
- Start with a controlled test. Verify the received message and the local file separately. Some [connector configurations](https://learn.microsoft.com/en-us/connectors/office365/) can fire twice. Use the original message identifier when deciding whether something still needs handling. Check the flow history for conflicts, delays and failures.

## Shortcuts on iPhone or iPad

For a supported account in Mail or Messages, review Apple's [communication triggers](https://support.apple.com/en-bh/guide/shortcuts/apdd711f9dff/ios). Select the expected sender and the narrowest available condition. In the shortcut, create a constant text value, name the file and save it in a dedicated iCloud Drive folder. Keep trigger input out of the output. Use Finder's [Keep Downloaded](https://support.apple.com/en-gb/guide/mac-help/-mchl1a02d711/mac) on the Mac. Check whether the device requires confirmation or an unlock. This route does not read third-party chat apps.

## Several events

If the producer must run continuously, use a different opaque file for each event and [`arrival` with a dedicated folder](recipes.md#an-unknown-filename). A constant prefix and an exact byte count reduce accidental matches. This variant checks file metadata only. Separate files can represent retries of the same external event. Deduplicate at the source and verify the original item before taking action. Close the wait when its purpose ends.
