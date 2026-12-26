#!/usr/bin/env python3
"""Exercise real releases in temporary homes without contacting the user's service manager."""
from contextlib import closing, redirect_stdout
from http.client import HTTPConnection
import io
import json
import os
from pathlib import Path
import plistlib
import runpy
import shlex
import shutil
import socket
import sqlite3
import subprocess
import sys
import tempfile
import time
from types import SimpleNamespace
import unittest
from unittest.mock import patch

from collie_service import Launchd, Systemd

SCRIPTS = Path(__file__).resolve().parent
installer = runpy.run_path(str(SCRIPTS / "install-server.py"))
Installer = installer["Installer"]
binary = Path(sys.argv.pop(1)).resolve()


class LocalService(Systemd):
    def __init__(self, home):
        super().__init__(home)
        self.bin = home / ".local/bin"
        self.env = {"PATH": "/usr/bin:/bin", "HOME": str(home), "PYTHONDONTWRITEBYTECODE": "1",
                    "REX_SESSION": "session:00000000-0000-0000-0000-000000000001",
                    "REX_BLOCK": "block:00000000-0000-0000-0000-000000000002"}
        self.process = None
        self.fail = False
        with socket.socket() as sock:
            sock.bind(("127.0.0.1", 0))
            self.port = sock.getsockname()[1]

    def status(self):
        target = self.desired()
        if self.process is None:
            target[self.name] = {"active": False, "enabled": False}
        return target

    def pid(self, name):
        return self.process.pid if self.process and name == self.name else 0

    def owns_listener(self, port):
        if self.process.poll() is not None:
            raise RuntimeError("Test server exited")
        return super().owns_listener(port) if sys.platform.startswith("linux") else True

    def stop(self):
        if self.process:
            self.process.terminate()
            self.process.wait(timeout=10)
            self.process = None

    def prepare_restore(self, target):
        pass

    def start_current(self):
        self.start(self.desired())

    def start(self, target):
        if self.fail:
            self.fail = False
            raise RuntimeError("Simulated start failure")
        if target[self.name]["active"]:
            program = "collie-server" if self.paths()["override"].exists() else "collie-hq"
            self.process = subprocess.Popen([self.bin / program, "serve", "--port", str(self.port)],
                                            env=self.env, stdout=subprocess.DEVNULL)


def legacy_host(path):
    """Install hq-host.py as the legacy installer did, with a pinned interpreter.
    Under the restricted PATH, /usr/bin/env python3 is 3.9 on macOS."""
    body = (SCRIPTS / "hq-host.py").read_text().split("\n", 1)[1]
    path.write_text(f"#!{sys.executable}\n{body}")


class TestInstall(unittest.TestCase):
    def setUp(self):
        root = tempfile.TemporaryDirectory(prefix="collie upgrade ")
        self.addCleanup(root.cleanup)
        self.home = Path(root.name)
        self.manager = LocalService(self.home)
        self.addCleanup(self.manager.stop)
        self.state = self.home / ".local/state/collie-hq"
        self.install = Installer(self.home, self.manager, self.state, self.manager.port)
        self.paths = self.install.paths
        self.paths["server"].parent.mkdir(parents=True)

    def switch(self, rollback=False):
        self.install.run(SimpleNamespace(rollback=rollback, binary=binary, pair=False))

    def command(self, name, *args):
        return subprocess.check_output([self.paths[name], *args], env=self.manager.env, text=True, timeout=10)

    def test_legacy_workspace_selection(self):
        old = self.home / "old state"
        env = dict(self.manager.env, RUNE_REX_HQ_STATE=str(old), COLLIE_HQ_STATE="")
        for key, folder in (("RUNE_REX_HQ_STATE", old), ("RUNE_HQ_STATE", self.home / "rune"),
                            ("COLLIE_HQ_STATE", self.state)):
            env[key] = str(folder)
            with self.subTest(key=key), patch.dict("os.environ", env, clear=True), \
                    patch.object(sys, "argv", ["install-server.py", "--rollback"]), \
                    patch("os.umask"), patch.object(Installer, "run", autospec=True) as run, redirect_stdout(io.StringIO()):
                installer["main"]()
                self.assertEqual(run.call_args.args[0].state, folder)

    def test_legacy_hook_workspace(self):
        for index, overrides in enumerate(({"COLLIE_HQ_STATE": ""}, {"RUNE_HQ_STATE": "rune state"})):
            work = self.home / str(index)
            work.mkdir()
            env = dict(self.manager.env, RUNE_REX_HQ_STATE="old state", **overrides)
            for body, command in (("before", [sys.executable, SCRIPTS / "hq-host.py"]), ("after", [binary])):
                subprocess.run([*command, "ask", body], env=env, cwd=work,
                               capture_output=True, check=True, timeout=5)
            db = work / (overrides.get("RUNE_HQ_STATE") or "old state") / "attention.sqlite3"
            self.assertEqual(list(work.rglob("attention.sqlite3")), [db])
            with closing(sqlite3.connect(db)) as connection:
                self.assertEqual(connection.execute("SELECT body FROM questions ORDER BY rowid").fetchall(),
                                 [("before",), ("after",)])

    def test_legacy_service_settings(self):
        legacy = self.home / "old projects"
        modern = self.home / "new projects"
        for folder in (legacy, modern):
            (folder / "repo/.git").mkdir(parents=True)
            (folder / "wiki").mkdir()
            (folder / "wiki/inbox.md").write_text("## Open\n")
        self.manager.env.update(RUNE_REX_PROJECTS_DIR=str(legacy), RUNE_REX_NOTES_DIR=str(legacy),
                                COLLIE_HQ_STATE="",
                                RUNE_REX_HQ_STATE=str(self.home / "old state"))
        self.install.state = self.home / "old state"
        self.switch()
        token = (self.install.state / "token").read_bytes()
        for folder in (legacy, modern):
            if folder == modern:
                self.manager.stop()
                self.manager.env.update(COLLIE_PROJECTS_DIR=str(modern), COLLIE_NOTES_DIR=str(modern))
                self.manager.start_current()
                self.install.verify(True)
            headers = {"Authorization": "Bearer " + token.decode().strip()}
            with closing(HTTPConnection("127.0.0.1", self.manager.port, timeout=5)) as http:
                for _ in range(100):
                    http.request("GET", "/v1/repos", headers=headers)
                    result = json.load(http.getresponse())
                    if not result["scanning"]:
                        break
                    time.sleep(.02)
                self.assertEqual(result["paths"], [str(folder / "repo")])
                http.request("GET", "/v1/today", headers=headers)
                self.assertEqual(json.load(http.getresponse())["notes_cwd"], str(folder.resolve()))
        self.switch(rollback=True)
        self.assertEqual((self.install.state / "token").read_bytes(), token)
        self.assertFalse(self.state.exists())

    def test_legacy_loopback_bind_without_dns(self):
        with patch.dict("os.environ", self.manager.env, clear=True):
            host = runpy.run_path(str(SCRIPTS / "hq-host.py"))
        with patch("socket.getfqdn", side_effect=AssertionError("Unexpected reverse lookup")):
            with host["Server"](("127.0.0.1", 0), host["Handler"]) as server:
                self.assertEqual((server.server_name, server.server_port), server.socket.getsockname())

    def test_legacy_upgrade(self):
        for file in SCRIPTS.glob("hq_*.py"):
            shutil.copy(file, self.manager.bin)
        legacy_host(self.paths["hq"])
        self.paths["hq"].chmod(0o755)
        self.paths["unit"].parent.mkdir(parents=True)
        self.paths["unit"].write_bytes((SCRIPTS / "collie-hq.service").read_bytes())
        self.paths["rune"].symlink_to("collie-hq")
        original = self.install.current(self.paths)
        self.command("hq", "ask", "before migration")
        with patch.dict(Installer.pair.__globals__, build=lambda: self.fail("unexpected upgrade")):
            self.install.run(SimpleNamespace(rollback=False, pair=True))
        self.install.verify(False)
        self.assertEqual(self.install.current(self.paths), original)
        self.assertFalse(self.install.previous.exists())
        token = self.state / "token"
        secret = token.read_bytes()
        self.manager.fail = True
        with self.assertRaisesRegex(RuntimeError, "Simulated"):
            self.switch()
        self.assertEqual(self.install.current(self.paths), original)
        self.switch()
        self.manager.stop()
        with closing(sqlite3.connect(self.state / "attention.sqlite3")) as db:
            db.execute("PRAGMA user_version=10")
        self.manager.start(self.manager.desired())
        self.install.verify(True)
        with closing(sqlite3.connect(self.state / "attention.sqlite3")) as db:
            self.assertEqual(db.execute("PRAGMA user_version").fetchone()[0], 11)
        self.assertEqual(secret, token.read_bytes())
        self.command("server", "ask", "after migration")
        data = json.loads(self.command("rune", "codex-hooks"))
        hook = shlex.split(data["hooks"]["SessionStart"][0]["hooks"][0]["command"])
        self.assertEqual(hook[-2:], [str(self.paths["hq"]), "codex-hook"])
        self.assertEqual(hook[-4], str(self.paths["current"] / "collie-server"))
        for _ in range(2):
            self.switch()
            self.manager.stop()
        self.switch()
        self.assertNotIn(secret, self.install.previous.read_bytes())
        self.assertEqual(self.install.previous.stat().st_mode & 0o777, 0o600)
        self.manager.fail = True
        with self.assertRaisesRegex(RuntimeError, "Simulated"):
            self.switch(rollback=True)
        self.install.verify(True)
        self.switch(rollback=True)
        self.assertEqual(self.install.current(self.paths), original)
        self.assertEqual(secret, token.read_bytes())
        self.assertEqual(token.stat().st_mode & 0o777, 0o600)
        result = subprocess.check_output([*hook[-3:-1], "pins", "--all", "--json"], env=self.manager.env)
        for text in (b"before migration", b"after migration"):
            self.assertIn(text, result)

    def test_running_hook_survives_upgrade_and_rollback(self):
        for file in SCRIPTS.glob("hq_*.py"):
            shutil.copy(file, self.manager.bin)
        legacy_host(self.paths["hq"])
        self.paths["hq"].chmod(0o755)
        self.paths["unit"].parent.mkdir(parents=True)
        self.paths["unit"].write_bytes((SCRIPTS / "collie-hq.service").read_bytes())
        command = shlex.split(json.loads(self.command("hq", "codex-hooks"))
                              ["hooks"]["SessionStart"][0]["hooks"][0]["command"])

        saved_command = command

        def emit(event, **parts):
            payload = dict(session_id="00000000-0000-0000-0000-000000000003",
                           hook_event_name=event, turn_id="first", cwd=str(self.home), **parts)
            result = subprocess.check_output(command, input=json.dumps(payload), text=True,
                                             env=self.manager.env, timeout=5)
            if event == "UserPromptSubmit":
                hook = json.loads(result)["hookSpecificOutput"]
                self.assertEqual(hook["hookEventName"], event)
                self.assertIn("collie-hq ask --decision", hook["additionalContext"])
            else:
                self.assertEqual(result, "{}\n")

        def outstanding():
            with closing(sqlite3.connect(self.state / "attention.sqlite3")) as db:
                return db.execute("SELECT body FROM active_questions WHERE resolved IS NULL").fetchall()

        args = dict(tool_name="Bash", tool_input={"command": "private fixture résumé 🐕"})
        emit("SessionStart", source="startup")
        emit("PermissionRequest", **args)
        self.assertEqual(outstanding(), [("Approve Bash in the Codex terminal.",)])
        self.switch()
        emit("PostToolUse", **args)
        self.assertFalse(outstanding())
        command = shlex.split(json.loads(self.command("hq", "codex-hooks"))
                              ["hooks"]["SessionStart"][0]["hooks"][0]["command"])
        self.assertEqual(command[0], "/bin/sh")
        emit("UserPromptSubmit", prompt="Test provider handoff")
        # Distinct integers that round to the same f64 must stay distinct
        # when the saved hook processes the completion.
        big = dict(tool_name="mcp__measure", tool_input={"id": 2**80 + 1})
        emit("PermissionRequest", **big)
        emit("PostToolUse", tool_name="mcp__measure", tool_input={"id": 2**80})
        self.assertEqual(outstanding(), [("Approve mcp__measure in the Codex terminal.",)])
        emit("PostToolUse", **big)
        self.assertFalse(outstanding())
        emit("PermissionRequest", **args)
        self.assertEqual(outstanding(), [("Approve Bash in the Codex terminal.",)])

        # A provider may invoke its saved path between any two replacements.
        def replace_and_check(path, item):
            installer["replace"](path, item)
            self.assertTrue(self.paths["hq"].is_file(), f"Lost saved hook after replacing {path}")
            for hook in (saved_command, command):
                result = subprocess.check_output(
                    hook, input='{"hook_event_name":"UnrecognizedEvent"}', text=True,
                    env=self.manager.env, timeout=5)
                self.assertEqual(result, "{}\n")

        with patch.dict(Installer.apply.__globals__, replace=replace_and_check):
            self.switch(rollback=True)
        emit("PostToolUse", **args)
        self.assertFalse(outstanding())

    def test_mismatched_prebuilt_preserves_running_release(self):
        self.switch()
        previous = self.install.current(self.paths)
        process = self.manager.process
        incompatible = self.home / "old-server"
        command = shlex.join(["/bin/sh", "-c", "exit", "collie-hook", "native",
                              "/bin/sh", "collie-hq", "codex-hook"])
        hooks = {"hooks": {"SessionStart": [{"hooks": [{"command": command}]}]}}
        incompatible.write_text("#!/bin/sh\necho " + shlex.quote(json.dumps(hooks)) + "\n")
        with self.assertRaisesRegex(RuntimeError, "Hook launcher mismatch"):
            self.install.install(incompatible)
        self.assertIs(process, self.manager.process)
        self.assertIsNone(process.poll())
        self.assertEqual(previous, self.install.current(self.paths))

    def test_aliases_without_installed_interpreter(self):
        with tempfile.TemporaryDirectory() as tmp:
            python = Path(tmp) / "python"
            python.symlink_to(sys.executable)
            with patch.dict("os.environ", COLLIE_HQ_PYTHON=str(python)):
                self.switch()
            python.unlink()
        for alias in ("hq", "rune"):
            for prefix in ([], [sys.executable]):
                result = subprocess.check_output(
                    [*prefix, self.paths[alias], "report-patch-link", "org/repo#3", "a b"],
                    env=dict(self.manager.env, PATH="/missing"), text=True, timeout=5)
                self.assertEqual(result, "#collie-review?pr=org%2Frepo%233&file=a%20b\n")

    def test_installed_commands_use_native_dispatch(self):
        self.switch()
        release = self.paths["current"].resolve()
        self.assertEqual({f.name for f in release.iterdir()},
                         {"collie-server", "collie-hq", "rollback-python"})
        self.assertFalse(os.access(release / "rollback-python", os.X_OK))
        # Block Python worker imports in this interpreter. Both stable aliases
        # must transfer the arguments to Rust before loading the worker.
        probe = """
import runpy, sys
class NoWorker:
    def find_spec(self, fullname, *args):
        if fullname.startswith('hq_'):
            raise RuntimeError('imported the compatibility worker')
sys.meta_path.insert(0, NoWorker())
sys.argv.pop(0)
runpy.run_path(sys.argv[0], run_name='__main__')
"""
        for alias in ("hq", "rune"):
            help_text = subprocess.check_output(
                [sys.executable, "-c", probe, self.paths[alias], "serve", "--help"],
                env=self.manager.env, text=True, timeout=5)
            self.assertIn("8765", help_text)
            self.assertIn("loopback", help_text)
            example = subprocess.check_output(
                [sys.executable, "-c", probe, self.paths[alias], "brief-example", "--date", "2026-03-09"],
                env=self.manager.env, text=True, timeout=5)
            self.assertEqual(json.loads(example)["date"], "2026-03-09")
            self.assertEqual(self.command(alias, "report-patch-link", "org/repo#3", "a b"),
                             "#collie-review?pr=org%2Frepo%233&file=a%20b\n")
            for command in ("codex-hooks", "claude-settings"):
                hooks = json.loads(self.command(alias, command))
                provider = command.split("-")[0]
                launch = shlex.split(hooks["hooks"]["SessionStart"][0]["hooks"][0]["command"])
                self.assertEqual(launch[-4:], [
                    str(self.paths["current"] / "collie-server"),
                    (release / "rollback-python").read_text().strip(),
                    str(self.paths["hq"]), f"{provider}-hook",
                ])
        # All aliases must reject invalid syntax in Rust, even without Python.
        for alias in ("server", "hq", "rune"):
            result = subprocess.run([self.paths[alias], "pins", "--unknown-flag"], env=dict(self.manager.env, PATH="/missing"),
                                    text=True, capture_output=True, timeout=5)
            self.assertEqual(result.returncode, 2)
            self.assertIn("--unknown-flag", result.stderr)

    def test_pair_installs_once_and_preserves_rollback(self):
        args = SimpleNamespace(rollback=False, pair=True)
        with patch.dict(Installer.pair.__globals__, build=lambda: binary):
            self.install.run(args)
        before = self.install.current(self.paths)
        journal = self.install.previous.read_bytes()
        self.manager.stop()
        with patch.dict(Installer.pair.__globals__, build=lambda: self.fail("unexpected build")):
            self.install.run(args)
        self.assertEqual(before, self.install.current(self.paths))
        self.assertEqual(journal, self.install.previous.read_bytes())
        self.switch(rollback=True)
        self.assertIsNone(self.manager.process)

    def test_pair_never_overwrites_existing_commands(self):
        args = SimpleNamespace(rollback=False, pair=True)
        self.paths["hq"].symlink_to(self.home / "missing")
        with self.assertRaisesRegex(RuntimeError, "Restore its user service"):
            self.install.run(args)
        self.assertTrue(self.paths["hq"].is_symlink())

    def test_fresh_and_interrupted(self):
        original = self.install.current(self.paths)
        self.switch()
        self.assertIn(b"ExecStart=%h/.local/bin/collie-server serve", self.paths["unit"].read_bytes())
        override = self.paths["override"]
        saved = override.read_bytes()
        override.write_bytes(b"local change")
        with self.assertRaisesRegex(RuntimeError, "local change"):
            self.switch(rollback=True)
        override.write_bytes(saved)
        self.install.previous.rename(self.install.pending)
        self.paths["rune"].unlink()
        with self.assertRaisesRegex(RuntimeError, "incomplete"):
            self.switch()
        self.switch(rollback=True)
        self.assertEqual(self.install.current(self.paths), original)
        self.assertIsNone(self.manager.process)

    def test_release_upgrade(self):
        self.switch()
        first = self.paths["current"].resolve()
        with tempfile.TemporaryDirectory() as tmp:
            python = Path(tmp) / "python"
            python.symlink_to(sys.executable)
            with patch.dict("os.environ", COLLIE_HQ_PYTHON=str(python)):
                self.switch()
            self.assertNotEqual(self.paths["current"].resolve(), first)
            self.switch(rollback=True)
        self.assertEqual(self.paths["current"].resolve(), first)

    def test_schema_guard(self):
        self.state.mkdir(parents=True)
        db = sqlite3.connect(self.state / "attention.sqlite3")
        db.execute("PRAGMA user_version=500")
        db.close()
        with self.assertRaisesRegex(RuntimeError, "Database version"):
            self.switch()
        self.assertFalse(self.paths["current"].exists())

    def test_incomplete_current_schema_stops_before_activation(self):
        self.state.mkdir(parents=True)
        file = self.state / "attention.sqlite3"
        with sqlite3.connect(file) as db:
            db.executescript((SCRIPTS.parent / "server/src/schema.sql").read_text())
            db.execute("DROP INDEX questions_recent_closed")
        db.close()
        before = file.read_bytes()
        with patch.object(self.manager, "stop", side_effect=AssertionError("Stopped existing service")):
            with self.assertRaisesRegex(RuntimeError, "workspace check"):
                self.switch()
        self.assertEqual(file.read_bytes(), before)
        self.assertFalse(self.paths["current"].exists())
        self.assertFalse(self.install.pending.exists())

    def test_launchd(self):
        manager = Launchd(self.home)
        paths = manager.paths()
        paths["rex"].symlink_to(sys.executable)
        paths["old_unit"].parent.mkdir(parents=True)
        env = {"PATH": "/custom", "COLLIE_FCM_PROJECT": "example"}
        paths["old_unit"].write_bytes(plistlib.dumps({"Label": manager.old, "EnvironmentVariables": env}))
        plan = manager.plan()
        self.assertIsNone(plan["old_unit"])
        config = plistlib.loads(plan["unit"])
        self.assertEqual(config["EnvironmentVariables"], env)
        self.assertEqual(config["ProgramArguments"], [str(self.paths["server"]), "serve"])
        self.assertEqual(config["Label"], manager.name)


if __name__ == "__main__":
    unittest.main()
