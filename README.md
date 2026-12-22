# Agent Wake

**Let your agent wait. Resume the same task when the event arrives.**

Your agent needs you to sign in. You do it in the original tab. When the expected button appears, the agent can pick up the task without another message from you. The same tool can wait for a reply, a verified download, a finished build or another agent's last turn.

Agent Wake is a Rust CLI for macOS. Wait once in a terminal or install the per-user listener for durable waits. A match can unblock a command, return through MCP or resume a supported session. Ordinary listening needs no model calls, inbound network port or hosted service.

**macOS** · **Rust 1.90+** · [Source releases](https://github.com/korisame/agent-wake/releases) · [Commercial use and patent terms](#license) · [Support the author on Ko-fi](https://ko-fi.com/shaungori)

[Quick start](#quick-start) · [Dashboard](#optional-dashboard) · [Chat and email](docs/inboxes.md) · [Examples](docs/recipes.md) · [Link skills](docs/skill-links.md) · [Clients and MCP](docs/clients.md) · [Recovery](docs/operations.md) · [Security](SECURITY.md) · [Guida in italiano](service/README.md)

## Quick start

Use a regular macOS login with Xcode Command Line Tools and Rust 1.90 or later with rustfmt and Clippy. The first build fetches the locked crates. SQLite is bundled. No agent, mailbox or messaging account is needed for the demo. The release build includes a [time limit helper](docs/operations.md#install-and-check) for Macs without a compatible system command. No Homebrew installation is required.

These instructions use the current `main` branch. For a [source release](https://github.com/korisame/agent-wake/releases), follow the README in that archive. Earlier versions have fewer commands. Skip these two lines if you already have the source.

```sh
git clone https://github.com/korisame/agent-wake.git
cd agent-wake
```

### Try it without installing

Build the CLI and watch a sample export arrive. This runs offline after the first build. It uses a temporary folder and leaves no watch or background process.

```sh
cd service
sh packaging/first-wake.sh
```

Look for `"state":"listening"` followed by `"state":"matched"`. The script starts the listener, waits for readiness and renames a partial CSV to its final name. It removes its own sample files on exit.

For a real download, run this **before** requesting the file. Only a new matching file can trigger it. [Foreground waits and file safeguards](docs/recipes.md#wait-in-a-terminal).

```sh
aw="${CARGO_TARGET_DIR:-target}/release/agent-wake"
"$aw" listen --ready --timeout 15m arrival "$HOME/Downloads" --extension pdf --prefix "Invoice-"
```

### Install for waits that outlive a command

Stay in `service/`. Review the installer, then test a disposable installation and add the per-user listener. Mail and browser permissions are optional and separate.

```sh
sh verify.sh
sh install.sh
export PATH="$HOME/.local/bin:$PATH"
agent-wake doctor --wait 30
```

Run this one-shot exercise in the same shell. The producer and consumer can be separate processes. The producer can even finish before the consumer starts.

```sh
(
  set -eu
  name="demo-$(uuidgen)"
  arm=$(agent-wake watch --target wait --for 2m signal "$name")
  id=$(printf '%s' "$arm" | plutil -extract id raw -o - -)
  gen=$(printf '%s' "$arm" | plutil -extract generation raw -o - -)
  agent-wake emit "$id" --generation "$gen" --ending completed
  agent-wake await "$id" --generation "$gen" --timeout 10
  agent-wake finish "$id" --generation "$gen"
)
```

Look for `"state":"matched"`, `"ending":"completed"` and a final `removed` line. By default `await` leaves the result available for inspection. The caller decides when to close or rearm the watch.

## Optional dashboard

See what is listening, what needs attention and what finished. Search by source or destination, inspect a deadline, copy a watch ID or stop a pending wait. Press **⌘N** to [wait for a download or export](docs/dashboard.md#wait-for-a-download-or-export) right in the app. Keep the app in the menu bar or [start with the icon alone](docs/dashboard.md#start-with-just-the-menu-bar). Quitting the app leaves saved watches running.

The app and its menus follow your [macOS language preference](docs/dashboard.md#choose-a-language). Choose from English, Italian, Spanish, French, German, Brazilian Portuguese, Turkish, Japanese, Korean, Simplified Chinese and Traditional Chinese.

![Agent Wake on macOS showing eight sample watches, with a Mail access issue at the top](docs/dashboard.png)

*Sample data with local names visible. Names are hidden by default.*

On macOS 14 or later, after installing the current CLI, run these commands from `service/`.

```sh
sh packaging/dashboard.sh install
open "$HOME/Applications/Agent Wake.app"
```

Installing the app enables a local history of up to 100 closures and rearms. Pause or clear it independently. The app reads a small status summary, without opening conversations, inboxes or model sessions. [Privacy, controls and removal](docs/dashboard.md).

## Pick an event

| What you need | Source | Useful behavior |
| --- | --- | --- |
| A build, export or background task ends | [`signal`](docs/recipes.md#the-common-sequence) | Report a shell exit status or a typed outcome after saving the real result. |
| A server or importer reaches a milestone while it keeps running | [`log-line`](docs/recipes.md#when-a-program-stays-open) | Wait for a new complete line with a known public marker. Check the actual result on wake. |
| A final path appears or changes | `file`, `artifact` | Detect replacement or wait for a stable, non-empty file with optional size and SHA-256 checks. |
| An export has a new filename every time | [`arrival`](docs/recipes.md#an-unknown-filename) | Wait for a new, stable file in one folder by extension and optional prefix. |
| An already running program exits | `process` | Bind to a process instance, including its start time. |
| A person replies in WhatsApp for Mac | [`whatsapp`](docs/inboxes.md#whatsapp-for-mac) | Bind one existing direct chat by international number. Ignore outgoing copies. |
| Telegram, Instagram or another inbox changes | [`window-badge`, `web-badge`](docs/inboxes.md) | Observe a stable increase in a native window title or web inbox counter. Verify the conversation on wake. |
| A Mac app posts an alert | [`app-alert`](docs/inboxes.md#macos-notifications) | An app-wide hint for supported local notification indexes. It cannot identify a sender. |
| A phone, Outlook cloud flow or remote export signals completion | [`artifact` with a one-time file](docs/markers.md) | Check a private synced marker, then confirm the original event. No mailbox access from Agent Wake. |
| A synced conversation receives a reply | `beeper` | Filter by account, room and optional sender on a network connected to Beeper Desktop. |
| A message request arrives | [`beeper-requests`](docs/recipes.md#synced-message-requests) | Observe new requests on one account, including previously unknown rooms. Coverage depends on the bridge. |
| Someone completes a manual step | [`handoff`](docs/handoff.md) | Observe a new public control in the original browser tab. Leave login, CAPTCHA and email confirmation to the person. |
| There is no reliable return event | [`check-in`](docs/dashboard.md#ask-the-task-to-check-again) | Request a recheck from the dashboard without typing a message. The task still verifies the outcome. |
| An email arrives, including Exchange | [`mail`, `mail-set`](docs/inboxes.md#outlook-and-exchange) | Use one account synced with Apple Mail. Handle physical folders and late Gmail labels. Outlook-only options have different limits. |
| A local agent finishes its turn | [`turn`, `turn-hook`](docs/turns.md) | Follow one Codex, Antigravity, Claude Code, Hermes, Grok Build or OpenCode session. Gemini CLI and Copilot CLI can send a native callback. |
| A usage window reaches a threshold | [`codex-usage`, `agy-usage`](docs/recipes.md#usage-thresholds) | Use Codex thread samples or Antigravity CLI quota data. These sources never redeem a reset. |

For indexed messages, choose `--per-message` for a separate generation per distinct message. The default groups a burst. Counters and alerts can combine or miss arrivals. Set a [hard deadline](docs/recipes.md#how-long-to-wait) with `--for 2h` or `--until` and a Unix timestamp. A timeout on `await` or MCP leaves the watch intact.

## Let someone sign in and continue

When a task needs a human, ask once. A person signs in, completes a challenge or verifies their address. When a known button, link or heading appears in the original tab, the waiting session can resume without a “done” message. The agent checks the account and the task before continuing.

This optional source uses macOS Accessibility. It needs an identifiable browser tab, an exact origin and a reliable public return control. Its default lifetime is 30 minutes. For a tab inside Codex Desktop, use [`--codex-iab`](docs/handoff.md#codex-desktop-in-app-browser) in the original conversation. The [manual return guide](docs/handoff.md) covers the preflight, client limits, local fallback and reproducible browser tests.

## Stop when the job is done

Every watch listens once per generation. A saved result is available for review without keeping the source open.

- For a **download**, use `--stop-after 1 artifact "$path" --sha256 "$digest"` with a trusted digest. A stable but incorrect copy will not trigger delivery.
- For a **counter**, set `--stop-after 10` before `whatsapp`, `beeper`, `mail` or `mail-set`. Handle one distinct message per generation. A rearm after the tenth delivery closes the watch.
- To **stop manually**, run `agent-wake stop "$id" --generation "$gen"`. A stale command cannot close a newer generation. Repeating a successful stop reports `absent`.
- For **one local consumer**, add `--finish` to `await "$id" --generation "$gen"` when the event itself completes the job. Keep the default read-only behavior for shared results.

For a reply that needs judgment, check the source and use `finish` as soon as the goal is satisfied. [Examples and safeguards](docs/recipes.md#stopping-at-the-goal).

## Wait for the first reply or every result

When a contact might reply by email or chat, register both sources with `--target wait`. One `await-set --mode any` call reports which slots are ready. When an export and an independent check must both finish, use `--mode all`. A blocked source is reported explicitly. The same selection works through [one read-only MCP call](docs/clients.md#one-tool-for-several-generations).

The [two-event demo](docs/recipes.md#wait-for-several-events) runs locally and leaves no project files. Each member keeps its own cursor. You decide when to close or rearm it.

## Keep routine events out of the conversation

For a recurring Mail watch, [review a sender and subject once](docs/quiet.md). When the same routine receipt arrives again, Agent Wake records the decision and continues listening without opening a client turn. Mixed batches keep their useful messages. A trusted local producer can also mark a routine signal. Unfamiliar mail still reaches the handler.

## Pick a destination

| Client | Wait in the current turn | Resume a specific session |
| --- | --- | --- |
| Codex | CLI or scoped MCP | `--target codex` supports [background processing](docs/clients.md#codex-desktop-and-cli), same-turn waits and direct delivery |
| Antigravity Desktop App | CLI (`await`) or scoped MCP | [`--target agy-app`](docs/clients.md#antigravity-desktop-app) reads `ANTIGRAVITY_CONVERSATION_ID`, waits for idle/queue safety, and wakes natively via `SYSTEM_MESSAGE` |
| Antigravity CLI | CLI or scoped MCP | `--target agy` uses a two-word trigger and a private receipt file |
| Hermes | CLI or scoped MCP with your chosen provider | [`--target hermes`](docs/clients.md#direct-hermes-delivery) resumes a compatible, verified local oneshot session with its own profile, provider and model |
| Claude Code | CLI or scoped MCP | Use an active caller. Direct background dispatch is unavailable |
| Gemini CLI, GitHub Copilot CLI, Grok Build, OpenCode v1 and v2 | [Scoped MCP in a running turn](docs/clients.md#more-cli-clients) | Restart the caller with the same generation to retrieve a saved result |
| Shell, service or another MCP client | `--target wait` with `await` or `mcp` | A caller can retrieve a durable result after reconnecting |

For Codex, Gemini CLI, Copilot CLI, Grok Build and OpenCode, review [the skill](SKILL.md) and run `sh packaging/skill.sh agents install` from `service/`. They can discover [one shared copy](docs/skill-links.md#one-skill-for-several-clients). For a dedicated installation, substitute `agy`, `claude` or `hermes`. For an already running turn, [generate a client-specific MCP configuration](docs/clients.md#one-tool-for-one-generation). No default client or account is changed.

## Teach existing skills when to wait

Already using an earlier version? [Upgrade a known, unmodified skill](docs/skill-links.md#upgrade-an-earlier-installation) or merge any local customizations first.

After `sh verify.sh`, preview your personal skill folders locally. Use `agents` for the shared folder alone. The Codex example below also checks its own personal folder. A release engineer can wait for a build, a support agent can pick up a reply, and a case worker can recheck an identity review after a trusted notification.

```sh
sh packaging/skill.sh codex plan --table
sh packaging/skill.sh codex plan
# After review, install the core and link just the ready recommendations.
sh packaging/skill.sh codex install-linked
sh packaging/skill.sh codex check-links
```

The table explains each decision. The JSON plan includes the proposed text. [Select exact skills, change a route or remove the links](docs/skill-links.md). Existing guidance is preserved. No watcher is created during installation. Use the original `install` action for the core skill alone.

## What survives a restart

A saved cursor lets the listener catch up when the user logs in and a source synchronizes. FileVault requires an unlock. A persistent signal can survive the listener being down. A file that appears and disappears offline can be missed. If a client was already receiving a turn when it failed, the service preserves an uncertain outcome for review. Review the original source before taking any action.

The service stores filters, local identifiers and cursors under `~/Library/Application Support/Agent Wake`. Agent clients can retain transcripts and process information remotely. Never commit runtime state, generated MCP settings, client logs or private notes.

## Verify or remove

- [Compatibility and live checks](docs/clients.md) distinguish real sessions from parser tests. Adapters using private local indexes can change with client updates.
- [Operations](docs/operations.md) covers upgrades, health, optional Mail access, recovery, removal and stress tests.
- [Change log](CHANGELOG.md) covers recent versions. [Contributing](CONTRIBUTING.md) explains local checks and [how to build a source archive and dependency inventory](CONTRIBUTING.md#source-release).
- Remove the [optional dashboard](docs/dashboard.md) first. Run `sh install.sh uninstall` from `service/` with no pending work. Private data is retained. The skill and optional Mail Reader have their own removal commands.

## License

The [Agent Wake License 1.0](LICENSE) is a custom source-available license. You can use Agent Wake at work, modify it and distribute commercial products. Preserve the license and credit, and identify your changes. The license prohibits seeking patents or utility models covering the published implementation or its methods. It permits claims limited to genuinely new improvements as described in section 3.

The [technical disclosure](docs/technical-disclosure.md) documents the design and links to the implementation and reproducible tests. Third-party dependencies and agent clients retain their own terms.

## Support

If Agent Wake saved you a few trips back to a chat, you can [buy the author a coffee on Ko-fi](https://ko-fi.com/shaungori). Donations are optional, including for commercial users.
