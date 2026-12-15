#!/bin/sh
# Make a local source release from the committed Agent Wake tree, even when
# that tree is only part of a larger checkout. This command never publishes.
set -eu
umask 077
export LC_ALL=C COPYFILE_DISABLE=1
unset GZIP TAR_OPTIONS
die() { echo "$*" >&2; exit 1; }
[ "$#" -eq 0 ] || die 'Usage: sh packaging/source.sh'
root=$(CDPATH='' cd -- "$(dirname -- "$0")/../.." && pwd -P)
cd "$root"
manifest=service/packaging/source-files.txt
{ [ -f "$manifest" ] && [ -f SKILL.md ] && [ -f service/Cargo.toml ]; } || die 'Use a complete Agent Wake checkout'
commit=$(git rev-parse --verify 'HEAD^{commit}')
checkout=$(git rev-parse --show-toplevel)
prefix=$(git rev-parse --show-prefix)
tree=$(git rev-parse --verify "$commit:${prefix%/}")
[ "$(git cat-file -t "$tree")" = tree ] || die 'Expected a source tree'
changes=$(git status --porcelain --untracked-files=normal -- .)
[ -z "$changes" ] || die 'Review uncommitted changes before packaging'
version=$(sed -n 's/^version = "\([0-9][0-9.]*\)"$/\1/p' service/Cargo.toml)
case "$version" in ''|*[!0-9.]*) die 'Invalid package version';; esac
grep -Fx "## $version" CHANGELOG.md >/dev/null || die 'Update the change log'
locked=$(awk -F '"' '$2=="agent-wake" {getline; print $2; exit}' service/Cargo.lock)
[ "$locked" = "$version" ] || die 'Check the lockfile version'
reader=$(plutil -extract CFBundleShortVersionString raw -o - service/packaging/Reader-Info.plist)
[ "$reader" = "$version" ] || die 'Check the reader version'
dashboard=$(plutil -extract CFBundleShortVersionString raw -o - service/packaging/Dashboard-Info.plist)
[ "$dashboard" = "$version" ] || die 'Check the dashboard version'
epoch=${SOURCE_DATE_EPOCH:-$(git show -s --format=%ct "$commit")}
case "$epoch" in ''|*[!0-9]*) die 'Set SOURCE_DATE_EPOCH to Unix seconds';; esac
case "${TMPDIR:-/tmp}" in /*) ;; *) die 'Absolute TMPDIR required';; esac
dir=$(mktemp -d "${TMPDIR:-/tmp}/agent-wake-source.XXXXXXXX")
trap 'rm -rf "$dir"' EXIT
trap 'exit 1' INT TERM HUP
work="$dir/staging"
mkdir "$work"
git ls-tree -r --full-tree --format='%(objectmode) %(objectname) %(path)' "$tree" > "$work/objects"
awk 'NF!=3 || $1 !~ /^100(644|755)$/ || $3 !~ /^[A-Za-z0-9._\/-]+$/ {exit 1} {print $3}' \
  "$work/objects" > "$work/paths" || die 'Only reviewed regular files are supported'
sort "$work/paths" > "$work/sorted"
cmp "$manifest" "$work/sorted" >&2 || die 'Review the source file list'
package=agent-wake-$version
archive=Agent-Wake-$version-source.tar.gz
# A tree object has no parent commit, author, branch or remote information.
git -C "$checkout" -c tar.umask=0022 archive --format=tar --mtime="@$epoch" --prefix="$package/" "$tree" > "$work/source.tar"
gzip -n -9 < "$work/source.tar" > "$dir/$archive"
tar -xzf "$dir/$archive" -C "$work"
extracted=$work/$package
(cd "$extracted" && find . -type f -print) > "$work/found"
sed 's@^\./@@' "$work/found" | sort > "$work/files"
cmp "$manifest" "$work/files" >&2 || die 'Archive file list mismatch'
while read -r mode hash path; do
  file=$extracted/$path
  { [ -f "$file" ] && [ ! -L "$file" ]; } || die 'Expected an extracted regular file'
  [ "$(git hash-object --no-filters "$file")" = "$hash" ] || die "Content mismatch in $path"
  case "$mode" in
    100755) [ -x "$file" ] || die "Missing executable permission in $path";;
    100644) [ ! -x "$file" ] || die "Unexpected executable permission in $path";;
  esac
done < "$work/objects"
(cd "$dir" && shasum -a 256 "$archive" >"$archive.sha256" && shasum -a 256 -c "$archive.sha256" >&2)
rm -rf "$work"
trap - EXIT INT TERM HUP
printf '%s\n' "$dir"
