"""Exercise the exact detached host script with an isolated home and fake packages."""
import hashlib
import io
import json
import os
from pathlib import Path
import runpy
import subprocess
import sys
import tarfile
import tempfile
from unittest.mock import patch
import unittest

SCRIPT = Path(__file__).with_name("client-update.py")
update = runpy.run_path(str(SCRIPT))
BOOT = 'import sys,json;SOURCE=json.loads(sys.stdin.readline());exec(compile(SOURCE,"collie-update","exec"))'


class UpdateTest(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.home = Path(self.tmp.name)
        self.commit = "a"*40
        self.stem = "collie-server-" + self.commit[:12] + "-" + update["target"]()
        data = io.BytesIO()
        with tarfile.open(fileobj=data, mode="w:gz") as arc:
            for name, content in [("collie-server", b"#!/bin/sh\necho collie-server 1.2.3\n"),
                                  ("REVISION", self.commit.encode()), ("scripts/install-server.py", b"")]:
                f = tarfile.TarInfo(f"{self.stem}/{name}")
                f.mode = 0o700
                f.size = len(content)
                arc.addfile(f, io.BytesIO(content))
        self.data = data.getvalue()
        self.request = dict(action="install", operation="fixture", current="1.2.2", tag="server-v1.2.3", commit=self.commit,
                            asset=dict(name=self.stem + ".tar.gz", bytes=len(self.data),
                                       sha256=hashlib.sha256(self.data).hexdigest()))

    def download(self, url, timeout):
        self.assertEqual(url, f"https://github.com/Seavenly/collie/releases/download/server-v1.2.3/{self.stem}.tar.gz")
        stream = io.BytesIO(self.data)
        stream.url = url
        return stream

    def test_check_over_stdin(self):
        data = json.dumps(SCRIPT.read_text()) + '\n{"action":"check"}\n'
        result = subprocess.run([sys.executable, "-I", "-c", BOOT], input=data, check=True,
                                text=True, capture_output=True, env={"HOME":str(self.home),"PATH":"/usr/bin:/bin"})
        self.assertIsNone(json.loads(result.stdout)["running"])
        self.assertEqual(list(self.home.iterdir()), [])

    def test_verified_install(self):
        work = self.home / "work"
        work.mkdir()
        fn = update["execute"]
        with patch.dict(fn.__globals__, ROOT=self.home, WORK=work, STATUS=work/"status.json", INSTALLER=work/"installer",
                        urlopen=self.download, running=unittest.mock.Mock(side_effect=["1.2.2","1.2.2","1.2.3","1.2.3","1.2.2"])):
            fn(self.request)
            self.assertTrue((work/"installer/install-server.py").is_file())
            self.assertIn("Verified", (work/"status.json").read_text())
            self.assertEqual(json.loads((work/"status.json").read_text())["operation"], "fixture")
            record = self.home/"previous.json"
            record.write_text('{"before":{"current":null}}')
            self.assertIsNone(fn.__globals__["recovery"]())
            record.write_text('{"before":{"current":{"link":"old"}}}')
            request = {"action":"rollback", "current":"1.2.3", "recovery":"stale"}
            with self.assertRaises(ValueError):
                fn(request)
            request["recovery"] = fn.__globals__["recovery"]()
            fn(request)
            self.assertIn("restored", (work/"status.json").read_text())
            state = json.loads((work/"status.json").read_text())
            self.assertTrue(state["verified"])
            self.assertEqual([(i["version"], i["rollback"]) for i in state["history"]],
                             [("1.2.2", True), ("1.2.3", False)])
            fn.__globals__["status"]("Interrupted", False)
            failed = json.loads((work/"status.json").read_text())
            self.assertFalse(failed["verified"])
            self.assertEqual(failed["history"], state["history"])

    def test_server_location_tracks_migration_and_rollback(self):
        selected = update["selected_binary"]
        old = self.home / ".local/lib/collie-server/current/collie-server"
        new = self.home / ".local/lib/collie/server/current/collie-server"
        with patch.object(Path, "home", return_value=self.home), patch.dict(selected.__globals__, BINARY=new):
            old.parent.mkdir(parents=True)
            old.touch()
            self.assertEqual(selected(), old)
            new.parent.mkdir(parents=True)
            new.touch()
            self.assertEqual(selected(), new)
            new.unlink()
            self.assertEqual(selected(), old)

    def test_invalid_package(self):
        fn = update["fetch"]
        with patch.dict(fn.__globals__, urlopen=self.download):
            for changes in (dict(tag="desktop-v1.2.3"),dict(current="1.2.3"),
                            dict(asset={**self.request["asset"], "name":"other.tar.gz"}),
                            dict(asset={**self.request["asset"], "bytes":10}),
                            dict(asset={**self.request["asset"], "sha256":"f"*64})):
                with self.assertRaises(ValueError):
                    with tempfile.TemporaryDirectory(dir=self.home) as tmp:
                        fn({**self.request,**changes}, Path(tmp))

    def test_build_revision(self):
        fn = update["build"]
        cases = [("echo release " + "b"*40, "release " + "b"*40), ("echo local 0123456789ab", "local 0123456789ab"),
                 ("echo local", "local"), ("echo 'error: unrecognized subcommand' >&2; exit 2", None),
                 ("echo nightly", None)]
        for body, expected in cases:
            binary = self.home / "collie-server"
            binary.write_text("#!/bin/sh\n" + body + "\n")
            binary.chmod(0o700)
            self.assertEqual(fn(binary), expected, body)
        self.assertIsNone(fn(self.home / "missing"))

    def test_traversal(self):
        archive=self.home/"bad.tgz"
        with tarfile.open(archive,"w:gz") as arc:
            arc.addfile(tarfile.TarInfo(self.stem+"/../escaped"))
        with self.assertRaises(ValueError):
            update["unpack"](archive,self.home,self.stem)
        self.assertFalse((self.home/"escaped").exists())


if __name__ == "__main__":
    unittest.main()
