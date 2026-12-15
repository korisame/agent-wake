#!/bin/sh
# Use a clean package and a temporary HOME. No external CLI is executed.
set -eu
umask 077
cd "$(dirname "$0")/.."
project=$PWD
target=${CARGO_TARGET_DIR:-target}
case "$target" in /*) ;; *) target="$project/$target";; esac
export CARGO_TARGET_DIR="$target"
scratch=$(mktemp -d)
trap 'rm -rf "$scratch"' EXIT
export HOME="$scratch/test user"
package="$scratch/source bundle"
bin="$package/service/packaging/skill.sh"
mkdir -p "$HOME" "$package/service/packaging"
cp "$project/packaging/skill.sh" "$bin"
real_package=no
if [ -f "$project/../SKILL.md" ] && grep -Fxq 'name: agent-wake' "$project/../SKILL.md";then
  cp "$project/../SKILL.md" "$package/SKILL.md"
  real_package=yes
else
  printf '%s\n' '---' 'name: agent-wake' 'description: Local test' '---' '<!-- agent-wake:skill-event-v1 -->' > "$package/SKILL.md"
fi
fail() {
  if sh "$bin" "$@" >/dev/null 2>&1;then echo 'Unsafe skill change accepted' >&2;exit 1;fi
}
fail unknown
fail codex install extra
fail codex check
for client in codex agents agy hermes claude;do
  case "$client" in
    codex|agents) base=.agents ;;
    agy) base=.gemini/config ;;
    *) base=".$client" ;;
  esac
  dir="$HOME/$base/skills/agent-wake"
  skill="$dir/SKILL.md"
  sh "$bin" "$client" uninstall >/dev/null
  fail "$client" upgrade
  test ! -e "$dir"
  sh "$bin" "$client" install >/dev/null
  sh "$bin" "$client" check
  sh "$bin" "$client" install |grep -q 'Already installed'
  test -f "$skill" && test ! -L "$skill" && test ! -L "$dir"
  test "$(stat -f '%Lp:%l' "$skill")" = '600:1'
  cmp "$package/SKILL.md" "$skill"
  if [ "$real_package" = yes ];then
    sh "$bin" "$client" upgrade > "$scratch/receipt"
    test "$(plutil -extract modified raw "$scratch/receipt")" = 0
    fail "$client" upgrade --only other
    echo 'source changed' >> "$package/SKILL.md"
    fail "$client" upgrade
    cp "$project/../SKILL.md" "$package/SKILL.md"
    cmp "$package/SKILL.md" "$skill"
  fi
  if [ "$client" = codex ];then
    # This disposable account is deliberately not registered with launchd.
    "$target/release/agent-wake" doctor >"$scratch/state" 2>/dev/null || :
    test "$(plutil -extract codex_skill raw "$scratch/state")" = true
  fi
  ln "$skill" "$scratch/other"
  fail "$client" uninstall
  fail "$client" upgrade
  rm "$scratch/other"
  echo 'owner edits' >>"$skill"
  fail "$client" install
  fail "$client" upgrade
  fail "$client" check
  fail "$client" uninstall
  grep -Fxq 'owner edits' "$skill"
  cp "$package/SKILL.md" "$skill"
  touch "$dir/local-file"
  sh "$bin" "$client" uninstall >/dev/null
  test -f "$dir/local-file"
  fail "$client" install
  rm "$dir/local-file"
  rmdir "$dir"
  ln -s "$scratch" "$dir"
  fail "$client" install
  fail "$client" upgrade
  fail "$client" uninstall
  test ! -e "$scratch/SKILL.md"
  rm "$dir"
  # Optional integration must work from an unpacked copy with a new home.
  other="$HOME/$base/skills/tasks"
  mkdir "$other"
  printf '%s\n' '---' 'name: tasks' 'description: Run background jobs' '---' '# Build' >"$other/SKILL.md"
  cp "$other/SKILL.md" "$scratch/unlinked"
  sh "$bin" "$client" plan >"$scratch/plan"
  test ! -e "$dir"
  test "$(plutil -extract summary.ready raw "$scratch/plan")" = 1
  fail "$client" install-linked --only missing
  fail "$client" install-linked --help
  fail "$client" install-linked --table
  sh "$bin" "$client" plan --table |grep "1 ready" >/dev/null
  test ! -e "$dir"
  sh "$bin" "$client" install-linked >"$scratch/result"
  test "$(plutil -extract modified raw "$scratch/result")" = 1
  sh "$bin" "$client" check-links >"$scratch/result"
  test "$(plutil -extract summary.linked raw "$scratch/result")" = 1
  sh "$bin" "$client" install-linked >"$scratch/result"
  test "$(plutil -extract modified raw "$scratch/result")" = 0
  sh "$bin" "$client" unlink >"$scratch/result"
  cmp "$scratch/unlinked" "$other/SKILL.md"
  sh "$bin" "$client" uninstall >/dev/null
  rm "$other/SKILL.md"
  rmdir "$other"
done
native="$HOME/.copilot/skills/build"
mkdir -p "$native"
cp "$scratch/unlinked" "$native/SKILL.md"
fail codex install-linked --include copilot
fail agents install-linked --include unknown
fail agents install-linked --only copilot/build
fail agents install-linked --include grok --only copilot/build
test ! -e "$HOME/.agents/skills/agent-wake"
sh "$bin" agents install-linked --include copilot --only copilot/build >"$scratch/result"
test "$(plutil -extract modified raw "$scratch/result")" = 1
sh "$bin" agents check-links --include copilot >"$scratch/result"
test "$(plutil -extract summary.linked raw "$scratch/result")" = 1
sh "$bin" codex check >/dev/null
sh "$bin" agents unlink --include copilot >"$scratch/result"
cmp "$scratch/unlinked" "$native/SKILL.md"
sh "$bin" agents uninstall >/dev/null
printf 'Skill installation, customization and removal checks passed\n'
