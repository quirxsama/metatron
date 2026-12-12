#!/bin/sh
# Install the Metatron Agent Skill into global skill roots used by supported agents.
set -eu
base=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
dry=0
replace=0
platforms='codex,claude,opencode,gemini,cursor'
usage() {
  cat <<'USAGE'
Usage: sh install.sh [--dry-run] [--replace] [--platforms LIST]

Installs only the portable Metatron skill (no Rust binaries or native agents).
By default installs globally for all supported Agent Skills hosts:
  codex,claude,opencode,gemini,cursor

Options:
  --dry-run          Show targets without changing files
  --replace          Back up and replace existing Metatron skill directories
  --platforms LIST   Comma-separated subset of supported hosts
USAGE
  exit 2
}
while [ "$#" -gt 0 ]; do
  case $1 in
    --dry-run) dry=1; shift ;;
    --replace) replace=1; shift ;;
    --platforms) [ "$#" -ge 2 ] || usage; platforms=$2; shift 2 ;;
    -h|--help) usage ;;
    *) usage ;;
  esac
done
[ -f "$base/metatron/SKILL.md" ] || { echo 'Missing metatron/SKILL.md' >&2; exit 1; }
[ -f "$base/LICENSE" ] || { echo 'Missing MIT notice: LICENSE' >&2; exit 1; }
command -v python3 >/dev/null 2>&1 || { echo 'Python 3 required' >&2; exit 1; }
for plan in "$base"/metatron/examples/*.json; do
  python3 "$base/metatron/scripts/metatron.py" validate "$plan" >/dev/null
done
backup_root=${METATRON_BACKUP_ROOT:-"$HOME/.local/state/metatron/backups"}
old_ifs=$IFS; IFS=','
set -- $platforms
IFS=$old_ifs
[ "$#" -gt 0 ] || usage
# Resolve each host's documented user-level skill directory.
targets=''
for platform do
  case $platform in
    codex) root=${AGENTS_SKILLS_HOME:-"$HOME/.agents/skills"} ;;
    claude) root=${CLAUDE_CONFIG_DIR:-"$HOME/.claude"}/skills ;;
    opencode) config_home=${XDG_CONFIG_HOME:-"$HOME/.config"}; config_home=${config_home%/}; root=$config_home/opencode/skills ;;
    gemini) root=${GEMINI_CLI_HOME:-"$HOME/.gemini"}/skills ;;
    cursor) root=${CURSOR_CONFIG_DIR:-"$HOME/.cursor"}/skills ;;
    *) echo "Unsupported platform: $platform" >&2; exit 2 ;;
  esac
  target=$root/metatron
  case "$targets|" in *"|$target|"*) echo "Duplicate target: $target" >&2; exit 1;; esac
  targets="$targets|$target"
done
# Validate every target before mutating any of them.
old_ifs=$IFS; IFS='|'; set -- $targets; IFS=$old_ifs
for target do
  [ -n "$target" ] || continue
  if [ -L "$target" ]; then echo "Refusing symlink target: $target" >&2; exit 1; fi
  if [ -e "$target" ] && [ ! -d "$target" ]; then echo "Target is not a directory: $target" >&2; exit 1; fi
  if [ -e "$target" ] && [ "$replace" -ne 1 ]; then
    echo "Existing Metatron skill found: $target (use --replace to back it up and replace)" >&2
    exit 1
  fi
  printf '%s %s\n' "$( [ -e "$target" ] && echo REPLACE || echo INSTALL )" "$target"
done
[ "$dry" -eq 0 ] || { echo 'Dry run: no changes.'; exit 0; }
for target do
  [ -n "$target" ] || continue
  parent=$(dirname -- "$target")
  mkdir -p -- "$parent"
  backup=''
  stage=$(mktemp -d "$parent/.metatron-stage.XXXXXXXX")
  cleanup() { [ ! -d "$stage" ] || rm -rf -- "$stage"; }
  trap cleanup 0 HUP INT TERM
  if ! cp -R -- "$base/metatron/." "$stage/" || ! cp -- "$base/LICENSE" "$stage/LICENSE"; then
    echo "Install failed: $target (package copy)" >&2
    exit 1
  fi
  # Interpreter-specific bytecode is local build output, not package content.
  if ! find "$stage" -type f \( -name '*.pyc' -o -name '*.pyo' \) -exec rm -f -- {} +; then
    echo "Install failed: $target (bytecode prune)" >&2
    exit 1
  fi
  find "$stage" -depth -type d -name __pycache__ -exec rmdir -- {} + 2>/dev/null || true
  if [ -e "$target" ]; then
    mkdir -p -- "$backup_root"
    backup=$(mktemp -d "$backup_root/$(basename -- "$parent")-XXXXXXXX")
    if ! mv -- "$target" "$backup/metatron"; then
      rmdir -- "$backup" 2>/dev/null || true
      echo "Install failed: $target (backup move)" >&2
      exit 1
    fi
    printf 'Backup: %s/metatron\n' "$backup"
  fi
  if ! mv -- "$stage" "$target"; then
    restored=0
    if [ -n "$backup" ] && [ ! -e "$target" ] && mv -- "$backup/metatron" "$target"; then
      restored=1
      rmdir -- "$backup" 2>/dev/null || true
    fi
    if [ "$restored" -eq 1 ]; then
      echo "Install failed: $target (previous skill restored)" >&2
    elif [ -n "$backup" ]; then
      echo "Install failed: $target (backup kept at $backup/metatron)" >&2
    else
      echo "Install failed: $target" >&2
    fi
    exit 1
  fi
  trap - 0 HUP INT TERM
  echo "Installed: $target"
done
printf 'Metatron portable skill 4.0.0 installed. Start a new session in the target agent.\n'
