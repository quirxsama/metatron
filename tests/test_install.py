"""Smoke regression for install.sh: preview, install, replace, backup and rollback.

Every run uses an isolated HOME and backup root under the approved scratch
directory, so the developer's real skill directories are never touched.
"""

import os
from pathlib import Path
import re
import shutil
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]
INSTALLER = ROOT / "install.sh"
SKILL = ROOT / "metatron/SKILL.md"
LICENSE = ROOT / "LICENSE"

# Keep generated state inside the approved scratch directory when it exists.
SCRATCH = Path("/tmp/opencode")

MISSING_TOOL = None
if shutil.which("sh") is None:
    MISSING_TOOL = "POSIX sh is not available"
elif shutil.which("python3") is None:
    MISSING_TOOL = "python3 is not available"


def metadata_version(text):
    header = text.split("\n---\n", 1)[0]
    found = re.search(r"^\s+version:\s*'([0-9]+\.[0-9]+\.[0-9]+)'\s*$", header, re.MULTILINE)
    if not found:
        raise AssertionError("SKILL.md has no metadata.version")
    return found.group(1)


@unittest.skipIf(MISSING_TOOL, MISSING_TOOL or "")
class InstallTests(unittest.TestCase):
    def setUp(self):
        parent = SCRATCH if SCRATCH.is_dir() else None
        self.tmp = Path(tempfile.mkdtemp(prefix="metatron-install-", dir=parent))
        self.addCleanup(shutil.rmtree, self.tmp, ignore_errors=True)
        self.home = self.tmp / "home"
        self.home.mkdir()
        self.backup_root = self.home / ".local/state/metatron/backups"
        self.env = dict(os.environ)
        self.env.update(
            {
                "HOME": str(self.home),
                "XDG_CONFIG_HOME": str(self.home / ".config"),
                "AGENTS_SKILLS_HOME": str(self.home / ".agents/skills"),
                "CLAUDE_CONFIG_DIR": str(self.home / ".claude"),
                "GEMINI_CLI_HOME": str(self.home / ".gemini"),
                "CURSOR_CONFIG_DIR": str(self.home / ".cursor"),
                "METATRON_BACKUP_ROOT": str(self.backup_root),
                "PYTHONDONTWRITEBYTECODE": "1",
            }
        )
        self.skill = self.home / ".config/opencode/skills/metatron"
        self.targets = (
            self.home / ".agents/skills/metatron",
            self.home / ".claude/skills/metatron",
            self.home / ".config/opencode/skills/metatron",
            self.home / ".gemini/skills/metatron",
            self.home / ".cursor/skills/metatron",
        )

    def run_installer(self, *args, script=INSTALLER):
        return subprocess.run(
            ["sh", str(script), *args],
            cwd=str(ROOT),
            env=self.env,
            capture_output=True,
            text=True,
        )

    def copy_package(self):
        """Disposable copy of the package, so failure injection never touches ROOT."""
        package = self.tmp / "package"
        package.mkdir()
        shutil.copy2(INSTALLER, package / "install.sh")
        shutil.copy2(LICENSE, package / "LICENSE")
        shutil.copytree(ROOT / "metatron", package / "metatron")
        return package

    def install_opencode(self):
        result = self.run_installer("--platforms", "opencode")
        self.assertEqual(result.returncode, 0, result.stderr)
        return result

    def test_dry_run_lists_all_hosts_without_writing(self):
        result = self.run_installer("--dry-run")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("Dry run: no changes.", result.stdout)
        for target in self.targets:
            self.assertIn(f"INSTALL {target}", result.stdout)
            self.assertFalse(target.exists(), target)

    def test_install_reports_version_copies_license_and_contract(self):
        result = self.run_installer("--platforms", "opencode")
        self.assertEqual(result.returncode, 0, result.stderr)
        version = metadata_version(SKILL.read_text(encoding="utf-8"))
        self.assertIn(f"Metatron portable skill {version} installed.", result.stdout)

        installed = (self.skill / "SKILL.md").read_text(encoding="utf-8")
        self.assertEqual(metadata_version(installed), version)
        self.assertTrue((self.skill / "references/portable-v4.md").is_file())
        self.assertEqual((self.skill / "LICENSE").read_bytes(), LICENSE.read_bytes())

    def test_existing_install_is_refused_without_replace(self):
        self.assertEqual(self.run_installer("--platforms", "opencode").returncode, 0)
        marker = self.skill / "local-marker.txt"
        marker.write_text("previous release", encoding="utf-8")
        before = (self.skill / "SKILL.md").read_bytes()

        result = self.run_installer("--platforms", "opencode")
        self.assertEqual(result.returncode, 1)
        self.assertIn("Existing Metatron skill found", result.stderr)
        self.assertIn("--replace", result.stderr)
        self.assertTrue(marker.is_file())
        self.assertEqual((self.skill / "SKILL.md").read_bytes(), before)

    def test_replace_backs_up_and_package_rollback_restores_previous(self):
        first = self.run_installer("--platforms", "opencode")
        self.assertEqual(first.returncode, 0, first.stderr)
        marker = self.skill / "local-marker.txt"
        marker.write_text("previous release", encoding="utf-8")

        replaced = self.run_installer("--platforms", "opencode", "--replace")
        self.assertEqual(replaced.returncode, 0, replaced.stderr)
        backups = list(self.backup_root.glob("*/metatron"))
        self.assertEqual(len(backups), 1, backups)
        backup = backups[0]
        self.assertIn(f"Backup: {backup}", replaced.stdout)
        self.assertEqual(
            (backup / "local-marker.txt").read_text(encoding="utf-8"), "previous release"
        )
        self.assertFalse((self.skill / "local-marker.txt").exists())
        self.assertTrue((self.skill / "SKILL.md").is_file())

        # Documented rollback is a package restore, not a data migration.
        shutil.rmtree(self.skill)
        shutil.move(str(backup), str(self.skill))
        self.assertEqual(
            (self.skill / "local-marker.txt").read_text(encoding="utf-8"), "previous release"
        )

    def test_duplicate_destination_is_refused_before_any_write(self):
        result = self.run_installer("--platforms", "opencode,opencode")
        self.assertEqual(result.returncode, 1)
        self.assertIn("Duplicate target", result.stderr)
        self.assertFalse(self.skill.exists())
        self.assertFalse(self.backup_root.exists())

    def test_duplicate_destination_across_hosts_is_refused(self):
        self.env["AGENTS_SKILLS_HOME"] = str(self.home / ".config/opencode/skills")
        result = self.run_installer("--platforms", "codex,opencode")
        self.assertEqual(result.returncode, 1)
        self.assertIn("Duplicate target", result.stderr)
        self.assertFalse(self.skill.exists())

    def test_install_skips_local_bytecode(self):
        package = self.copy_package()
        bytecode = package / "metatron/scripts/__pycache__/junk.cpython-314.pyc"
        bytecode.parent.mkdir(exist_ok=True)
        bytecode.write_bytes(b"\x00stale")
        (package / "metatron/scripts/loose.pyc").write_bytes(b"\x00stale")

        result = self.run_installer("--platforms", "opencode", script=package / "install.sh")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(list(self.skill.rglob("__pycache__")), [])
        self.assertEqual(list(self.skill.rglob("*.pyc")), [])
        self.assertTrue((self.skill / "references/portable-v4.md").is_file())
        self.assertTrue((self.skill / "scripts/metatron.py").is_file())

    @unittest.skipIf(not hasattr(os, "geteuid") or os.geteuid() == 0, "root bypasses permissions")
    def test_failed_package_copy_preserves_existing_target(self):
        self.install_opencode()
        marker = self.skill / "local-marker.txt"
        marker.write_text("previous release", encoding="utf-8")
        package = self.copy_package()
        blocked = package / "metatron/agents"
        blocked.chmod(0o000)
        self.addCleanup(blocked.chmod, 0o755)

        result = self.run_installer(
            "--platforms", "opencode", "--replace", script=package / "install.sh"
        )
        self.assertEqual(result.returncode, 1)
        self.assertIn(f"Install failed: {self.skill}", result.stderr)
        self.assertEqual(marker.read_text(encoding="utf-8"), "previous release")
        self.assertTrue((self.skill / "SKILL.md").is_file())
        self.assertEqual(list(self.backup_root.glob("*/metatron")), [])
        self.assertEqual(
            list((self.home / ".config/opencode/skills").glob(".metatron-stage.*")), []
        )

    def test_failed_install_move_restores_previous_target(self):
        self.install_opencode()
        marker = self.skill / "local-marker.txt"
        marker.write_text("previous release", encoding="utf-8")
        real_mv = shutil.which("mv")
        self.assertIsNotNone(real_mv)
        bindir = self.tmp / "bin"
        bindir.mkdir()
        wrapper = bindir / "mv"
        wrapper.write_text(
            "#!/bin/sh\n"
            "for arg do\n"
            "  case $arg in */.metatron-stage.*)\n"
            "    echo 'injected mv failure' >&2; exit 1;;\n"
            "  esac\n"
            "done\n"
            f'exec "{real_mv}" "$@"\n',
            encoding="utf-8",
        )
        wrapper.chmod(0o755)
        self.env["PATH"] = f"{bindir}:{os.environ['PATH']}"

        result = self.run_installer("--platforms", "opencode", "--replace")
        self.assertEqual(result.returncode, 1)
        self.assertIn(f"Install failed: {self.skill}", result.stderr)
        self.assertEqual(marker.read_text(encoding="utf-8"), "previous release")
        self.assertTrue((self.skill / "SKILL.md").is_file())
        self.assertEqual(list(self.backup_root.glob("*/metatron")), [])
        self.assertEqual(list(self.backup_root.iterdir()), [])
        self.assertEqual(
            list((self.home / ".config/opencode/skills").glob(".metatron-stage.*")), []
        )


if __name__ == "__main__":
    unittest.main()
