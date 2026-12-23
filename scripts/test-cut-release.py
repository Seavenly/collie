"""Exercise the release coordinator without contacting GitHub or the live phone feed."""
from contextlib import chdir, redirect_stdout
import io
import os
from pathlib import Path
import subprocess
import sys
import tarfile
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import Mock, patch

import cut_release as cut


def make_packages(root, commit, component):
    for runner, target in cut.TARGETS.items():
        directory = root / runner
        directory.mkdir(parents=True)
        stem = f"collie-{component}-{commit[:12]}-{target}"
        file = directory / f"{stem}.tar.gz"
        with tarfile.open(file, "w:gz") as archive:
            for name, body in (("REVISION", commit.encode()), ("collie-server" if component == "server" else "collie", b"ok")):
                item = tarfile.TarInfo(stem + "/" + name)
                item.mode, item.size = 0o700, len(body)
                archive.addfile(item, io.BytesIO(body))
        (directory / "SHA256SUMS").write_text(f"{cut.digest(file)}  {file.name}\n")
    return file


class CutRelease(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.enterContext(chdir(tmp.name))
        self.enterContext(redirect_stdout(io.StringIO()))
        self.enterContext(patch.dict(os.environ, ANDROID_HOME="sdk", COLLIE_FIREBASE_CONFIG="app.json",
                                     GIT_CONFIG_GLOBAL=os.devnull, GIT_CONFIG_SYSTEM=os.devnull,
                                     GIT_AUTHOR_NAME="Test", GIT_AUTHOR_EMAIL="test@example.invalid",
                                     GIT_COMMITTER_NAME="Test", GIT_COMMITTER_EMAIL="test@example.invalid"))
        # A git hook or CI checkout can export repository pointers.
        for key in ("GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE", "GIT_COMMON_DIR"):
            os.environ.pop(key, None)

    def test_delayed_run_visibility(self):
        responses = [subprocess.CalledProcessError(1, "gh"), "abc"]
        with patch.object(cut, "read", side_effect=responses), patch.object(cut.time, "sleep") as sleep:
            cut.wait_for_run("7", "abc")
            sleep.assert_called_once_with(1)
        with patch.object(cut, "read", return_value="different"), self.assertRaises(ValueError):
            cut.wait_for_run("7", "abc")

    def test_reconnect_to_native_run(self):
        running = '[{"databaseId": 7, "status": "in_progress"}]'
        with patch.object(cut, "read", return_value=running):
            self.assertEqual(cut.existing_run("desktop-v1.0.0", "abc"), "7")
        success = '[{"databaseId": 7, "status": "completed", "conclusion": "success"}]'
        for expired in (False, True):
            assets = cut.json.dumps({"artifacts": [{"name": name, "expired": expired} for name in cut.TARGETS]})
            with patch.object(cut, "read", side_effect=[success, assets]):
                self.assertEqual(cut.existing_run("desktop-v1.0.0", "abc"), None if expired else "7")

    def test_bumps(self):
        self.assertEqual(cut.bump("0.2.9", "patch"), "0.2.10")
        self.assertEqual(cut.bump("0.2.9", "minor"), "0.3.0")
        self.assertEqual(cut.bump("0.2.9", "major"), "1.0.0")

    def test_cargo_failure_restores_files(self):
        manifest = cut.CARGO["desktop"]
        lock = manifest.with_suffix(".lock")
        manifest.write_text('[package]\nname = "collie"\nversion = "0.1.0"\n')
        lock.write_text("before")
        with patch.object(cut, "run", side_effect=ValueError("cargo failed")), self.assertRaises(ValueError):
            cut.change_versions({"desktop": "0.2.0"})
        self.assertEqual(cut.version("desktop"), "0.1.0")
        self.assertEqual(lock.read_text(), "before")

    def test_native_integrity(self):
        root = Path("artifacts")
        commit = "b" * 40
        file = make_packages(root, commit, "server")
        self.assertEqual(len(cut.packages(root, "server", commit)), 3)
        with self.assertRaises(ValueError):
            cut.packages(root, "server", commit[:12] + "1" * 28)
        file.write_bytes(b"corrupt")
        with self.assertRaises(ValueError):
            cut.packages(root, "server", commit)
        file.unlink()
        with self.assertRaises(FileNotFoundError):
            cut.packages(root, "server", commit)

    def test_preview_never_updates_feed(self):
        Path("android").mkdir()
        cut.ANDROID.write_text('<manifest xmlns:android="http://schemas.android.com/apk/res/android" '
                               'android:versionName="1.0.0" android:versionCode="12"/>')
        Path("io.github.seavenly.collie-arm64-v8a.apk").write_bytes(b"signed")
        sha = cut.digest(Path("io.github.seavenly.collie-arm64-v8a.apk"))
        live, visuals = Mock(), Mock()
        publisher = {"MANIFEST": "feed.json", "signed_build": Mock(return_value=(12, "1.0.0", sha)), "publish": live, "verify_visuals": visuals}
        with patch.object(cut.runpy, "run_path", return_value=publisher), patch.object(cut.subprocess, "run"), \
                patch.object(Path, "home", return_value=Path.cwd()):
            Path(".config/collie").mkdir(parents=True)
            Path(".config/collie/android-signing.sha256").write_text("pin")
            cut.android(Path.cwd(), True)
        visuals.assert_called_once()
        live.assert_not_called()

    def test_native_cut(self):
        def git(*args):
            return subprocess.check_output(["git", *args], text=True, stderr=subprocess.PIPE).strip()
        git("init", "--bare", "remote")
        git("init", "-b", "main", "source")
        with chdir("source"):
            git("remote", "add", "origin", "../remote")
            Path("src").mkdir()
            Path("src/main.rs").write_text("fn main() {}")
            Path("Cargo.toml").write_text('[package]\nname = "collie"\nversion = "1.2.3"\nedition = "2021"\n')
            subprocess.run(["cargo", "generate-lockfile", "--offline"], check=True)
            git("add", ".")
            git("commit", "-m", "start")
            git("tag", "desktop-v1.2.3")
            git("commit", "--allow-empty", "-m", "Fix scrolling")
            git("push", "origin", "main")
            args = SimpleNamespace(component="desktop", part="minor", preview=False, resume=False, dry_run=False)
            tag = "desktop-v1.3.0"
            read, publish = cut.read, Mock()

            def fake_read(*cmd):
                if cmd[:4] == ("git", "remote", "get-url", "--push"):
                    return "https://github.com/" + cut.REPO
                if cmd[0] != "gh":
                    return read(*cmd)
                if cmd[1:3] == ("repo", "view"):
                    return cut.REPO
                if cmd[1:3] == ("workflow", "run"):
                    self.assertEqual(cmd[cmd.index("--ref") + 1], tag)
                    return "https://github.com/Seavenly/collie/actions/runs/7"
                if cmd[1:3] == ("run", "view"):
                    return git("rev-parse", "HEAD")
                self.fail(cmd)

            def execute(*cmd):
                if cmd[0] in ("git", "cargo"):
                    subprocess.run(cmd, check=True, capture_output=True)
                elif cmd[0] == sys.executable or cmd[0] == "scripts/bootstrap.sh":
                    return
                elif cmd[1:3] == ("run", "watch"):
                    self.assertIn("--exit-status", cmd)
                elif cmd[1:3] == ("run", "download"):
                    make_packages(cmd[-1], git("rev-parse", "HEAD"), "desktop")
                elif cmd[1:3] == ("release", "create"):
                    self.assertEqual(cmd[3], tag)
                    self.assertNotIn("--draft", cmd)
                    self.assertNotIn("--prerelease", cmd)
                    self.assertIn("Fix scrolling", cmd[cmd.index("--notes-file") + 1].read_text())
                    self.assertEqual(len(cmd[-1].read_text().splitlines()), 3)
                    publish()
                else:
                    self.fail(cmd)

            with patch.object(cut, "read", side_effect=fake_read), patch.object(cut, "run", side_effect=execute):
                cut.release(args)
            publish.assert_called_once()
            self.assertEqual(cut.version("desktop"), "1.3.0")
            self.assertIn('version = "1.3.0"', Path("Cargo.lock").read_text())
            self.assertEqual(git("ls-remote", "origin", "refs/tags/" + tag).split()[0], git("rev-parse", "HEAD"))

    def test_atomic_tag_failure_gate_and_resume(self):
        def git(*args):
            return subprocess.check_output(["git", *args], text=True, stderr=subprocess.PIPE).strip()
        git("init", "--bare", "remote")
        git("init", "-b", "main", "source")
        with chdir("source"):
            git("remote", "add", "origin", "../remote")
            Path("android").mkdir()
            cut.ANDROID.write_text('<manifest xmlns:android="http://schemas.android.com/apk/res/android" '
                                   'android:versionName="1.0.0" android:versionCode="12"/>')
            git("add", ".")
            git("commit", "-m", "start")
            args = SimpleNamespace(component="android", part="patch", preview=True, resume=False, dry_run=False)
            def execute(*args):
                if args[0] == "git":
                    git(*args[1:])
            with patch.object(cut, "check_checkout"), patch.object(cut, "run", side_effect=execute), \
                    patch.object(cut, "publish") as publish, patch.object(cut, "android", side_effect=ValueError):
                with self.assertRaises(ValueError):
                    cut.release(args)
                publish.assert_not_called()
            tag = "android-v1.0.1-preview.1"
            commit = git("rev-parse", "HEAD")
            self.assertEqual(git("ls-remote", "origin", "refs/tags/" + tag).split()[0], commit)
            self.assertIn('versionCode="13"', cut.ANDROID.read_text())
            git("fetch", "origin", "--tags")
            args.resume = True
            original = cut.read
            def fake_read(*args):
                return "" if args[0] == "gh" else original(*args)
            with patch.object(cut, "check_checkout"), patch.object(cut, "run", side_effect=execute), \
                    patch.object(cut, "read", side_effect=fake_read), patch.object(cut, "android", return_value=[]), \
                    patch.object(cut, "publish") as publish:
                cut.release(args)
                self.assertEqual(publish.call_args.args[:3], ("android", tag, commit))
            self.assertEqual(git("rev-parse", "HEAD"), commit)


if __name__ == "__main__":
    unittest.main()
