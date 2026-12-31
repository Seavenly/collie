"""Exercise the development installer's swap, retention and plan without touching real apps."""
import os
from pathlib import Path
import runpy
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

SCRIPT = Path(__file__).with_name("dev-install.py")
dev = runpy.run_path(str(SCRIPT))


class DevInstallTest(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)

    def bundle(self, path, marker):
        (path / "Contents/MacOS").mkdir(parents=True)
        (path / "Contents/MacOS/collie-desktop").write_text(marker)
        return path

    def test_swap_keeps_previous_and_prunes_oldest(self):
        backups = self.root / "previous"
        for stamp in ("20260101-000000", "20260102-000000", "20260103-000000"):
            self.bundle(backups / f"Collie 0.1.0 {stamp}.app", stamp)
        app = self.bundle(self.root / "Collie.app", "old")
        staged = self.bundle(self.root / "Collie.next.app", "new")
        previous = dev["swap"](app, staged, backups, "0.2.0")
        self.assertEqual((app / "Contents/MacOS/collie-desktop").read_text(), "new")
        self.assertEqual((previous / "Contents/MacOS/collie-desktop").read_text(), "old")
        self.assertFalse(staged.exists())
        kept = sorted(p.name for p in backups.iterdir())
        self.assertEqual(len(kept), 3)
        self.assertNotIn("Collie 0.1.0 20260101-000000.app", kept)
        self.assertIn(previous.name, kept)

    def test_failed_swap_restores_the_installed_app(self):
        app = self.bundle(self.root / "Collie.app", "old")
        # A missing staged bundle makes the final rename fail after the move aside.
        with self.assertRaises(OSError):
            dev["swap"](app, self.root / "missing.app", self.root / "previous", "0.2.0")
        self.assertEqual((app / "Contents/MacOS/collie-desktop").read_text(), "old")

    def test_prune_ignores_links_and_other_files(self):
        folder = self.root / "previous"
        folder.mkdir()
        (folder / "notes.txt").write_text("keep")
        target = self.bundle(self.root / "elsewhere.app", "x")
        (folder / "Collie 0.1.0 20260101-000000.app").symlink_to(target)
        dev["prune"](folder, keep=0)
        self.assertTrue((folder / "notes.txt").exists())
        self.assertTrue(target.exists())

    def test_local_env_pins_toolchain_and_drops_release_marker(self):
        pinned = Path("/toolchains/pinned/bin/cargo")
        with patch.dict("os.environ", COLLIE_RELEASE_REVISION="a" * 40, RUSTUP_TOOLCHAIN="1.0.0"), \
                patch.dict(dev["local_env"].__globals__, pinned_cargo=lambda channel: pinned):
            env = dev["local_env"]()
        self.assertNotIn("COLLIE_RELEASE_REVISION", env)
        self.assertEqual(env["RUSTUP_TOOLCHAIN"], dev["toolchain"]())
        self.assertTrue(env["PATH"].startswith("/toolchains/pinned/bin" + os.pathsep))

    def test_dry_run_orders_server_before_app(self):
        home = self.root / "home"
        self.bundle(home / "Applications/Collie.app", "old")
        (home / "Applications/Collie.app/Contents/Resources").mkdir()
        result = subprocess.run([sys.executable, SCRIPT, "--dry-run"], capture_output=True, text=True,
                                env={"HOME": str(home), "PATH": os.environ["PATH"],
                                     "RUSTUP_HOME": os.environ.get("RUSTUP_HOME", str(Path.home() / ".rustup"))})
        if "rustup" in result.stderr:
            self.skipTest("rustup with the pinned toolchain is not installed")
        if sys.platform != "darwin":
            self.assertIn("for macOS", result.stderr)
            return
        self.assertEqual(result.returncode, 0, result.stderr)
        steps = [line for line in result.stdout.splitlines() if line.startswith("+ ")]
        self.assertIn("install-server.py", steps[0])
        self.assertTrue(any("cargo build --release --locked --bin collie-desktop" in s for s in steps))
        self.assertTrue(any("package-mac.sh --from-app" in s for s in steps))
        self.assertIn("--check-connection", steps[-1])
        self.assertFalse((home / ".cache/collie/dev-install.lock").exists())


if __name__ == "__main__":
    unittest.main()
