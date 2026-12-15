# Working on Agent Wake

Run commands in `service/` unless noted. Reproduce failures using a temporary home and synthetic sources. Review the [security policy](SECURITY.md) before sharing any sample. Use the private channel for sensitive findings.

Only contribute material you have the right to share under the [Agent Wake License 1.0](LICENSE), including its patent conditions. Keep third-party notices intact. A public issue or pull request discloses its contents to everyone.

## Local verification

```sh
sh verify.sh
cargo test --locked --release --test lifecycle
cargo test --locked --release --test mcp --test sets
```

The first command checks formatting, Clippy, release builds, Rust tests, the optional reader bundle and install, rollback and skill ownership behavior. It simulates launchd in a temporary directory. If Cargo has already populated the cache, use `CARGO_NET_OFFLINE=true sh verify.sh`.

Use `sh verify.sh --benchmark` for latency work. Include the machine, build mode, sample count, median and p95 when reporting improvements. See [reproducible checks](docs/operations.md#reproducible-checks) for burst and opt-in client tests. Do not run live accounts or physical reboot checks in unattended CI.

## Implementation map

| Concern | Files in `service/src/` |
| --- | --- |
| CLI, one-shot lifecycle, generation and cycle guards | `main.rs`, `listen.rs`, `store.rs`, `messages.rs` |
| Kernel subscriptions and delivery slots | `events.rs`, `listener.rs`, `observer.rs`, `worker.rs` |
| Boot, process identity and diagnostics | `recovery.rs`, `health.rs`, `process.rs` |
| Manual browser return, native accessibility reads and notification loop | `handoff.rs`, `return_ui/` |
| Native and public browser counters, pinned reads, transitions and recovery | `web_badge.rs`, `return_ui/badge.rs`, `return_ui/window.rs`, `observer.rs` |
| Message selection and optional lifecycle | `sources.rs`, `mail.rs`, `mailset.rs`, `whatsapp.rs`, `alerts.rs`, `client.rs` |
| Isolated Mail helper | `bridge.rs`, `ipc.rs`, `mail_reader.rs` |
| Journal and file sources | `journal.rs`, `turn.rs`, `usage.rs`, `agy_usage.rs`, `artifact.rs`, `arrival.rs` |
| Client adapters | `dispatch.rs`, `codex.rs`, `codex_background.rs`, `codex_foreground.rs`, `codex_rpc.rs`, `agy.rs`, `hermes.rs`, `hermes/binding.rs` |
| Single and grouped observations, read-only MCP, client configurations | `scope.rs`, `mcp.rs` |
| Local skill selection, event guidance and reversible file exchange | `skills.rs`, `skill_routes.rs`, `skill_file.rs` |
| Optional status projection, AppKit app and its installer | `dashboard.rs`, `../dashboard/`, `../packaging/dashboard.sh` |

For a new source, define the identity, the initial cursor, the subscription and the catch-up rule. Subscribe before reading the current snapshot. Include tests for invalid binding, irrelevant data, a burst, rearm, cancellation and restart. For a destination, separate failures before handoff from uncertain outcomes after handoff. Require a receipt bound to the exact session. Never replay an ambiguous action automatically.

For dashboard changes, build the current CLI and run `sh tests/dashboard.sh`. Check the native window at normal and minimum width in both appearances. Use synthetic records from `tests/DashboardTests.swift` for screenshots. A contributor's home directory, screen, notifications and case names must never appear in the repository. For live checks requiring an existing client session, follow the [opt-in test notes](docs/operations.md#reproducible-checks).

Keep dashboard text in `service/dashboard/<language>.strings`, with one entry per line. Use an English literal in `L("…")` and as the key in every table. Keep commands, product names and shortcuts intact. Move `{0}` and `{1}` as needed for natural word order. The app inserts values after localization. Never use a case name or an identifier as a key. For a new language, update the test inventory and the [language list](docs/dashboard.md#choose-a-language). Check that the installed app selects the intended language, including regional preferences.

## Source release

Both full macOS jobs build the source archive from the committed tree, check its digest and run the installation, dashboard, skill and restart tests from the extracted package. The minimum Rust job builds directly from the checkout. Keep the two paths usable without any local profile or preinstalled Agent Wake service.

When updating the core `SKILL.md`, put the new SHA-256 of the reviewed file on the first line of `service/packaging/skill-revisions.txt`. Keep earlier published hashes below it so the opt-in upgrade can recognize unmodified installations. Verify that a changed user file and an altered release file are both refused. Record only hashes of public project revisions.

Run these commands from `service/` in a clean, reviewed Git checkout on macOS. Use a recent Git with `ls-tree --format` and `archive --mtime`. Inspect the complete list in `packaging/source-files.txt`. Update it deliberately with each file addition or removal. Include the license and the versioned technical description. Do not copy a parent directory or its history to make a release.

```sh
dist=$(sh packaging/source.sh) || exit 1
(cd "$dist" && shasum -a 256 -c ./*.tar.gz.sha256)
```

The helper packages only the committed project tree. It checks paths, file types, executable permissions, file hashes, the version and the change log. It prints the path of a new private temporary directory. The archive uses the commit time by default. To reproduce a specific release, use the same tree, Git and gzip versions and supply its Unix timestamp as `SOURCE_DATE_EPOCH`.

### Optional dependency inventory

Install [cargo-cyclonedx](https://github.com/CycloneDX/cyclonedx-rust-cargo/blob/main/cargo-cyclonedx/README.md) 0.5.10 and jq 1.7. Populate the cache once with `cargo fetch --locked`. The inventory helper then works offline. Run this in the same shell after building the source archive.

```sh
(
  set -eu
  : "${dist:?Build a source release first}"
  umask 077
  version=$(plutil -extract CFBundleShortVersionString raw -o - packaging/Reader-Info.plist)
  file=Agent-Wake-$version.cdx.json
  sh packaging/sbom.sh > "$dist/$file.tmp"
  mv "$dist/$file.tmp" "$dist/$file"
  cd "$dist"
  shasum -a 256 "$file" > "$file.sha256"
  shasum -a 256 -c "$file.sha256"
)
```

The [CycloneDX 1.7](https://cyclonedx.org/docs/1.7/json/) inventory describes all locked Cargo dependencies, including build tools and platform-specific packages. It checks the graph against `cargo metadata` and every registry checksum against `Cargo.lock`. It keeps declared license expressions and drops local paths, upstream author fields and volatile build metadata. Never publish raw Cargo metadata. This inventory does not enumerate system frameworks, client software or every native file bundled by a dependency. Inspect those separately before distributing binaries.

No command above uploads a file, assigns a license or signs an archive. Validate the JSON against the official schema, repeat the checks from a fresh extraction and retain only the reviewed artifacts.

## Release review

- Review tracked files and history, including fixtures, generated assets and workflows. Exclude all runtime data and machine-specific instructions. Tests should use reserved domains and temporary identifiers.
- Run a current RustSec audit against `Cargo.lock`. Run ShellCheck on the installer, package helpers and live-test scripts. Check the workflow with actionlint and zizmor. Review any scanner warnings manually.
- Verify that `Cargo.toml`, `Cargo.lock`, both app bundles, the CLI and the release notes agree. Archive the source from a reviewed Git tree. Extract to a different directory and run the checks on the extracted copy.
- Keep source release checks distinct from local signature verification and notarized binary distribution. Document the client versions exercised, unresolved issues and any checks still needing an interactive login.
- Verify licensing and third-party requirements, enable private vulnerability reporting where available and publish a SHA-256 digest alongside the reviewed archive. Never release a parent workspace, client profile or development history containing unrelated material.
