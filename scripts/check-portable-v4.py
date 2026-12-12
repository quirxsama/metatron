#!/usr/bin/env python3
"""Read-only check of the portable V4 package and contract."""

from pathlib import Path
import re
import sys

ROOT = Path(__file__).resolve().parents[1]
SKILL = ROOT / "metatron/SKILL.md"
REFERENCE = ROOT / "metatron/references/portable-v4.md"

ROLES = {
    "SCOUT": "URIEL",
    "VISIONARY": "JOPHIEL",
    "ARCHITECT": "RAZIEL",
    "FORGE": "MICHAEL",
    "ORACLE": "GABRIEL",
    "SENTINEL": "RAPHAEL",
}
DECISIONS = ("APPROVE", "GUIDE", "REDIRECT", "DEFER", "SELF-RESOLVE")
# Canonical SpecialistRequest field names; portable prose must not rename them.
REQUEST_FIELDS = (
    "requester",
    "requested",
    "goal",
    "blocker",
    "evidence",
    "attempts_made",
    "proposed_reads",
    "proposed_writes",
    "deliverable",
)
# Terms the portable SKILL.md summary must keep from the canonical protocol.
SKILL_TERMS = (
    "goal",
    "blocker",
    "evidence",
    "deliverable",
    "proposed reads",
    "proposed writes",
)
COMMANDS = (
    "metatron validate",
    "metatron init",
    "metatron status",
    "metatron normal preview",
    "metatron normal step",
    "metatron normal recheck",
    "metatron routing compile",
    "metatron routing preview",
    "metatron routing activate",
    "metatron routing reserve",
    "metatron routing status",
)


def frontmatter(text):
    if not text.startswith("---\n"):
        return ""
    end = text.find("\n---\n", 4)
    return text[4:end] if end != -1 else ""


def main():
    errors = []
    if not SKILL.is_file():
        print("missing metatron/SKILL.md", file=sys.stderr)
        return 1
    skill = SKILL.read_text(encoding="utf-8")
    header = frontmatter(skill)
    if not re.search(r"^name:\s*metatron\s*$", header, re.MULTILINE):
        errors.append("SKILL.md: frontmatter name is not metatron")
    if not re.search(r"^\s+version:\s*'4\.0\.0'\s*$", header, re.MULTILINE):
        errors.append("SKILL.md: metadata.version is not '4.0.0'")
    if not (ROOT / "LICENSE").is_file():
        errors.append("missing LICENSE")

    for role, angel in ROLES.items():
        profile = ROOT / f"metatron/agents/{role.lower()}.md"
        if not profile.is_file():
            errors.append(f"missing profile {profile.relative_to(ROOT)}")
            continue
        first = profile.read_text(encoding="utf-8").splitlines()[0]
        if first != f"# {role} — {angel}":
            errors.append(f"{profile.name}: unexpected heading {first!r}")

    for target in re.findall(r"`((?:references|agents)/[^`]+\.md)`", skill):
        if "<" in target:
            continue
        if not (ROOT / "metatron" / target).is_file():
            errors.append(f"SKILL.md: missing linked file {target}")

    for decision in DECISIONS:
        if f"`{decision}`" not in skill:
            errors.append(f"SKILL.md: missing decision {decision}")
    for term in SKILL_TERMS:
        if term not in skill:
            errors.append(f"SKILL.md: missing request term {term!r}")

    if not REFERENCE.is_file():
        errors.append("missing metatron/references/portable-v4.md")
    else:
        reference = REFERENCE.read_text(encoding="utf-8")
        for role, angel in ROLES.items():
            if role not in reference or angel not in reference:
                errors.append(f"portable-v4.md: missing {role} / {angel}")
        for decision in DECISIONS:
            if f"`{decision}`" not in reference:
                errors.append(f"portable-v4.md: missing decision {decision}")
        for field in REQUEST_FIELDS:
            if f"{field}:" not in reference:
                errors.append(f"portable-v4.md: missing request field {field}")
        for command in COMMANDS:
            if command not in reference:
                errors.append(f"portable-v4.md: missing command {command}")

    if errors:
        for error in errors:
            print(f"error: {error}", file=sys.stderr)
        return 1
    print("ok: portable v4 package and contract checks passed")
    return 0


if __name__ == "__main__":
    sys.exit(main())
