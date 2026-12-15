#!/bin/sh
# Install one reviewed skill, without changing global instructions, settings
# or permissions. A separate copy lets the Antigravity sandbox read the
# documented global location without following a protected symlink.
set -eu
umask 077
die() { echo "$*" >&2; exit 1; }
usage() { die 'Usage: sh packaging/skill.sh agents|codex|agy|claude|hermes [install|check|upgrade|uninstall|plan|install-linked|check-links|unlink] [--table] [--include CLIENT ...] [--only KEY ...] [--route ROUTE]'; }
[ "$#" -ge 1 ] || usage
{ [ "$(uname)" = Darwin ] && [ "$(id -u)" != 0 ]; } || die 'Run as a macOS login user'
case "$HOME" in /*) ;; *) die 'Absolute HOME required';; esac
client=$1
action=${2:-install}
case "$action" in
  install|check|uninstall|upgrade) [ "$#" -le 2 ] || usage ;;
  plan|install-linked|check-links|unlink) ;;
  *) usage ;;
esac
case "$client" in
  codex|agents) base='.agents' ;;
  agy) base='.gemini/config' ;;
  claude) base='.claude' ;;
  hermes) base='.hermes' ;;
  *) usage ;;
esac
# Install alone keeps the old single-skill behavior. The extended path is
# explicit, calls the reviewed build and does not touch the running listener.
case "$action" in
  plan|install-linked|check-links|unlink|upgrade)
    shift 2
    service=$(CDPATH='' cd -- "$(dirname "$0")/.." && pwd -P)
    build=${CARGO_TARGET_DIR:-target}
    case "$build" in /*) ;; *) build=$service/$build ;; esac
    tool="$build/release/agent-wake"
    { [ -x "$tool" ] && [ -f "$tool" ] && [ ! -L "$tool" ]; } || die 'Run sh verify.sh from service first'
    case "$action" in
      upgrade)
        cd "$service/.."
        exec "$tool" skills "$client" upgrade ;;
      install-linked)
        # Reject unknown selections before installing the core. Never pass
        # a non-action such as --help through to the mutation step.
        report=$("$tool" skills "$client" plan "$@")
        [ "$(printf '%s' "$report" | plutil -extract selectable raw -o - -)" = true ] ||
          die 'Review conflicts and protected files in the skill plan first'
        if ! sh "$0" "$client" check >/dev/null 2>&1;then
          sh "$0" "$client" install >&2
        fi
        sh "$0" "$client" check >&2
        mode=apply ;;
      plan) mode=plan ;;
      check-links) mode=check ;;
      unlink) mode=remove ;;
    esac
    exec "$tool" skills "$client" "$mode" "$@"
    ;;
esac
cd "$(dirname "$0")/../.."
source_file="$PWD/SKILL.md"
{ [ -f "$source_file" ] && [ ! -L "$source_file" ] && [ "$(stat -f %z "$source_file")" -le 65536 ]; } || die 'Use the full Agent Wake source package'
grep -Fxq 'name: agent-wake' "$source_file" || die 'Unexpected skill'
grep -Fxq '<!-- agent-wake:skill-event-v1 -->' "$source_file" || die 'Unsupported skill'
uid=$(id -u)
folder="$HOME/$base/skills/agent-wake"
file="$folder/SKILL.md"
if [ "$action" = check ]; then
  if [ "$client" = agy ] && { [ -L "$folder" ] || [ -L "$file" ]; }; then die 'Use a local copy for Antigravity';fi
  [ -f "$file" ] || die 'Skill missing'
  cmp -s "$source_file" "$file" || die 'Skill differs from this release'
  echo "$client skill matches this release"
  exit 0
fi
secure_dir() {
  [ ! -L "$1" ] || die "Preserving linked directory $1"
  if [ ! -e "$1" ];then
    if [ "$action" = uninstall ]; then echo 'Already uninstalled';exit 0;fi
    mkdir "$1"
  fi
  { [ -d "$1" ] && [ "$(stat -f %u "$1")" = "$uid" ]; } || die "Unexpected directory $1"
  perms=$(stat -f '%Lp' "$1")
  [ "$((0$perms & 0022))" -eq 0 ] || die "Writable by others at $1"
}
secure_dir "$HOME"
if [ "$client" = agy ];then secure_dir "$HOME/.gemini";fi
secure_dir "$HOME/$base"
secure_dir "$HOME/$base/skills"
secure_dir "$folder"
[ ! -L "$file" ] || die 'Preserving linked skill'
if [ -e "$file" ]; then
  { [ -f "$file" ] && [ "$(stat -f '%u:%l' "$file")" = "$uid:1" ]; } || die 'Unexpected skill file'
  mode=$(stat -f '%Lp' "$file")
  [ "$((0$mode & 0022))" -eq 0 ] || die 'Unexpected skill permissions'
  cmp -s "$source_file" "$file" || die "Preserving a different skill. Compare $file with $source_file or run sh packaging/skill.sh $client upgrade for an unmodified prior release."
  if [ "$action" = install ]; then echo 'Already installed';exit 0;fi
  rm "$file"
  rmdir "$folder" 2>/dev/null || :
  echo 'Matching skill removed'
  exit 0
fi
if [ "$action" = uninstall ]; then echo 'Already uninstalled';exit 0;fi
[ -z "$(ls -A "$folder")" ] || die 'Preserving nonempty skill directory'
temp=$(mktemp "$folder/.skill.XXXXXXXX")
trap 'rm -f "$temp"' EXIT
trap 'exit 1' INT TERM HUP
cat "$source_file" >"$temp"
cmp -s "$source_file" "$temp" || die 'Copy failed'
# Create a new directory entry without replacing a concurrent installer.
ln "$temp" "$file"
rm "$temp"
cmp -s "$source_file" "$file" || die 'Skill verification failed'
echo "Installed $file"
echo "Optional: sh packaging/skill.sh $client plan --table to preview event guidance in other personal skills."
