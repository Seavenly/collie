"""User service integration for versioned Collie Server installations."""
import os
from pathlib import Path
import plistlib
import re
import subprocess
import time


def run(*args, check=True):
    return subprocess.run(args, capture_output=True, text=True, timeout=30, check=check)


def wait_stopped(running):
    for _ in range(80):
        if not running():
            return
        time.sleep(.125)
    raise RuntimeError("The previous workspace service did not stop.")


class Systemd:
    name = "collie.service"
    old = "collie-hq.service"
    ancient = "rune-rex-hq.service"

    def __init__(self, home):
        self.folder = home / ".config/systemd/user"

    def paths(self):
        paths = {"unit": self.folder / self.name,
                 "old_unit": self.folder / self.old,
                 "old_override": self.folder / (self.old + ".d/90-collie-server.conf"),
                 "override": self.folder / (self.name + ".d/90-collie-server.conf")}
        # Include migrated drop-ins in the same rollback journal as the service.
        for source in (self.folder / (self.old + ".d")).glob("*.conf"):
            if source.name != paths["override"].name:
                paths["drop:" + source.name] = paths["override"].parent / source.name
        return paths

    def plan(self):
        # Retain the existing unit and unrelated drop-ins, including FCM
        # credentials and PYTHONPATH. A fresh installation uses the stock unit.
        override = (b"[Service]\nExecStart=\nExecStart=%h/.local/bin/collie serve\n"
                    b"UMask=0077\nKillMode=mixed\n")
        files = {"override": override}
        prior = self.paths()["old_override"]
        if prior.is_file() and prior.read_bytes() == override.replace(b"/bin/collie ", b"/bin/collie-server "):
            files["old_override"] = None
        if not self.paths()["unit"].exists():
            old = self.paths()["old_unit"]
            if old.is_file():
                files["old_unit"] = None
                files["unit"] = re.sub(rb"(?m)^ExecStart=.*$", b"ExecStart=%h/.local/bin/collie serve", old.read_bytes())
            else:
                files["unit"] = Path(__file__).with_name("collie-server.service").read_bytes()
            for key, dest in self.paths().items():
                if key.startswith("drop:") and not dest.exists():
                    files[key] = (self.folder / (self.old + ".d") / dest.name).read_bytes()
        return files

    def pid(self, name):
        result = run("systemctl", "--user", "show", "--property=MainPID", "--value", name, check=False)
        return int(result.stdout.strip() or 0)

    def owns_listener(self, port):
        address = f"0100007F:{port:04X}"
        sockets = set()
        for line in Path("/proc/net/tcp").read_text().splitlines()[1:]:
            fields = line.split()
            if fields[1] == address and fields[3] == "0A":
                sockets.add(f"socket:[{fields[9]}]")
        if not sockets:
            return False
        for name in (self.name, self.old, self.ancient):
            pid = self.pid(name)
            if pid:
                try:
                    for fd in Path(f"/proc/{pid}/fd").iterdir():
                        try:
                            if os.readlink(fd) in sockets:
                                return True
                        except FileNotFoundError:
                            continue
                except FileNotFoundError:
                    continue
        return False

    def status(self):
        run("systemctl", "--user", "show", "--property=Version")
        return {name: {
            "active": run("systemctl", "--user", "is-active", name, check=False).stdout.strip()
                      in ("active", "activating", "reloading"),
            "enabled": run("systemctl", "--user", "is-enabled", name, check=False).stdout.strip() == "enabled",
        } for name in (self.name, self.old, self.ancient)}

    def stop(self):
        for name, state in self.status().items():
            if state["active"]:
                run("systemctl", "--user", "stop", name)
            if state["enabled"] and name != self.name:
                run("systemctl", "--user", "disable", name)

    def desired(self):
        return {self.name: {"active": True, "enabled": True},
                self.old: {"active": False, "enabled": False},
                self.ancient: {"active": False, "enabled": False}}

    def start_current(self):
        run("systemctl", "--user", "enable", "--now", self.name)

    def start(self, target):
        run("systemctl", "--user", "daemon-reload")
        for name, state in self.status().items():
            if state["enabled"] != target[name]["enabled"]:
                action = "enable" if target[name]["enabled"] else "disable"
                run("systemctl", "--user", action, name)
            if target[name]["active"]:
                run("systemctl", "--user", "start", name)

    def prepare_restore(self, target):
        # Remove the enablement link while its target unit still exists.
        if not target[self.name]["enabled"] and self.status()[self.name]["enabled"]:
            run("systemctl", "--user", "disable", self.name)


class Launchd:
    name = "local.collie.server"
    old = "local.collie.hq"
    ancient = "local.rune-rex.hq"

    def __init__(self, home):
        self.home = home
        self.domain = f"gui/{os.getuid()}"
        self.folder = home / "Library/LaunchAgents"

    def paths(self):
        return {"unit": self.folder / (self.name + ".plist"),
                "old_unit": self.folder / (self.old + ".plist"),
                "ancient_unit": self.folder / (self.ancient + ".plist"),
                "rex": self.home / ".local/bin/rex"}

    def plan(self):
        paths = self.paths()
        current = paths["unit"] if paths["unit"].exists() else paths["old_unit"]
        if not current.exists():
            current = paths["ancient_unit"]
        config = plistlib.loads(current.read_bytes()) if current.exists() else {}
        log = self.home / "Library/Logs/collie.log"
        log.parent.mkdir(parents=True, exist_ok=True)
        binary = self.home / ".local/bin/collie"
        config.pop("Program", None)
        config.update(Label=self.name, ProgramArguments=[str(binary), "serve"], Umask=0o077)
        config.setdefault("WorkingDirectory", str(self.home))
        config.setdefault("RunAtLoad", True)
        config.setdefault("KeepAlive", {"SuccessfulExit": False})
        config.setdefault("ThrottleInterval", 10)
        for key in ("StandardOutPath", "StandardErrorPath"):
            if key not in config or config[key] == str(log.with_name("collie-hq.log")):
                config[key] = str(log)
        search = (f"{binary.parent}:{self.home}/.local/share/mise/shims:"
                  "/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin")
        config.setdefault("EnvironmentVariables", {}).setdefault("PATH", search)
        files = {"unit": plistlib.dumps(config)}
        for key in ("old_unit", "ancient_unit"):
            if paths[key].exists():
                files[key] = None
        if not os.access(paths["rex"], os.X_OK):
            if paths["rex"].exists() and not paths["rex"].is_symlink():
                raise RuntimeError("The existing Rex command is not executable.")
            cli = Path(os.environ.get("REX_CLI", self.home / "Library/Application Support/com.superlogical.rex"
                                      "/RexServer/Versions/Current/Rex Server.app/Contents/MacOS/rex"))
            if not cli.is_absolute() or not cli.is_file() or not os.access(cli, os.X_OK):
                raise RuntimeError("Install Rex.app or set REX_CLI to the absolute path of the Rex CLI.")
            files["rex"] = str(cli)
        return files

    def owns_listener(self, port):
        for name in (self.name, self.old, self.ancient):
            job = run("launchctl", "print", f"{self.domain}/{name}", check=False)
            pid = re.search(r"(?m)^\s*pid = (\d+)$", job.stdout)
            if pid and run("/usr/sbin/lsof", "-nP", "-a", "-p", pid[1], "-t",
                           f"-iTCP@127.0.0.1:{port}", "-sTCP:LISTEN", check=False).returncode == 0:
                return True
        return False

    def loaded(self, name):
        return run("launchctl", "print", f"{self.domain}/{name}", check=False).returncode == 0

    def status(self):
        run("launchctl", "print", self.domain)
        return {name: {"active": self.loaded(name)} for name in (self.name, self.old, self.ancient)}

    def stop(self):
        for name, state in self.status().items():
            if state["active"]:
                run("launchctl", "bootout", f"{self.domain}/{name}")
                wait_stopped(lambda: self.loaded(name))

    def desired(self):
        return {self.name: {"active": True}, self.old: {"active": False}, self.ancient: {"active": False}}

    def start_current(self):
        if self.loaded(self.name):
            run("launchctl", "kickstart", f"{self.domain}/{self.name}")
        else:
            run("launchctl", "bootstrap", self.domain, self.paths()["unit"])

    def start(self, target):
        for name, state in target.items():
            if state["active"]:
                path = self.folder / (name + ".plist")
                run("plutil", "-lint", "-s", path)
                run("launchctl", "bootstrap", self.domain, path)

    def prepare_restore(self, target):
        pass
