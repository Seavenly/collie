"""Let Rex start Collie conversations again after Rex or the computer restarts.

Each Collie terminal reports a Program Resume record naming
`~/.local/lib/collie/server/current/collie-server restore AGENT`. Rex reruns a
record by itself only when a trust rule in init.lua names the command and the
reporting process is that program. The public `collie` is a shell launcher, so
naming it would never match. This module keeps the rule in a marked block of
the user's init.lua and replaces only that block. On macOS it also adds a login item that starts the Rex server, because nothing
else starts Rex at login: the Collie app only connects to it.

Both steps are idempotent and sit outside the server's release transaction.
init.lua is the user's file, so a rollback never rewrites it.
"""
import os
from pathlib import Path
import plistlib
import json
import subprocess
import tempfile

BEGIN = "-- BEGIN Collie restart support (managed by the Collie Server installer)"
END = "-- END Collie restart support"
LABEL = "local.collie.rex"
RULE = "collie"


def lua(text):
    return '"' + text.replace("\\", "\\\\").replace('"', '\\"') + '"'


def block(home):
    command = home / ".local/lib/collie/server/current/collie-server"
    return "\n".join([
        BEGIN,
        "-- After a restart, Rex runs this command in each restored Collie terminal",
        "-- to start its conversation again. The installer replaces this block.",
        f'rex.set("resume.trust.{RULE}", {{',
        f'  command = {{ {lua(str(command))}, "restore", rex.match.id }},',
        '  env = { COLLIE_SERVER_STATE = "keep" },',
        "})",
        END,
    ]) + "\n"


def config_path(home, environ=os.environ):
    if environ.get("REX_CONFIG"):
        return Path(os.path.abspath(environ["REX_CONFIG"]))
    base = Path(environ["XDG_CONFIG_HOME"]) if environ.get("XDG_CONFIG_HOME") else home / ".config"
    return base / "rex/init.lua"


def merged(text, managed):
    start, end = text.find(BEGIN), text.find(END)
    if start != -1 and end > start:
        tail = text[end + len(END):]
        return text[:start] + managed + tail.removeprefix("\n")
    if start != -1 or end != -1:
        raise RuntimeError("Rex's init.lua has an incomplete Collie block. Remove it and install again.")
    if text and not text.endswith("\n"):
        text += "\n"
    return text + ("\n" if text else "") + managed


def checked(rex, path):
    """Load a candidate init.lua with this Rex and confirm the rule is in force."""
    result = subprocess.run([str(rex), "config", "check", str(path), "--json"],
                            capture_output=True, text=True, timeout=30)
    try:
        report = json.loads(result.stdout)
    except ValueError:
        raise RuntimeError("Rex could not check its configuration.") from None
    errors = [d for d in report.get("diagnostics") or [] if d.get("severity") == "error"]
    rules = {r.get("name") for r in report.get("resume_rules") or []}
    if result.returncode or errors or RULE not in rules:
        raise RuntimeError("Rex rejected Collie's restart rule. Check init.lua with `rex config check`.")


def install_rule(home, rex, reload, environ=os.environ):
    """Write the rule. Return True when init.lua changed."""
    path = config_path(home, environ)
    if path.is_symlink():
        path = path.resolve()
    current = path.read_text() if path.exists() else ""
    updated = merged(current, block(home))
    if updated == current:
        return False
    path.parent.mkdir(parents=True, exist_ok=True)
    mode = path.stat().st_mode & 0o777 if path.exists() else 0o644
    fd, name = tempfile.mkstemp(prefix=".init-", suffix=".lua", dir=path.parent)
    try:
        with os.fdopen(fd, "w") as file:
            file.write(updated)
        os.chmod(name, mode)
        checked(rex, name)
        if (path.read_text() if path.exists() else "") != current:
            raise RuntimeError("Rex's init.lua changed during installation. Install again.")
        os.replace(name, path)
    except BaseException:
        Path(name).unlink(missing_ok=True)
        raise
    reload()
    return True


def login_item(home, config):
    log = home / "Library/Logs/collie-rex.log"
    command = [str(home / ".local/bin/rex"), "server", "start"]
    # A login item doesn't see variables set by shell startup, such as
    # REX_CONFIG. Name a config file outside the default place.
    if config != config_path(home, {}):
        command += ["--config", str(config)]
    return plistlib.dumps({
        "Label": LABEL,
        "ProgramArguments": command,
        "RunAtLoad": True,
        # `rex server start` leaves a detached server running after it exits.
        "AbandonProcessGroup": True,
        "StandardOutPath": str(log),
        "StandardErrorPath": str(log),
    })


def install_login_item(home, launchctl, environ=os.environ):
    """Start Rex at login. Loading the item also starts Rex now if it isn't running."""
    path = home / "Library/LaunchAgents" / f"{LABEL}.plist"
    body = login_item(home, config_path(home, environ))
    if path.exists() and path.read_bytes() == body:
        return False
    path.parent.mkdir(parents=True, exist_ok=True)
    (home / "Library/Logs").mkdir(parents=True, exist_ok=True)
    fd, name = tempfile.mkstemp(prefix=f".{LABEL}-", suffix=".plist", dir=path.parent)
    with os.fdopen(fd, "wb") as file:
        file.write(body)
    os.chmod(name, 0o644)
    os.replace(name, path)
    launchctl(path)
    return True


def reload_rex(rex):
    # A stopped server reads init.lua when it starts.
    subprocess.run([str(rex), "--autostart=false", "--timeout", "4s", "config", "reload"],
                   capture_output=True, timeout=30)


def bootstrap(path):
    domain = f"gui/{os.getuid()}"
    subprocess.run(["plutil", "-lint", "-s", str(path)], check=True, timeout=30)
    subprocess.run(["launchctl", "bootout", f"{domain}/{LABEL}"], capture_output=True, timeout=30)
    subprocess.run(["launchctl", "bootstrap", domain, str(path)], check=True, capture_output=True, timeout=30)


def install(home, mac):
    rex = home / ".local/bin/rex"
    if not os.access(rex, os.X_OK):
        raise RuntimeError("Install Rex to restore conversations after a restart.")
    install_rule(home, rex, lambda: reload_rex(rex))
    if mac:
        install_login_item(home, bootstrap)
