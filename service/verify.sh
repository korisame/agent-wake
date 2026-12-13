#!/bin/sh
# Offline once Cargo has populated its cache. Never touches the login domain.
set -eu
cd "$(dirname "$0")"
[ "$(uname)" = Darwin ] && [ -x /usr/bin/timeout ] || { echo 'Requires macOS with /usr/bin/timeout' >&2; exit 1; }
for entry in install.sh packaging/*.sh tests/*.sh; do sh -n "$entry"; done
plutil -lint packaging/Reader-Info.plist
cargo fmt -- --check
cargo clippy --locked --release --all-targets --all-features -- -D warnings
cargo test --locked --release
cargo build --locked --release
release="${CARGO_TARGET_DIR:-target}/release"
version=$(plutil -extract CFBundleShortVersionString raw -o - packaging/Reader-Info.plist)
[ "$("$release/agent-wake" --version)" = "agent-wake $version" ] || {
  echo 'CLI and Mail Reader versions differ' >&2
  exit 1
}
sh tests/install.sh --reader
sh tests/skills.sh
if [ "${1:-}" = --benchmark ]; then
  cargo build --locked --release --example latency
  /usr/bin/timeout 90 "$release/examples/latency" "$release/agent-wake"
fi
