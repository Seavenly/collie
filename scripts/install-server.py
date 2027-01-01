#!/usr/bin/env python3
"""Install a matched Collie Server release, or restore the preceding installation."""
import argparse
import base64
from contextlib import closing
import fcntl
import hashlib
from http.client import HTTPConnection, HTTPException
import json
import os
from pathlib import Path
import re
import select
import shlex
import sqlite3
import stat
import subprocess
import sys
import tempfile
import time
from uuid import uuid4

import collie_rex
from collie_service import Launchd, Systemd

SCRIPTS = Path(__file__).resolve().parent


def server_setting(name):
    for prefix in ("COLLIE_SERVER_", "COLLIE_HQ_", "RUNE_HQ_", "RUNE_REX_HQ_"):
        if value := os.environ.get(prefix + name):
            return value
    return None


def build():
    manifest = SCRIPTS.parent / "server/Cargo.toml"
    command = ["cargo", "build", "--release", "--locked", "--manifest-path", manifest,
               "--message-format=json-render-diagnostics", "--bin", "collie-server"]
    output = subprocess.check_output(command, text=True)
    artifacts = [json.loads(line) for line in output.splitlines()]
    return Path(next(item["executable"] for item in artifacts if item.get("executable")
                     and item["target"]["name"] == "collie-server"))


def healthy(port, token_file, native):
    try:
        token = token_file.read_text().strip()
        if not re.fullmatch(r"[a-f0-9]{64}", token):
            return False
        with closing(HTTPConnection("127.0.0.1", port, timeout=4)) as client:
            client.request("GET", "/v1/attention?scope=live", headers={"Authorization": "Bearer " + token})
            response = client.getresponse()
            if response.status != 200 or (native and response.getheader("Collie-Events") != "collie.events.v1"):
                return False
            data = json.loads(response.read(16 * 1024 * 1024 + 1))
            return isinstance(data, dict) and all(isinstance(data.get(k), list) for k in ("questions", "waits", "agents"))
    except (OSError, ValueError, HTTPException):
        return False


def schema(file):
    with closing(sqlite3.connect(file.resolve().as_uri() + "?mode=ro", uri=True)) as db:
        return db.execute("PRAGMA user_version").fetchone()[0]


def smoke(release):
    # Do not run monitors against the real workspace or inherit push settings.
    with tempfile.TemporaryDirectory(prefix="collie-verify-") as scratch:
        root = Path(scratch)
        env = {"HOME": scratch, "PATH": "/usr/bin:/bin", "COLLIE_SERVER_STATE": scratch,
               "PYTHONDONTWRITEBYTECODE": "1"}
        with subprocess.Popen([release / "collie-server", "serve", "--port", "0"], env=env,
                              stdout=subprocess.PIPE, text=True) as process:
            try:
                if not select.select([process.stdout], [], [], 30)[0]:
                    raise RuntimeError("Staged server timed out.")
                line = process.stdout.readline().strip()
                match = re.fullmatch(r"Collie Server listening on 127\.0\.0\.1:([0-9]+)", line)
                if not match or not healthy(int(match[1]), root / "token", True):
                    raise RuntimeError("Staged server failed its authenticated startup check.")
                return schema(root / "attention.sqlite3")
            finally:
                process.terminate()
                try:
                    process.wait(timeout=6)
                except subprocess.TimeoutExpired:
                    process.kill()


def release_id(files):
    digest = hashlib.sha256()
    for name, body in sorted(files.items()):
        digest.update(name.encode() + b"\0" + hashlib.sha256(body).digest())
    return digest.hexdigest()


def verify_release(release):
    files = {}
    for file in release.iterdir():
        if file.is_symlink():
            raise RuntimeError("Unexpected symlink inside the staged release.")
        if file.name != "__pycache__":
            files[file.name] = file.read_bytes()
    if release.is_symlink() or release_id(files) != release.name:
        raise RuntimeError("The staged release has been modified. Inspect it before installing.")


def check_launcher(release):
    with tempfile.TemporaryDirectory(prefix="collie-hooks-") as scratch:
        folder = Path(scratch) / ".local/lib/collie/server"
        folder.mkdir(parents=True)
        (folder / "releases").symlink_to(release.parent.resolve())
        for action in ("codex-hooks", "claude-settings"):
            output = subprocess.check_output(
                [release / "collie", action], stdin=subprocess.DEVNULL, timeout=10,
                env={"HOME": scratch, "PATH": "/usr/bin:/bin", "COLLIE_SERVER_STATE": scratch})
            command = json.loads(output)["hooks"]["SessionStart"][0]["hooks"][0]["command"]
            if shlex.split(command) != [str(folder / "current/collie"), action.split("-")[0] + "-hook"]:
                raise RuntimeError("Hook launcher mismatch. Build Collie Server from this checkout.")


def stage(folder, binary):
    # Restricted SSH installations can select the helper from the same
    # immutable release as the server, including after an atomic rollback.
    files = {
        "collie-server": binary.read_bytes(),
        "collie": (SCRIPTS / "collie-command").read_bytes(),
        "client-update.py": (SCRIPTS / "client-update.py").read_bytes(),
    }
    release = folder / release_id(files)
    if release.exists():
        verify_release(release)
    else:
        with tempfile.TemporaryDirectory(dir=folder) as tmp:
            for name, body in files.items():
                target = Path(tmp) / name
                target.write_bytes(body)
                target.chmod(0o600 if name == "client-update.py" else 0o700)
            os.rename(tmp, release)
    check_launcher(release)
    return release, smoke(release)


def capture(path):
    if path.is_symlink():
        return {"link": os.readlink(path)}
    if not path.exists():
        return None
    if not path.is_file():
        raise RuntimeError(f"Unexpected non-file at {path}")
    return {"body": base64.b64encode(path.read_bytes()).decode(), "mode": stat.S_IMODE(path.stat().st_mode)}


def entry(value):
    if value is None:
        return None
    if isinstance(value, str):
        return {"link": value}
    return {"body": base64.b64encode(value).decode(), "mode": 0o600}


def replace(path, item):
    if item is None:
        path.unlink(missing_ok=True)
        return
    path.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
    temporary = path.with_name(f".{path.name}.{uuid4().hex}")
    try:
        if "link" in item:
            temporary.symlink_to(item["link"])
        else:
            with os.fdopen(os.open(temporary, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600), "wb") as out:
                out.write(base64.b64decode(item["body"]))
                os.fchmod(out.fileno(), item["mode"])
                out.flush()
                os.fsync(out.fileno())
        os.replace(temporary, path)
    finally:
        temporary.unlink(missing_ok=True)


def write_json(path, value):
    replace(path, entry(json.dumps(value).encode()))


class Installer:
    def __init__(self, home, manager, state, port=8765):
        self.home = home
        self.manager = manager
        self.state = state
        self.port = port
        self.folder = home / ".local/lib/collie/server"
        self.releases = self.folder / "releases"
        self.pending = self.folder / "pending.json"
        self.previous = self.folder / "previous.json"
        binary = home / ".local/bin"
        self.desktop = self.folder.parent / "desktop/collie"
        self.paths = {"current": self.folder / "current", "server": binary / "collie",
                      "state_alias": self.state.parent.parent / "rune-rex-hq",
                      "previous_current": home / ".local/lib/collie-server/current",
                      "legacy": binary / "collie-server", "hq": binary / "collie-hq",
                      "rune": binary / "rune-hq", **manager.paths()}

    def previous_state(self):
        if self.state.parts[-2:] != ("collie", "server"):
            return None
        candidates = [self.state.parent.parent / name for name in ("collie-hq", "rune-rex-hq")]
        found = [path for path in candidates if path.is_dir() and not path.is_symlink()]
        if len(found) > 1 or (found and self.state.exists()):
            raise RuntimeError("Multiple server state directories found. Resolve the conflict before upgrading.")
        return found[0] if found else None

    def move_state(self, record, restoring):
        if not record.get("prior_state"):
            return
        old = Path(record["prior_state"])
        source, dest = (self.state, old) if restoring else (old, self.state)
        if source.exists():
            if os.path.lexists(dest):
                raise RuntimeError("Refusing to merge two server state directories.")
            dest.parent.mkdir(parents=True, exist_ok=True, mode=0o700)
            source.rename(dest)
        elif not dest.is_dir():
            raise RuntimeError("Missing workspace during migration.")

    def commands(self):
        commands = {"server": str(self.folder / "current/collie")}
        state_alias = self.paths["state_alias"]
        if (self.state.parts[-2:] == ("collie", "server") and state_alias.is_symlink()
                and os.readlink(state_alias) == "collie-hq"):
            commands["state_alias"] = None
        current = self.paths["previous_current"]
        if current.is_symlink() and current.resolve().parent == current.parent / "releases":
            commands["previous_current"] = None
        # Remove only launcher files owned by a previous installation.
        for key in ("legacy", "hq", "rune"):
            path = self.paths[key]
            if path.is_symlink():
                target = os.readlink(path)
                expected = self.home / ".local/lib/collie-server/current" / path.name
                if target == str(expected) or (key == "rune" and target == "collie-hq"):
                    commands[key] = None
            elif key == "hq" and path.is_file():
                body = path.read_bytes()
                if b"codex-hook" in body and b"attention.sqlite3" in body:
                    commands[key] = None
        return commands

    def verify(self, native):
        deadline = time.monotonic() + 18
        while time.monotonic() < deadline:
            if self.manager.owns_listener(self.port) and healthy(self.port, (self.previous_state() or self.state) / "token", native):
                return
            time.sleep(.2)
        raise RuntimeError("The selected service did not pass the authenticated health check.")

    def current(self, keys):
        return {name: capture(self.paths[name]) for name in keys}

    def apply(self, files):
        # Keep saved hook paths callable between atomic replacements.
        # Publish current before linking commands, and unlink it only
        # after restoring every command that used to point through it.
        order = list(files)
        order.remove("current")
        if files["current"] is None:
            order.append("current")
        else:
            order.insert(0, "current")
        for name in order:
            item = files[name]
            if capture(self.paths[name]) != item:
                replace(self.paths[name], item)

    def restore(self, record):
        self.manager.stop()
        self.manager.prepare_restore(record["status"])
        self.move_state(record, not record.get("reverse"))
        self.apply(record["before"])
        # Desktop may have been registered after a first server installation.
        if (not record["before"]["server"] and self.desktop.is_file()
                and not os.path.lexists(self.paths["server"])):
            self.paths["server"].symlink_to(self.desktop)
        self.manager.start(record["status"])
        if any(item["active"] for item in record["status"].values()):
            self.verify(record["before"]["current"] is not None)

    def check_database(self, version):
        file = (self.previous_state() or self.state) / "attention.sqlite3"
        if file.exists() and schema(file) != version:
            raise RuntimeError("Database version differs from the selected release. Check a copy with "
                               "test-server-schema.py --check-copy and migrate the existing host before switching.")

    def install(self, binary):
        release, version = stage(self.releases, binary)
        self.check_database(version)
        # Check the actual schema with the staged binary while the current
        # service is still available. A version stamp alone can be stale.
        prior = self.previous_state()
        database = (prior or self.state) / "attention.sqlite3"
        if database.exists():
            with tempfile.TemporaryDirectory(prefix="collie-upgrade-") as scratch:
                checked = subprocess.run(
                    [release / "collie-server", "check-upgrade", database.resolve()],
                    env={"HOME": scratch, "COLLIE_SERVER_STATE": scratch, "PATH": "/usr/bin:/bin"},
                    stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, timeout=120,
                )
            if checked.returncode:
                raise RuntimeError("The staged server failed its workspace check. The service was not changed.")
        target = {"current": str(release), **self.commands(), **self.manager.plan()}
        after = {name: entry(value) for name, value in target.items()}
        before = self.current(after)
        desktop = entry(str(self.desktop))
        if before["server"] not in (None, desktop, after["server"]):
            raise RuntimeError(f"Refusing to replace an unrelated command at {self.paths['server']}")
        if before["current"] and (not self.paths["current"].is_symlink() or
                                  self.paths["current"].resolve().parent != self.releases.resolve()):
            raise RuntimeError("The current release path is not a symlink.")
        status = self.manager.status()
        if not prior and before == after and status == self.manager.desired():
            self.verify(True)
            return
        record = dict(before=before, after=after, status=status, version=version, state=str(self.state),
                      prior_state=str(prior) if prior else None)
        write_json(self.pending, record)
        try:
            self.manager.stop()
            self.move_state(record, False)
            self.apply(after)
            self.manager.start(self.manager.desired())
            self.verify(True)
        except BaseException:
            self.restore(record)
            self.pending.unlink()
            raise
        if not prior and before == after:
            self.pending.unlink()
        else:
            os.replace(self.pending, self.previous)

    def rollback(self):
        interrupted = self.pending.exists()
        path = self.pending if interrupted else self.previous
        if not path.is_file():
            raise RuntimeError("No local rollback record exists.")
        record = json.loads(path.read_bytes())
        if Path(record["state"]).resolve() != self.state.resolve():
            raise RuntimeError("Restore the original state directory setting before rollback.")
        self.check_database(record["version"])
        for key, installed in record["after"].items():
            current = capture(self.paths[key])
            if key == "server" and not installed and current == entry(str(self.desktop)):
                continue
            if current != installed and current != record["before"][key]:
                raise RuntimeError(f"Preserving a local change at {self.paths[key]}. Restore it before rollback.")
        if interrupted:
            self.restore(record)
        else:
            if record["before"]["current"]:
                prior = Path(record["before"]["current"]["link"])
                verify_release(prior)
                if prior.parent != self.releases or smoke(prior) != record["version"]:
                    raise RuntimeError("Previous release failed its startup check.")
            # If rollback fails, leave the working release selected. A crash
            # during rollback can also be recovered from this reverse journal.
            reverse = dict(record, reverse=True, before=record["after"], after=record["before"], status=self.manager.status())
            write_json(self.pending, reverse)
            try:
                self.restore(record)
            except BaseException:
                self.restore(reverse)
                self.pending.unlink()
                raise
            self.pending.unlink()
        path.unlink()

    def pair(self):
        # Pairing must never perform an implicit upgrade. Inspect the selected
        # service under the same lock that serializes upgrade and rollback.
        status = self.manager.status()
        if any(state["active"] for name, state in status.items() if name != self.manager.name):
            raise RuntimeError("An older workspace service is active. Check it before pairing.")
        if self.paths["unit"].is_file():
            self.manager.start_current()
            self.verify(self.paths["current"].is_symlink())
            return
        existing = any(os.path.lexists(path) for key, path in self.paths.items()
                       if key != "rex" and not (key == "server" and path.is_symlink()
                                                and os.readlink(path) == str(self.desktop)))
        if existing or self.previous_state() or any(state["active"] or state.get("enabled") for state in status.values()):
            raise RuntimeError("Existing workspace installation found. Restore its user service before pairing.")
        self.install(build())

    def run(self, args):
        self.releases.mkdir(mode=0o700, parents=True, exist_ok=True)
        with (self.folder / "install.lock").open("a") as lock:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
            if (self.home / ".local/lib/collie-server/pending.json").is_file():
                raise RuntimeError("Recover the interrupted previous installation before migration.")
            if args.rollback:
                self.rollback()
            elif self.pending.exists():
                raise RuntimeError("An incomplete activation was found. Run --rollback first.")
            elif args.pair:
                self.pair()
            else:
                self.install(args.binary or build())


def main():
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    options = parser.add_mutually_exclusive_group()
    options.add_argument("--binary", type=Path, help="use this prebuilt collie-server instead of building from source")
    options.add_argument("--rollback", action="store_true", help="restore the previous service and commands")
    options.add_argument("--pair", action="store_true",
                         help="start the selected service or install Rust on a new host")
    args = parser.parse_args()
    home = Path.home()
    if sys.platform == "darwin":
        manager = Launchd(home)
    elif sys.platform.startswith("linux"):
        manager = Systemd(home)
    else:
        parser.error("Collie Server installation supports macOS and Linux.")
    state = Path(os.environ.get("XDG_STATE_HOME", home / ".local/state"))
    override = server_setting("STATE")
    folder = Path(override) if override else state / "collie/server"
    if args.pair and folder != home / ".local/state/collie/server":
        parser.error("Pairing expects the standard token path. Use manual setup for custom state directories.")
    Installer(home, manager, folder).run(args)
    if args.rollback:
        print("Restored the preceding Collie installation.")
        return
    print("Collie Server is ready on 127.0.0.1:8765.")
    try:
        collie_rex.install(home, sys.platform == "darwin")
    except (OSError, RuntimeError, subprocess.SubprocessError) as error:
        print(f"Conversations won't restart with Rex yet: {error}", file=sys.stderr)


if __name__ == "__main__":
    try:
        main()
    except (OSError, RuntimeError, ValueError, sqlite3.Error, subprocess.SubprocessError) as error:
        sys.exit(str(error))
