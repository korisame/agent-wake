#!/bin/sh
# Optional release check. The raw BOM contains local paths and upstream authors.
# Create it only in a private directory. Print just the verified projection.
set -eu
umask 077
[ "$#" -eq 0 ] || { echo 'Usage: sh packaging/sbom.sh > release.cdx.json' >&2; exit 2; }
service=$(CDPATH='' cd -- "$(dirname -- "$0")/.." && pwd -P)
case "${TMPDIR:-/tmp}" in /*) ;; *) echo 'Absolute TMPDIR required' >&2; exit 1;; esac
tmp=$(mktemp -d "${TMPDIR:-/tmp}/agent-wake-sbom.XXXXXXXX")
trap 'rm -rf "$tmp"' EXIT
trap 'exit 1' INT TERM HUP
export LC_ALL=C CARGO_NET_OFFLINE=true SOURCE_DATE_EPOCH=0
cd "$service"
mkdir -p "$tmp/service/src"
{ [ -f ../LICENSE ] && [ ! -L ../LICENSE ]; } || { echo 'Missing project license' >&2; exit 1; }
cp ../LICENSE "$tmp/LICENSE"
for input in Cargo.toml Cargo.lock src/*.rs; do
  { [ -f "$input" ] && [ ! -L "$input" ]; } || { echo 'Expected regular source files' >&2; exit 1; }
  cp "$input" "$tmp/service/$input"
done
cd "$tmp/service"
cargo metadata --offline --locked --format-version 1 >metadata.json
cargo cyclonedx --all --target all --format json --spec-version 1.7 --override-filename raw >&2
cmp Cargo.lock "$service/Cargo.lock" >&2
# Cargo v4 lockfiles put these three fields on separate lines. The filter
# rejects missing rows, unrecognized sources and changed names or checksums.
awk -F '"' '
  /^\[\[package\]\]$/ { name=ver=""; next }
  /^name = "/ { name=$2; next }
  /^version = "/ { ver=$2; next }
  /^checksum = "/ { print name "\t" ver "\t" $2 }
' Cargo.lock >checksums.tsv
jq -Se --slurpfile metadata metadata.json --rawfile checksums checksums.tsv \
  -f "$service/packaging/sbom.jq" raw.json >verified.json
cat verified.json
