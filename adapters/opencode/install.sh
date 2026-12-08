#!/bin/sh
# Explicitly install native Archangel agents into an OpenCode project or global directory.
set -eu
base=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
mode=''
project=''
dry=0
replace=0
usage() {
  echo 'Usage: sh install.sh (--global | --project DIR) [--dry-run] [--replace]' >&2
  exit 2
}
while [ "$#" -gt 0 ]; do
  case $1 in
    --global)
      [ -z "$mode" ] || usage
      mode=global
      shift
      ;;
    --project)
      [ -z "$mode" ] && [ "$#" -ge 2 ] || usage
      mode=project
      project=$2
      shift 2
      ;;
    --dry-run)
      dry=1
      shift
      ;;
    --replace)
      replace=1
      shift
      ;;
    *) usage ;;
  esac
done
[ -n "$mode" ] || usage
if [ "$mode" = global ]; then
  config_home=${XDG_CONFIG_HOME:-"$HOME/.config"}
  config_home=${config_home%/}
  target=$config_home/opencode/agents
else
  [ -d "$project" ] || { echo "Project directory does not exist: $project" >&2; exit 1; }
  project=$(CDPATH= cd -- "$project" && pwd)
  target=$project/.opencode/agents
fi
[ ! -L "$target" ] || { echo "Refusing symlink target: $target" >&2; exit 1; }
set -- "$base"/agents/*.md
[ -f "$1" ] || { echo 'No agent profiles found.' >&2; exit 1; }
conflicts=''
for source do
  name=$(basename -- "$source")
  if [ -L "$target/$name" ]; then
    echo "Refusing symlink agent file: $target/$name" >&2
    exit 1
  fi
  if [ -e "$target/$name" ]; then
    conflicts="$conflicts\n  $target/$name"
  fi
done
printf 'OpenCode agent target: %s\n' "$target"
for source do
  name=$(basename -- "$source")
  if [ -e "$target/$name" ]; then
    printf '  REPLACE %s\n' "$name"
  else
    printf '  INSTALL %s\n' "$name"
  fi
done
if [ -n "$conflicts" ] && [ "$replace" -ne 1 ]; then
  if [ "$dry" -eq 1 ]; then
    printf 'Dry run only. Existing files require --replace:%b\n' "$conflicts"
    exit 0
  fi
  printf 'Existing agent files detected. Nothing changed. Re-run with --replace to back them up first:%b\n' "$conflicts" >&2
  exit 1
fi
if [ "$dry" -eq 1 ]; then
  echo 'Dry run: no changes.'
  exit 0
fi
mkdir -p -- "$target"
backup=''
if [ -n "$conflicts" ]; then
  backup_root=${METATRON_OPENCODE_BACKUP_ROOT:-"$HOME/.local/state/metatron/opencode-agent-backups"}
  mkdir -p -- "$backup_root"
  backup=$(mktemp -d "$backup_root/agents-XXXXXXXX")
  for source do
    name=$(basename -- "$source")
    if [ -e "$target/$name" ]; then
      cp -p -- "$target/$name" "$backup/$name"
    fi
  done
  printf 'Existing profiles backed up to: %s\n' "$backup"
fi
stage=$(mktemp -d "$target/.metatron-agent-stage.XXXXXXXX")
cleanup() { if [ -d "$stage" ]; then rm -rf -- "$stage"; fi; }
trap cleanup 0
for source do
  cp -- "$source" "$stage/$(basename -- "$source")"
done
for staged in "$stage"/*.md; do
  mv -f -- "$staged" "$target/$(basename -- "$staged")"
done
printf 'Installed six Metatron 3.0.0 Archangels. Restart or refresh OpenCode agent discovery if needed.\n'
