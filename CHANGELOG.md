# Changelog

## 3.0.0 — Metatron identity and multi-host packaging

- Established **METATRON** as the sole conductor identity throughout package metadata,
  skill content, helper CLI, paths, documentation, tests and installers.
- Reserved METATRON for the conductor and assigned **RAZIEL** to the ARCHITECT worker,
  eliminating the previous identity collision.
- Standardized the skill directory and helper as `metatron/` and `metatron.py`.
- Added global installation for Codex, Claude Code, OpenCode, Gemini CLI and Cursor.
- Added platform selection, dry-run, conflict refusal and backup-before-replacement behavior.
- Kept native OpenCode child-agent profiles as an optional separate adapter; the ARCHITECT
  child-agent ID is `raziel`.
- Updated plan schema, examples, role maps, tests and all documentation to the new identity.
