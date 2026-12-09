#!/bin/sh
# Build the Community source archive and its checksum from a clean checkout.
set -eu
root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
output=dist
usage() {
  cat <<'USAGE'
Usage: sh scripts/release.sh [--output DIR]

Archives the tree committed in HEAD as metatron-<version>.tar.gz and writes
SHA256SUMS beside it. The version comes from [workspace.package] in Cargo.toml.
Refuses a worktree that is not clean. Does not build, install, sign or use the
network.

Options:
  --output DIR   Directory for the archive and SHA256SUMS (default: dist)
USAGE
}
while [ $# -gt 0 ]; do
  case $1 in
    -h|--help) usage; exit 0 ;;
    --output)
      [ $# -ge 2 ] || { echo 'Missing value for --output' >&2; exit 2; }
      output=$2
      shift 2
      ;;
    *) echo "Unknown argument: $1" >&2; usage >&2; exit 2 ;;
  esac
done
# Normalize the directory so it compares equal to the paths Git reports.
while [ "${output%/}" != "$output" ]; do output=${output%/}; done
while [ "${output#./}" != "$output" ]; do output=${output#./}; done
[ -n "$output" ] || { echo 'Empty output directory' >&2; exit 2; }
cd "$root"
for tool in git tar awk; do
  command -v "$tool" >/dev/null 2>&1 || { echo "$tool required" >&2; exit 1; }
done
sha256() {
  if command -v sha256sum >/dev/null 2>&1; then
    sha256sum "$1"
  elif command -v shasum >/dev/null 2>&1; then
    shasum -a 256 "$1"
  else
    echo 'sha256sum or shasum required' >&2
    exit 1
  fi
}
version=$(awk '
  /^\[workspace\.package\]$/ { inside = 1; next }
  /^\[/ { inside = 0 }
  inside && $1 == "version" { gsub(/"/, "", $3); print $3; exit }
' Cargo.toml)
[ -n "$version" ] || { echo 'No version in [workspace.package] of Cargo.toml' >&2; exit 1; }
# A previous build in the output directory is not source dirt. NUL-delimited
# status is unquoted, so paths with spaces compare literally. The prefix goes
# through the environment because awk's -v expands backslash escapes, which
# could turn one path into another.
dirty=$(git status --porcelain -z |
  tr '\000' '\n' |
  PREFIX="?? $output/" awk 'BEGIN { prefix = ENVIRON["PREFIX"] } index($0, prefix) == 1 { next } { print }')
[ -z "$dirty" ] || {
  echo 'Worktree is not clean; commit or discard these changes first:' >&2
  printf '%s\n' "$dirty" >&2
  exit 1
}
mkdir -p "$output"
archive="metatron-$version.tar.gz"
git archive --format=tar.gz --prefix="metatron-$version/" -o "$output/$archive" HEAD
members=$(tar -tzf "$output/$archive") || {
  echo "Cannot read $output/$archive" >&2
  exit 1
}
printf '%s\n' "$members" | grep -qxF "metatron-$version/LICENSE" || {
  echo "Archive is missing metatron-$version/LICENSE" >&2
  exit 1
}
( cd "$output" && sha256 "$archive" > SHA256SUMS )
printf 'Archive: %s/%s (%s bytes)\n' "$output" "$archive" "$(wc -c <"$output/$archive" | tr -d ' ')"
printf 'Checksum: %s/SHA256SUMS\n' "$output"
