"""Exercise the release coordinator without contacting GitHub or the live phone feed."""
from contextlib import chdir, redirect_stdout
import gzip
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
import hosted_release as hosted


def make_packages(root, commit, component):
    for runner, target in cut.TARGETS.items():
        directory = root / runner
        directory.mkdir(parents=True)
        stem = f"collie-{component}-{commit[:12]}-{target}"
        file = directory / f"{stem}.tar.gz"
        with tarfile.open(file, "w:gz") as archive:
            for name, body in (("REVISION", commit.encode()), ("collie-server" if component == "server" else "collie-desktop", b"ok")):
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

    def test_auto_release_inputs(self):
        for path, expected in {
            "src/main.rs": {"desktop"}, "src/updates/desktop.rs": {"desktop"},
            "android/CollieUpdates.kt": {"android"}, "src/ssh/android.rs": {"android"},
            "src/chat/view.rs": {"android", "desktop"}, "scripts/client-update.py": set(cut.release_plan.COMPONENTS),
            "scripts/reference/host.py": set(),
            "server/src/lib.rs": {"server"}, "skills/collie/SKILL.md": {"server"},
            "scripts/install-server.py": {"server"}, "scripts/collie-command": {"server", "desktop"}, "server/protocol/src/lib.rs": set(cut.release_plan.COMPONENTS),
            "unknown/input": set(cut.release_plan.COMPONENTS), "docs/releases.md": set(),
            "scripts/test-release.py": set(), "src/proof/gallery.rs": set(),
        }.items():
            with self.subTest(path=path):
                self.assertEqual(set(cut.release_plan.affected(path)), expected)

    def test_auto_compares_committed_changes_against_each_publication(self):
        def git(*args):
            return cut.read("git", *args)

        def commit(path, text):
            file = Path(path)
            file.parent.mkdir(parents=True, exist_ok=True)
            file.write_text(text)
            git("add", str(file))
            git("commit", "-m", path)

        git("init", "-q", "-b", "main")
        Path("android").mkdir()
        cut.ANDROID.write_text('<manifest xmlns:android="http://schemas.android.com/apk/res/android" '
                               'android:versionName="1.0.0" android:versionCode="12"/>')
        git("add", str(cut.ANDROID))
        commit("Cargo.toml", '[package]\nname="collie"\nversion="1.0.0"')
        commit("Cargo.lock", '[[package]]\nname="collie"\nversion="1.0.0"')
        commit("server/Cargo.toml", '[package]\nname="collie-server"\nversion="1.0.0"')
        tags = []

        def publish(tag):
            git("tag", tag)
            tags.append(cut.json.dumps(dict(tag_name=tag, prerelease="-preview." in tag)))

        def plan(*args):
            real = cut.read

            def read(*cmd):
                if cmd[:2] == ("gh", "api"):
                    return "\n".join(tags)
                return real(*cmd)
            with patch.object(sys, "argv", ["release.sh", "--dry-run", *args]), \
                    patch.object(cut, "read", side_effect=read), redirect_stdout(io.StringIO()) as output:
                cut.main()
            return output.getvalue()

        for name in cut.release_plan.COMPONENTS:
            publish(name + "-v1.0.0")
        commit("README.md", "Documentation")
        self.assertIn("No release needed", plan())
        with patch.object(sys, "argv", ["release.sh"]), patch.object(cut, "check_checkout"), \
                patch.object(cut.release_plan, "select", return_value=[]) as select, patch.object(cut, "run") as run:
            cut.main()
            select.assert_called_once_with(cut.REPO, False, cut.read)
            run.assert_not_called()
        commit("src/client.rs", "shared")
        commit("server/src/lib.rs", "server")
        self.assertIn("desktop-v1.0.1, server-v1.0.1, android-v1.0.1", plan())
        publish("desktop-v1.0.1")
        self.assertIn("CI Planned server-v1.0.1, android-v1.0.1", plan())
        publish("server-v1.0.1")
        commit(str(cut.ANDROID), cut.ANDROID.read_text().replace("1.0.0", "1.0.1"))
        publish("android-v1.0.1-preview.1")
        self.assertIn("No release needed", plan("--preview"))
        self.assertIn("CI Planned android-v1.0.2", plan())
        commit(str(cut.ANDROID), cut.ANDROID.read_text().replace("1.0.1", "1.0.2"))
        publish("android-v1.0.2")
        commit("Cargo.toml", '[package]\nname="collie"\nversion="1.0.2"')
        commit("Cargo.lock", '[[package]]\nname="collie"\nversion="1.0.2"')
        publish("desktop-v1.0.2")
        cut.ANDROID.write_text("uncommitted")
        self.assertIn("No release needed", plan())
        commit("Cargo.toml", '[package]\nname="collie"\nversion="1.0.2"\nedition="2024"')
        self.assertIn("CI Planned desktop-v1.0.3, android-v1.0.3", plan())
        self.assertIn("CI Planned server-v1.0.1", plan("server"))
        self.assertIn("CI Planned desktop-v1.0.3, android-v1.0.3", plan("auto"))
        git("tag", "desktop-v1.0.3")
        with self.assertRaisesRegex(SystemExit, "tagged but unpublished"):
            plan()

    def test_android_publishes_both_transports(self):
        apk = Path("collie-android-1.0.0-arm64-v8a.apk")
        apk.write_bytes(b"signed APK" * 1000)
        tag, commit = "android-v1.0.0", "a" * 40
        with patch.object(cut, "read", side_effect=[f"{commit} refs/tags/{tag}", "", ""]), \
                patch.object(cut, "sign_catalog", return_value=[]) as sign, patch.object(cut, "run") as upload:
            cut.publish("android", tag, commit, [apk], Path.cwd())
        assets = sign.call_args.args[2]
        self.assertEqual(len(assets), 2)
        raw, compact = assets
        self.assertEqual(raw, apk)
        self.assertEqual(compact.name, apk.name + ".gz")
        self.assertLess(compact.stat().st_size, apk.stat().st_size)
        self.assertEqual(gzip.decompress(compact.read_bytes()), apk.read_bytes())
        for asset in assets:
            self.assertIn(asset, upload.call_args.args)
            self.assertIn(cut.digest(asset), Path("SHA256SUMS").read_text())

    def test_manifest_signature_and_tampering(self):
        home = Path.cwd()
        key = home / ".config/collie/release-ed25519.pem"
        key.parent.mkdir(parents=True)
        public = Path("assets/release-public.pem")
        public.parent.mkdir()
        cut.run("openssl", "genpkey", "-algorithm", "ED25519", "-out", key)
        cut.run("openssl", "pkey", "-in", key, "-pubout", "-out", public)
        asset = Path("client.tar.gz")
        asset.write_bytes(b"release")
        with patch.object(Path, "home", return_value=home):
            manifest, signature = cut.sign_catalog("desktop-v1.2.3", "a"*40, [asset], home)
            data = cut.json.loads(manifest.read_bytes())
            self.assertEqual(data["assets"][0]["sha256"], cut.digest(asset))
            manifest.write_text("altered")
            result = subprocess.run(["openssl", "pkeyutl", "-verify", "-rawin", "-pubin",
                                     "-inkey", public, "-in", manifest, "-sigfile", signature],
                                    capture_output=True)
            self.assertNotEqual(result.returncode, 0)
            key.chmod(0o644)
            with self.assertRaises(ValueError):
                cut.sign_catalog("desktop-v1.2.3", "a"*40, [asset], home)

    def test_hosted_tag_gate(self):
        commit = "a" * 40
        for tag in ("desktop-v1.0.0", "android-v1.0.0/x", "android-v1.0.0;bad"):
            with self.assertRaises(ValueError):
                hosted.validate("android", tag, commit)
        with patch.object(cut, "read", return_value="b"*40), self.assertRaises(ValueError):
            hosted.validate("android", "android-v1.0.0", commit)
        with patch.object(cut, "read", return_value=commit), patch.object(cut, "run") as command, \
                patch.object(cut, "version", return_value="1.0.0"):
            hosted.validate("android", "android-v1.0.0-preview.1", commit)
            command.assert_called_once_with("git", "merge-base", "--is-ancestor", commit, "origin/main")

    def test_android_dispatch_does_not_need_local_credentials(self):
        with patch.dict(os.environ, {}, clear=True), patch.object(cut, "read", return_value="run") as read:
            cut.dispatch("android", "android-v1.0.0", "a"*40)
        self.assertIn("component=android", read.call_args.args)
        self.assertIn("main", read.call_args.args)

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

    def android_manifest(self):
        Path("android").mkdir()
        cut.ANDROID.write_text('<manifest xmlns:android="http://schemas.android.com/apk/res/android" '
                               'android:versionName="1.0.0" android:versionCode="12"/>')

    def test_hosted_android_verifies_after_removing_credentials(self):
        self.android_manifest()
        root = Path.cwd()
        apk = root / "collie-android-1.0.0-arm64-v8a.apk"
        config = root / ".config/collie"

        def sign(*args):
            self.assertEqual(args[-1], apk)
            self.assertTrue((config / "android-signing/key.p12").exists())
            apk.write_bytes(b"signed")

        def inspect(path, tools, pin, *, app):
            self.assertTrue(app)
            self.assertEqual((path, pin), (apk, "test"))
            self.assertFalse((config / "android-signing/key.p12").exists())
            self.assertFalse((config / "android-signing/password").exists())
            return 12, "1.0.0", cut.digest(path)

        with patch.dict(os.environ, ANDROID_KEY_B64="dGVzdA==", ANDROID_PASSWORD_B64="dGVzdA==",
                        ANDROID_CERT_SHA256="test"), patch.object(Path, "home", return_value=root), \
                patch.object(cut, "run", side_effect=sign), \
                patch.object(cut.runpy, "run_path", return_value={"signed_build": inspect}):
            hosted.sign_android(root)
        self.assertEqual(cut.android_apk(root), apk)

    def test_android_rejects_manifest_mismatch_and_visual_changes(self):
        self.android_manifest()
        apk = cut.android_apk(Path.cwd())
        apk.write_bytes(b"signed")
        sha = cut.digest(apk)
        inspect = Mock()
        publisher = {"signed_build": inspect, "verify_visuals": lambda _: apk.write_bytes(b"changed")}
        with patch.object(cut.runpy, "run_path", return_value=publisher):
            for code, label in [(13, "1.0.0"), (12, "1.0.1")]:
                inspect.return_value = (code, label, sha)
                with self.assertRaisesRegex(ValueError, "manifest"):
                    cut.verify_android(apk, "tools", "pin")
            inspect.return_value = (12, "1.0.0", sha)
            with self.assertRaisesRegex(ValueError, "changed"):
                cut.verify_android(apk, "tools", "pin", visuals=True)

    def test_preview_never_updates_feed(self):
        self.android_manifest()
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
            args = SimpleNamespace(local=False, component="desktop", part="minor", preview=False, resume=False, dry_run=False)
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
                    self.assertEqual(cmd[cmd.index("--ref") + 1], "main")
                    self.assertIn("tag=" + tag, cmd)
                    self.assertIn("revision=" + git("rev-parse", "HEAD"), cmd)
                    publish()
                    return "https://github.com/Seavenly/collie/actions/runs/7"
                if cmd[1:3] == ("run", "view"):
                    return git("rev-parse", "HEAD")
                self.fail(cmd)

            def execute(*cmd):
                if cmd[0] in ("git", "cargo"):
                    subprocess.run(cmd, check=True, capture_output=True)
                elif cmd[0] == sys.executable or cmd[0] == "scripts/bootstrap.sh":
                    return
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
            args = SimpleNamespace(local=True, component="android", part="patch", preview=True, resume=False, dry_run=False)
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
