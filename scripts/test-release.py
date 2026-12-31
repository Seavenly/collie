"""Offline release verification and Mac repackaging contract tests."""
import hashlib
import io
import json
import os
from pathlib import Path
import runpy
import subprocess
import tarfile
import tempfile
import unittest

scripts = Path(__file__).resolve().parent
release = runpy.run_path(str(scripts / "collie-release.py"))
desktop = runpy.run_path(str(scripts / "package-desktop.py"))
revision = "a" * 40
target = "aarch64-apple-darwin"
name = f"collie-desktop-{revision[:12]}-{target}"
tag = "desktop-v0.508.0-preview.1"


class Releases(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.binary = self.root / "collie"
        self.version = next(line.split('"')[1] for line in (scripts.parent / "Cargo.toml").read_text().splitlines()
                            if line.startswith("version = "))
        self.tool("collie", f'echo "collie {self.version}"')

    def tool(self, name, body):
        path = self.root / name
        path.write_text("#!/bin/sh\n" + body + "\n")
        path.chmod(0o700)

    def test_select_platform(self):
        asset = {"name": name + ".tar.gz", "digest": "sha256:" + "0" * 64}
        data = dict(tag_name=tag, draft=False, assets=[asset])
        self.assertEqual(release["select"](data, tag, target), asset)
        for changes in (dict(draft=True), dict(tag_name="other"), dict(assets=[]),
                        dict(assets=[asset, asset]), dict(assets=[dict(asset, digest=None)])):
            with self.assertRaises(ValueError):
                release["select"]({**data, **changes}, tag, target)
        with self.assertRaises(ValueError):
            release["select"](data, tag, "x86_64-unknown-linux-gnu")

    def test_tamper(self):
        data = self.binary.read_bytes()
        asset = dict(size=len(data), digest="sha256:" + hashlib.sha256(data).hexdigest())
        release["verify"](self.binary, asset)
        self.binary.write_bytes(b"!" * len(data))
        with self.assertRaises(ValueError):
            release["verify"](self.binary, asset)

    def test_unsafe_archive(self):
        path = self.root / "bad.tar.gz"
        for entry in ("bad/../outside", "unexpected/name", "bad/link"):
            with self.subTest(entry=entry), tarfile.open(path, "w:gz") as bundle:
                item = tarfile.TarInfo(entry)
                if entry.endswith("link"):
                    item.type = tarfile.SYMTYPE
                    item.linkname = "outside"
                bundle.addfile(item, io.BytesIO())
            with self.assertRaises(ValueError):
                release["unpack"](path)
            (self.root / "bad").rmdir()

    def test_linux_payload(self):
        path = desktop["package"](self.binary, self.root, self.version, "x86_64-unknown-linux-gnu", revision)
        folder = release["unpack"](path)
        self.assertEqual(sorted(p.name for p in folder.iterdir()), ["REVISION", "collie", "collie-desktop"])

        # A pre-migration updater must never install the launcher as the GUI.
        output = subprocess.check_output([folder / "collie", "--version"], text=True, env={"HOME": str(self.root)})
        self.assertEqual(output.strip(), f"Collie Desktop {self.version}")

    def test_mac_repackage_no_compiler(self):
        path = desktop["package"](self.binary, self.root, self.version, target, revision)
        folder = release["unpack"](path)
        self.assertFalse(list(folder.rglob("collie.json")))
        old = self.root / "Old.app"
        settings = Path("Contents/Resources/collie.json")
        (old / settings).parent.mkdir(parents=True)
        original = {"demo": False, "socket": "/tmp/rex.sock"}
        (old / settings).write_text(json.dumps(original))
        self.tool("uname", "echo Darwin")
        self.tool("security", "exit 1")
        self.tool("codesign", 'echo "$*" >> "$LOG"')
        env = dict(os.environ, PATH=f"{self.root}:/usr/bin:/bin", LOG=str(self.root / "sign.log"),
                   COLLIE_REQUIRE_SIGN_IDENTITY="1", COLLIE_SIGN_IDENTITY="Test")
        dest = self.root / "New.app"
        command = [folder / "scripts/package-mac.sh", "--from-app", old, "--binary", folder / "collie-desktop",
                   "--output", dest]
        failure = subprocess.run(command, capture_output=True, env=env)
        self.assertIn(b"Missing signing identity", failure.stderr)
        self.assertFalse(dest.exists())
        self.tool("security", """echo '1) "Test"'""")
        subprocess.run(command, check=True, env=env, stdout=subprocess.DEVNULL)
        self.assertEqual(json.loads((dest / settings).read_text()), original)
        self.assertEqual(json.loads((old / settings).read_text()), original)
        (old / settings).write_text(json.dumps({"ssh": {"host": "my-alias"}}))
        failure = subprocess.run(command, capture_output=True, env=env)
        self.assertNotEqual(failure.returncode, 0)
        self.assertIn(b"--collie-ssh or --socket", failure.stderr)
        self.assertEqual(json.loads((dest / settings).read_text()), original)
        calls = Path(env["LOG"]).read_text()
        self.assertIn("--force --sign Test", calls)
        self.assertIn("--verify --strict", calls)


if __name__ == "__main__":
    unittest.main()
