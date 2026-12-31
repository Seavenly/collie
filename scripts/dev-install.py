#!/usr/bin/env python3
"""Build Collie Server and the Mac app from this checkout and install them here.

For the daily development loop between official releases. The server goes
through the managed installer, with its disposable check, health check and
rollback. The app keeps the installed bundle's connection settings and signing
identity, and the previous bundle is kept for reverting. Both report as local
builds in Settings → Updates until a published release replaces them.
"""
import argparse
import os
import plistlib
from pathlib import Path
import platform
import re
import shutil
import subprocess
import sys
import time

ROOT = Path(__file__).resolve().parents[1]
HOME = Path.home()
APP = HOME / "Applications/Collie.app"
BACKUPS = HOME / ".cache/collie/previous-apps"
LOCK = HOME / ".cache/collie/dev-install.lock"
KEEP = 3


def run(command, *, dry, env=None, cwd=ROOT):
    print("+ " + " ".join(map(str, command)), flush=True)
    if not dry:
        subprocess.run(command, check=True, env=env, cwd=cwd)


def toolchain():
    match = re.search(r'^channel\s*=\s*"([^"]+)"', (ROOT / "rust-toolchain.toml").read_text(), re.M)
    return match[1]


def pinned_cargo(channel):
    try:
        return Path(subprocess.check_output(["rustup", "which", "--toolchain", channel, "cargo"],
                                            text=True, timeout=30).strip())
    except (OSError, subprocess.CalledProcessError):
        raise SystemExit(f"Install Rust {channel} with rustup (scripts/bootstrap.sh checks for it).")


def local_env():
    # Never let a stray release variable present this build as a published one.
    env = dict(os.environ)
    env.pop("COLLIE_RELEASE_REVISION", None)
    env.setdefault("ZIG", str(ROOT / ".deps/zig-0.17.0/zig"))
    # Use the pinned toolchain even where another cargo comes first on PATH.
    # The server installer runs plain cargo, so put this one ahead of it.
    channel = toolchain()
    env["PATH"] = os.pathsep.join([str(pinned_cargo(channel).parent), env.get("PATH", "")])
    env["RUSTUP_TOOLCHAIN"] = channel
    return env


def build_revision(command):
    result = subprocess.run(command, capture_output=True, text=True, timeout=10)
    return result.stdout.strip() if result.returncode == 0 else ""


def install_server(dry):
    run([sys.executable, ROOT / "scripts/install-server.py"], dry=dry, env=local_env())
    if dry:
        return "Collie Server (dry run)"
    binary = HOME / ".local/bin/collie"
    version = subprocess.check_output([binary, "--version"], text=True, timeout=10).strip()
    revision = build_revision([binary, "build-revision"])
    if not revision.startswith("local"):
        raise SystemExit(f"Installed server does not report a local build: {revision or 'unknown'}")
    return f"{version} ({revision})"


def bundle_id(app):
    return subprocess.check_output(["defaults", "read", app / "Contents/Info", "CFBundleIdentifier"],
                                   text=True).strip()


def installed_executable(app):
    with (app / "Contents/Info.plist").open("rb") as stream:
        name = plistlib.load(stream)["CFBundleExecutable"]
    if not name or Path(name).name != name or name in (".", ".."):
        raise ValueError("Invalid app executable")
    return app / "Contents/MacOS" / name


def running(app):
    executable = installed_executable(app)
    return subprocess.run(["pgrep", "-f", f"^{executable}"], capture_output=True).returncode == 0


def quit_app(app, timeout=30):
    """Ask Collie to quit normally. Never force it: the user may need to respond."""
    if not running(app):
        return False
    subprocess.run(["osascript", "-e", f'tell application id "{bundle_id(app)}" to quit'], check=True)
    deadline = time.monotonic() + timeout
    while running(app):
        if time.monotonic() > deadline:
            raise SystemExit("Collie did not quit. Quit it yourself, then rerun with desktop.")
        time.sleep(0.5)
    return True


def prune(folder, keep=KEEP):
    """Keep the newest previous bundles. Names sort by their timestamp suffix."""
    bundles = sorted((p for p in folder.glob("Collie *.app") if p.is_dir() and not p.is_symlink()),
                     key=lambda p: p.name.rsplit(" ", 1)[-1])
    for old in bundles[:-keep] if keep else bundles:
        shutil.rmtree(old)


def swap(app, staged, backups, label):
    """Move the installed bundle aside and the verified one into its place."""
    backups.mkdir(parents=True, exist_ok=True)
    previous = backups / f"Collie {label} {time.strftime('%Y%m%d-%H%M%S')}.app"
    shutil.move(app, previous)
    try:
        os.rename(staged, app)
    except OSError:
        shutil.move(previous, app)
        raise
    prune(backups)
    return previous


def install_desktop(dry, debug, app, reopen):
    if platform.system() != "Darwin":
        raise SystemExit("Desktop installation is for macOS. On Linux, run the built target/*/collie-desktop directly.")
    if not (app / "Contents/Resources").is_dir():
        raise SystemExit(f"Install Collie at {app} first, or pass --app. Its connection settings are reused.")
    env = local_env()
    run([ROOT / "scripts/bootstrap.sh"], dry=dry, env=env)
    profile = "debug" if debug else "release"
    run(["cargo", "build", *([] if debug else ["--release"]), "--locked", "--bin", "collie-desktop"], dry=dry, env=env)
    target = Path(env.get("CARGO_TARGET_DIR", ROOT / "target"))
    binary = (target if target.is_absolute() else ROOT / target) / profile / "collie-desktop"
    staged = app.with_name("Collie.next.app")
    if not dry and staged.exists():
        # Left by an interrupted run of this script, never a user's bundle.
        shutil.rmtree(staged)
    run(["bash", ROOT / "scripts/package-mac.sh", "--from-app", app, "--binary", binary, "--output", staged],
        dry=dry, env=dict(env, COLLIE_REQUIRE_SIGN_IDENTITY="1"))
    run(["codesign", "--verify", "--strict", staged], dry=dry)
    run([staged / "Contents/MacOS/collie-desktop", "--check-connection"], dry=dry)
    if dry:
        return "Collie app (dry run)", None
    version = subprocess.check_output([binary, "--version"], text=True, timeout=10).strip()
    revision = build_revision([binary, "--build-revision"])
    if not revision.startswith("local"):
        raise SystemExit(f"Built app does not report a local build: {revision or 'unknown'}")
    was_running = quit_app(app)
    label = subprocess.check_output([installed_executable(app), "--version"], text=True,
                                    timeout=10).strip().removeprefix("collie ")
    previous = swap(app, staged, BACKUPS, label)
    subprocess.run([app / "Contents/Resources/collie", "install-desktop"], check=True)
    if reopen or was_running:
        subprocess.run(["open", app], check=True)
    return f"{version} ({revision})", previous


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("component", nargs="?", choices=["all", "server", "desktop"], default="all")
    parser.add_argument("--debug", action="store_true", help="build the app without optimizations (faster build)")
    parser.add_argument("--app", type=Path, default=APP, help="installed app to replace (default: %(default)s)")
    parser.add_argument("--no-open", action="store_true", help="leave the new app closed unless Collie was running")
    parser.add_argument("--dry-run", action="store_true", help="print the steps without building or installing")
    args = parser.parse_args()
    LOCK.parent.mkdir(parents=True, exist_ok=True)
    try:
        LOCK.mkdir()
    except FileExistsError:
        raise SystemExit(f"Another dev install is running. If none is, remove {LOCK}.")
    try:
        lines = []
        # Server first: the new app may rely on server features it introduces.
        if args.component in ("all", "server"):
            lines.append("Server: " + install_server(args.dry_run))
        if args.component in ("all", "desktop"):
            version, previous = install_desktop(args.dry_run, args.debug, args.app.expanduser(), not args.no_open)
            lines.append(f"App: {version}")
            if previous:
                lines.append(f"Previous app: {previous} (open it to revert)")
        print("\n".join(lines))
    finally:
        LOCK.rmdir()


if __name__ == "__main__":
    main()
