#!/usr/bin/env python3
"""Check Collie's Rex restart setup in temporary homes. Never touches the user's Rex."""
import os
from pathlib import Path
import plistlib
import shutil
import tempfile
import unittest

import collie_rex

REX = shutil.which("rex") or os.environ.get("REX_CLI")


class Rule(unittest.TestCase):
    def setUp(self):
        self.home = Path(tempfile.mkdtemp(prefix="collie-rex-")).resolve()
        self.addCleanup(shutil.rmtree, self.home)
        self.environ = {}
        self.reloads = []

    def install(self):
        return collie_rex.install_rule(self.home, REX, lambda: self.reloads.append(1), self.environ)

    def config(self):
        return self.home / ".config/rex/init.lua"

    def test_the_block_is_replaced_in_place_and_the_rest_is_kept(self):
        text = "-- mine\nrex.bind('ctrl+k', 'clear')\n"
        old = collie_rex.block(Path("/old/home"))
        merged = collie_rex.merged(text + "\n" + old + "-- after\n", collie_rex.block(self.home))
        self.assertTrue(merged.startswith(text))
        self.assertTrue(merged.endswith("-- after\n"))
        self.assertEqual(merged.count(collie_rex.BEGIN), 1)
        self.assertIn(str(self.home / ".local/bin/collie-server"), merged)
        self.assertNotIn("/old/home", merged)
        with self.assertRaises(RuntimeError):
            collie_rex.merged(collie_rex.BEGIN + "\n", "x")

    def test_paths_follow_rex_config_variables(self):
        self.assertEqual(collie_rex.config_path(self.home, {}), self.config())
        self.assertEqual(collie_rex.config_path(self.home, {"XDG_CONFIG_HOME": "/x"}), Path("/x/rex/init.lua"))
        self.assertEqual(collie_rex.config_path(self.home, {"REX_CONFIG": "/y.lua"}), Path("/y.lua"))
        self.assertTrue(collie_rex.config_path(self.home, {"REX_CONFIG": "y.lua"}).is_absolute())

    def test_quotes_are_escaped(self):
        self.assertEqual(collie_rex.lua('a"b\\c'), '"a\\"b\\\\c"')

    @unittest.skipUnless(REX, "Rex is not installed")
    def test_install_validates_writes_once_and_reloads(self):
        self.config().parent.mkdir(parents=True)
        self.config().write_text("-- mine\n")
        self.config().chmod(0o600)
        self.assertTrue(self.install())
        self.assertFalse(self.install())
        self.assertEqual(self.reloads, [1])
        text = self.config().read_text()
        self.assertTrue(text.startswith("-- mine\n"))
        self.assertEqual(self.config().stat().st_mode & 0o777, 0o600)
        self.assertEqual([p.name for p in self.config().parent.iterdir()], ["init.lua"])

    @unittest.skipUnless(REX, "Rex is not installed")
    def test_an_edit_during_installation_is_kept(self):
        self.config().parent.mkdir(parents=True)
        self.config().write_text("-- mine\n")
        checked = collie_rex.checked

        def edit(rex, path):
            checked(rex, path)
            self.config().write_text("-- edited\n")
        collie_rex.checked = edit
        self.addCleanup(setattr, collie_rex, "checked", checked)
        with self.assertRaises(RuntimeError):
            self.install()
        self.assertEqual(self.config().read_text(), "-- edited\n")
        self.assertEqual([p.name for p in self.config().parent.iterdir()], ["init.lua"])

    @unittest.skipUnless(REX, "Rex is not installed")
    def test_a_rule_rex_rejects_leaves_init_lua_alone(self):
        self.config().parent.mkdir(parents=True)
        self.config().write_text("-- mine\n")
        original = collie_rex.block
        collie_rex.block = lambda home: original(home).replace("rex.match.id", "rex.match.nope")
        self.addCleanup(setattr, collie_rex, "block", original)
        with self.assertRaises(RuntimeError):
            self.install()
        self.assertEqual(self.config().read_text(), "-- mine\n")
        self.assertEqual(self.reloads, [])
        self.assertEqual([p.name for p in self.config().parent.iterdir()], ["init.lua"])


class LoginItem(unittest.TestCase):
    def test_starts_rex_at_login_once(self):
        home = Path(tempfile.mkdtemp(prefix="collie-rex-")).resolve()
        self.addCleanup(shutil.rmtree, home)
        loaded = []
        self.assertTrue(collie_rex.install_login_item(home, loaded.append, {}))
        self.assertFalse(collie_rex.install_login_item(home, loaded.append, {}))
        path = home / "Library/LaunchAgents/local.collie.rex.plist"
        self.assertEqual(loaded, [path])
        item = plistlib.loads(path.read_bytes())
        self.assertEqual(item["ProgramArguments"], [str(home / ".local/bin/rex"), "server", "start"])
        self.assertTrue(item["RunAtLoad"] and item["AbandonProcessGroup"])
        self.assertNotIn("KeepAlive", item)

    def test_names_a_config_outside_the_default_place(self):
        home = Path("/home/me")
        item = plistlib.loads(collie_rex.login_item(home, Path("/elsewhere/init.lua")))
        self.assertEqual(item["ProgramArguments"][-2:], ["--config", "/elsewhere/init.lua"])
        item = plistlib.loads(collie_rex.login_item(home, home / ".config/rex/init.lua"))
        self.assertNotIn("--config", item["ProgramArguments"])


if __name__ == "__main__":
    unittest.main()
