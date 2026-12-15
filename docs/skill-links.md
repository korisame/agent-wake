# Give other skills an event to wait for

An installer can teach a build helper, a messaging skill and a case worker to use different events. The links are ordinary Markdown near the top of each selected `SKILL.md`. Reading a plan or installing these instructions never creates a watch, sends a request, edits a global prompt or grants a permission.

## First installation

Run `sh verify.sh` and `sh install.sh` from `service/` first. Inspect the plan for one client. Replace `codex` with `agents`, `agy`, `claude` or `hermes` as needed.

```sh
sh packaging/skill.sh codex plan --table
sh packaging/skill.sh codex plan
sh packaging/skill.sh codex install-linked
sh packaging/skill.sh codex check-links
```

Both plans are read-only and also work before installing the core skill. Use the table to review decisions and JSON to see proposed text. `install-linked` installs or verifies the core, then writes just the `ready` links. `review` in the decision column needs an explicit choice. The last command checks the current files. Use `sh packaging/skill.sh codex install` by itself to install only Agent Wake. Keep that route if your skill manager owns all other files.

## One skill for several clients

Install a single copy under `~/.agents/skills/agent-wake`. The `agents` and `codex` installers share this file. You can use `agents` without installing Codex. A change or removal affects all clients that read this copy.

```sh
sh packaging/skill.sh agents install
sh packaging/skill.sh agents check
sh packaging/skill.sh agents plan --table
```

The plan above reads only `~/.agents/skills`. To review skills that live in a client's own folder too, repeat `--include` with the clients you use. These are the supported standard locations.

| Client | Optional selection | Extra folder |
| --- | --- | --- |
| [Gemini CLI](https://geminicli.com/docs/cli/skills/) | `--include gemini` | `~/.gemini/skills` |
| [GitHub Copilot CLI](https://docs.github.com/en/copilot/how-tos/copilot-cli/customize-copilot/add-skills) | `--include copilot` | `~/.copilot/skills` |
| [Grok Build terminal](https://docs.grok.com/build/features/skills-plugins-marketplaces) | `--include grok` | `~/.grok/skills` |
| [OpenCode v1](https://opencode.ai/v1/docs/skills/) and [v2](https://opencode.ai/docs/skills/) | `--include opencode` | `~/.config/opencode/skills` |

For example, to link **only** a personal Copilot skill called `builds`, first confirm that its key and the proposed guidance are correct. Keep the same folder selection when checking or removing the link.

```sh
sh packaging/skill.sh agents plan --include gemini --include copilot --table
sh packaging/skill.sh agents plan --include copilot --only copilot/builds
sh packaging/skill.sh agents install-linked --include copilot --only copilot/builds
sh packaging/skill.sh agents check-links --include copilot --only copilot/builds
# When you no longer need the guidance
sh packaging/skill.sh agents unlink --include copilot --only copilot/builds
```

An unfiltered `install-linked` can edit ready skills in **both** the shared folder and every included folder. A recognized alias to the shared file is counted once. A separate `agent-wake` directory in an included folder can override the shared one, so the plan reports a conflict and linking stops. Omit that client or review the two copies. Unlinking intact guidance still works. `--include` never installs another core skill or follows custom configuration paths.

Check discovery in a fresh session. In isolated local profiles, Gemini CLI, Copilot CLI, Grok Build and both OpenCode versions discovered the shared skill and a sample in each native folder. Check which skills your own profile enables. Some clients disable external folders or require workspace trust. Skill discovery does not establish tool access or start a background session. Use the [scoped tool](clients.md#more-cli-clients) for a running turn.

## Upgrade an earlier installation

Review the new `SKILL.md` and run `sh verify.sh` from `service/`. Then choose the client that owns the local copy.

```sh
sh packaging/skill.sh codex upgrade
sh packaging/skill.sh codex check
sh packaging/skill.sh codex plan --table
```

The explicit upgrade checks the packaged skill against the verified build. It accepts only an unmodified known earlier revision at the client's standard install location. Repeating it is harmless. It does not apply any links. A custom edit, linked directory, external manager or unexpected version requires a separate comparison. Preserve local instructions and merge the relevant changes into the owning copy. Skip `upgrade` on clients that share a symlink to it.

Review the link plan after updating the core. With a pristine core, `install-linked` applies the reviewed choices. For an independently maintained compatible core, use `agent-wake skills codex apply --only "$key"` and `agent-wake skills codex check --only "$key"` after the review.

## Choose the exact skills

Each item reports its local key, decision, reason and, when applicable, the proposed instruction. Use keys from your own plan. A named selection excludes **every other skill**, even when it was marked ready. For example, with a personal skill called `release-builds`, you can inspect, apply, verify and remove its link as follows.

```sh
agent-wake skills codex plan --only agents/release-builds --route job
agent-wake skills codex apply --only agents/release-builds --route job
agent-wake skills codex check --only agents/release-builds --route job
agent-wake skills codex remove --only agents/release-builds
```

Repeat `--only` for several keys. Omit `--route` to accept the suggestion for each selected skill. Use `--route` only after reviewing the workflow. It requires a selection and applies the same route to each selected key. If a workflow changes, run a new plan with the new route and the same selection. To return to the unmodified version, remove the links before uninstalling Agent Wake. `sh packaging/skill.sh codex unlink` removes all intact links for that client, leaving the core installed. Removal also works if the core has already been removed.

| Route | Use when | Evidence that ends the wait |
| --- | --- | --- |
| `job` | A long build, batch, training job or render ends | Check the producer's recorded outcome and outputs. An exit by itself does not prove success. |
| `download` | A download or export has a known path or a predictable folder and filename pattern | Prefer a trusted digest for `artifact`. Use `arrival` for a new name, then inspect the actual file. |
| `turn` | Another supported local session is already working | Match the exact session and final state. Verify the actual deliverable. |
| `mail` | A known correspondent replies in Apple Mail, including a synchronized Exchange mailbox | Verify account, receiving folder, sender and substance. An Outlook alert alone is only a hint. |
| `chat` | A direct WhatsApp chat, synced conversation, Instagram inbox or Telegram window can unblock work | [Choose an exact source first](inboxes.md). If only a counter is available, verify all relevant activity in the correct account. |
| `reply` | A reply could land in email or chat | Inspect the first relevant result. Close redundant watches once the goal is met. |
| `delivery` | A person or export job will supply a file | Verify the actual attachment or approved version, including any requested human sign-off. |
| `review` | An external service may announce a decision | Reopen the official case and verify its actual status. A receipt only proves submission. |
| `handoff` | A person needs to sign in, complete a CAPTCHA or confirm their email | Verify an exact new public control in the original tab, then check the account and task. |

## When the user needs to take over

The planner recognizes explicit phrases such as “resume after manual login” or “attendi il login manuale”. It leaves generic login, code and credential skills alone. Review a browser workflow before selecting it explicitly. For a personal skill named `portal` use `agent-wake skills codex plan --only agents/portal --route handoff`, then replace `plan` with `apply` and `check` after reviewing the proposed text. See [manual returns](handoff.md) for the preflight, consent boundaries and a Safari test.

## Example of a pending identity check

After an authorized submission, the service shows “under review”. First inspect the case and the receiving account for a decision that may already have arrived. If a reliable notification is available, use a single `mail` watch with the verified inbox, sender and a non-sensitive discriminator such as a stable subject fragment. Include the exact conversation only when the provider reuses it. `mail-set` supports alternate folders but its matching criteria are alternatives. Do not silently weaken a case-specific filter.

An incoming notice wakes the caller. Reopen the trusted service through its normal address. A request for more information can require the user. A generic receipt or ongoing review leaves the task pending. Rearm the same ID and generation if a useful event is still expected. After a terminal decision, finish the current generation and verify absence. Never put identity documents, authentication codes or one-use links into filters. The wake grants no authority to act for the user.

Long reviews need a reliable notice, trusted producer or local deliverable. A short human handoff requires a specific change in the original tab. Keep any explicit schedule or use an authorized fallback when those signals are unavailable. Keep native callbacks when they already do the job. Skip drafts, broad inbox scans, brief UI delays and one-time codes.

## What the scan does

The scanner runs locally. It uses the advertised purpose and common English and Italian phrases. Lower-confidence evidence in the body only suggests review. The scanner does not run tools from scanned skills. It never transmits their contents. A plan can reveal private directory names, so keep it local.

| Client | Standard personal roots inspected |
| --- | --- |
| Shared (`agents`) | `~/.agents/skills` plus [explicitly included folders](#one-skill-for-several-clients) |
| [Codex](https://developers.openai.com/codex/skills/) | `~/.agents/skills` and the local `~/.codex/skills` compatibility directory |
| [Antigravity](https://antigravity.google/docs/skills/) | `~/.gemini/config/skills` plus the CLI and app compatibility roots under `.gemini`, including `~/.gemini/skills` shared with Gemini CLI |
| [Claude Code](https://code.claude.com/docs/en/skills) | `~/.claude/skills` |
| [Hermes](https://hermes-agent.nousresearch.com/docs/user-guide/features/skills) | `~/.hermes/skills`, including one category level |

The CLI uses standard home directories, independent of your current project. Custom profiles, project roots, plugin caches, system folders and hidden directories are outside the scan. It accepts ordinary UTF-8 files up to 256 KiB with a simple name and description header. Directory names must start with a letter or digit and use ASCII letters, digits, dots, underscores or hyphens. A scan stops after 2,048 entries per client. Reload the skill catalog normally for a fresh session. File verification does not establish that an existing chat has refreshed its prompt.

- **Ready** means a strong match or an explicit selection. **Review** requires an explicit key. **Skip** has no suitable default. A human may select a reviewed route for a workflow that the rules missed.
- **Existing** preserves earlier references to Agent Wake. Inspect their meaning separately. **Linked** is a verified managed block. A shared alias is left intact. Edit the original once via the `agents/` key. The change is visible to every client using that same file. A plan can mark an exact earlier chat, mail, job or download block for refresh. Review the proposed text. Applying the selected update preserves unrelated skill content and its line endings.
- **Protected** includes unsafe or read-only files, hard links, external links, skills with their own Git metadata and recognized Hermes bundles. Skills declaring a source repository require explicit review. Check upstream ownership for other copies as well. Reapply after a third-party update only if the workflow still benefits.
- An edited, duplicated or unknown block is a **conflict**. Keep a copy, review the differences and reconcile the block before retrying. Unrelated text and frontmatter stay intact. The tool checks file ownership, locks and content, stages beside the original and exchanges the two entries on macOS. It tries to reverse earlier changes if a later write fails. There is no crash-atomic transaction across multiple folders. Rerun the plan after an interruption.

The JSON summary describes the scan **before** writing. `affected` lists selected keys, `modified` counts verified writes, `core` reports the local core marker, and `selectable` distinguishes conflicts from an absent core. `check` returns a failure for missing recommendations or conflicts in scope. A plan is advisory and makes no changes. Rescan after adding or updating skills. There is no background scanner.

Read the [event recipes](recipes.md) and [client limits](clients.md) before testing delivery. On a Mac with one Mail process already open, `cargo test --locked --release --test mail pending_review -- --ignored` exercises a synthetic case in a temporary home, including a notice received during submission, unrelated mail, delayed labels, rearm and closure. It uses no real inbox or external account.
