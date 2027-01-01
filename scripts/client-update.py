"""Collie's fixed SSH update operation, bundled with clients and managed servers.

No shell arguments, source checkout, GitHub credentials or running service required.
The client has checked the signed manifest. The target constructs its own URL
and verifies the exact bytes again before executing the bundled installer.
"""
import fcntl
import hashlib
import json
import os
from pathlib import Path
import platform
import re
import shutil
import subprocess
import sys
import tarfile
import tempfile
import time
from urllib.request import urlopen

ROOT = Path.home() / ".local/lib/collie/server"
WORK = ROOT / "updates"
BINARY = ROOT / "current/collie-server"
STATUS = WORK / "status.json"
INSTALLER = WORK / "installer"
MAX = 512 * 1024 * 1024


def target():
    arch = {"arm64": "aarch64"}.get(platform.machine(), platform.machine())
    return arch + {"Linux": "-unknown-linux-gnu", "Darwin": "-apple-darwin"}.get(platform.system(), "")


def version(binary):
    text = subprocess.check_output([binary, "--version"], text=True, timeout=5).strip()
    match = re.fullmatch(r"collie-server (\d+\.\d+\.\d+)", text)
    if not match:
        raise ValueError("Unknown server version")
    return match[1]


def build(binary):
    # Older servers lack this command. A missing revision is never labelled.
    try:
        result = subprocess.run([binary, "build-revision"], capture_output=True, text=True, timeout=5)
    except (OSError, subprocess.SubprocessError):
        return None
    text = result.stdout.strip()
    if result.returncode or not re.fullmatch(r"release [0-9a-f]{40}|local( [0-9a-f]{4,40})?", text):
        return None
    return text


def selected_binary():
    # The first update must be able to find the service it is replacing.
    if BINARY.exists():
        return BINARY
    return Path.home() / ".local/lib/collie-server/current/collie-server"


def running():
    binary = selected_binary()
    if not binary.exists():
        return None
    if sys.platform == "darwin":
        label = "local.collie.server" if binary == BINARY else "local.collie.hq"
        job = subprocess.run(["launchctl", "print", f"gui/{os.getuid()}/{label}"],
                             capture_output=True, text=True, timeout=5)
        pid = re.search(r"(?m)^\s*pid = (\d+)$", job.stdout)
        if not pid:
            return None
        files = subprocess.check_output(["/usr/sbin/lsof", "-a", "-p", pid[1], "-d", "txt",
                                         "-Fn"], text=True, timeout=5)
        if "n" + str(binary.resolve()) not in files.splitlines():
            return None
    else:
        unit = "collie.service" if binary == BINARY else "collie-hq.service"
        pid = subprocess.run(["systemctl", "--user", "show", unit,
                              "--property=MainPID", "--value"], capture_output=True,
                             text=True, timeout=5).stdout.strip()
        if not pid.isdigit() or not Path(f"/proc/{pid}/exe").resolve() == binary.resolve():
            return None
    return version(binary)


def write(path, value):
    with tempfile.NamedTemporaryFile(dir=WORK, delete=False) as tmp:
        tmp.write(value)
    os.replace(tmp.name, path)


def status(message, busy=True, *, completed=None, operation=None):
    # Keep history with the host, including upgrades from other clients.
    history = json.loads(STATUS.read_bytes()).get("history", []) if STATUS.exists() else []
    if completed:
        history.insert(0, dict(at=int(time.time()), **completed))
    write(STATUS, json.dumps(dict(message=message, busy=busy, history=history[:10],
                                  operation=operation, verified=completed is not None)).encode())


def recovery():
    # Never expose a first-install rollback (which would uninstall the service).
    # Bind confirmation to the journal observed on this exact host.
    if not INSTALLER.exists():
        return None
    for name in ("pending", "previous"):
        record = ROOT / f"{name}.json"
        if record.is_file():
            data = record.read_bytes()
            before = json.loads(data)["before"]
            previous = before.get("current") or before.get("legacy")
            if previous and previous.get("link"):
                return hashlib.sha256(data).hexdigest()
            return None
    return None


def inspect():
    info = dict(message="", busy=False)
    if STATUS.exists():
        info.update(json.loads(STATUS.read_bytes()))
    if info["busy"]:
        with (WORK / "lock").open("a") as lock:
            try:
                fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
                info.update(busy=False, verified=False, message="Update interrupted. Check recovery before retrying.")
            except BlockingIOError:
                pass
    current = running()
    info.update(target=target(), running=current, build=build(selected_binary()) if current else None,
                recovery=recovery())
    return info


def unpack(archive, folder, stem):
    size = 0
    with tarfile.open(archive, "r:gz") as package:
        for index, entry in enumerate(package):
            parts = Path(entry.name).parts
            size += entry.size
            if (not parts or parts[0] != stem or ".." in parts or size > MAX or index > 1024
                    or not (entry.isfile() or entry.isdir())):
                raise ValueError("Invalid package contents")
            dest = folder.joinpath(*parts)
            if entry.isdir():
                dest.mkdir(parents=True, exist_ok=True)
            else:
                dest.parent.mkdir(parents=True, exist_ok=True)
                with package.extractfile(entry) as source, dest.open("xb") as out:
                    shutil.copyfileobj(source, out)
                dest.chmod(0o700 if entry.mode & 0o111 else 0o600)
    return folder / stem


def fetch(request, folder):
    tag, commit, asset = request["tag"], request["commit"], request["asset"]
    match = re.fullmatch(r"server-v(\d+\.\d+\.\d+)(-preview\.\d+)?", tag)
    stem = f"collie-server-{commit[:12]}-{target()}"
    if (not match or not re.fullmatch("[0-9a-f]{40}", commit) or asset["name"] != stem + ".tar.gz"
            or not 0 < asset["bytes"] <= MAX):
        raise ValueError("Incompatible update")
    if tuple(map(int, match[1].split("."))) <= tuple(map(int, request["current"].split("."))):
        raise ValueError("Refusing a downgrade")
    if shutil.disk_usage(folder).free < MAX + asset["bytes"]:
        raise ValueError("Insufficient space to stage update")
    archive = folder / "server.tar.gz"
    url = f"https://github.com/Seavenly/collie/releases/download/{tag}/{stem}.tar.gz"
    sha = hashlib.sha256()
    with urlopen(url, timeout=45) as response, archive.open("xb") as out:
        if not response.url.startswith("https://"):
            raise ValueError("Insecure download")
        while chunk := response.read(256 * 1024):
            if out.tell() + len(chunk) > asset["bytes"]:
                raise ValueError("Unexpected package size")
            sha.update(chunk)
            out.write(chunk)
    if archive.stat().st_size != asset["bytes"] or sha.hexdigest() != asset["sha256"]:
        raise ValueError("Package verification failed")
    package = unpack(archive, folder, stem)
    if (package / "REVISION").read_text().strip() != commit or version(package / "collie-server") != match[1]:
        raise ValueError("Package revision mismatch")
    return package, match[1]


def execute(request):
    if request["action"] == "rollback":
        if (not request.get("recovery") or request["recovery"] != recovery()
                or request["current"] != running()):
            raise ValueError("Rollback selection changed. Check again.")
        status("Restoring previous server")
        subprocess.run([sys.executable, str(INSTALLER / "install-server.py"), "--rollback"], check=True)
        restored = running()
        if not restored:
            raise ValueError("Could not verify restored server")
        status("Previous server restored", False, operation=request.get("operation"), completed=dict(
            previous=request["current"], version=restored, rollback=True))
        return
    if (request["action"] != "install" or not request["current"]
            or running() != request["current"] or (ROOT / "pending.json").exists()):
        raise ValueError("Server changed. Check again.")
    status("Downloading and verifying Collie Server")
    with tempfile.TemporaryDirectory(dir=WORK) as temp:
        package, expected = fetch(request, Path(temp))
        if running() != request["current"]:
            raise ValueError("Server changed during download")
        # Preserve the installer independently of the service and SSH lifetime.
        # An atomic link keeps recovery available even after an interrupted switch.
        dest = WORK / ("scripts-" + request["commit"])
        if dest.exists():
            for child in (package / "scripts").iterdir():
                if not child.is_file() or child.read_bytes() != (dest / child.name).read_bytes():
                    raise ValueError("Retained installer has changed")
        else:
            (package / "scripts").rename(dest)
        link = Path(temp) / "installer"
        link.symlink_to(dest)
        os.replace(link, INSTALLER)
        status("Installing and checking service health")
        subprocess.run([sys.executable, str(INSTALLER / "install-server.py"),
                        "--binary", str(package / "collie-server")], check=True)
        if running() != expected:
            raise ValueError("Could not verify running version")
        status("Verified Collie Server " + expected, False, operation=request.get("operation"), completed=dict(
            previous=request["current"], version=expected, rollback=False))


def start(request, source):
    if sys.version_info < (3, 10) or not (ROOT.is_dir() or selected_binary().is_file()):
        raise ValueError("Requires a managed Collie installation and Python 3.10+")
    WORK.mkdir(parents=True, exist_ok=True, mode=0o700)
    with (WORK / "lock").open("a") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        path = WORK / "worker.py"
        write(path, source.encode())
        status("Starting update")
        with (WORK / "last.log").open("wb") as log:
            subprocess.Popen([sys.executable, "-I", path, json.dumps(request)],
                             start_new_session=True, pass_fds=(lock.fileno(),),
                             stdin=subprocess.DEVNULL, stdout=log, stderr=log)


if __name__ == "__main__":
    os.umask(0o077)
    if len(sys.argv) == 2:
        try:
            execute(json.loads(sys.argv[1]))
        except Exception:
            status("Update failed. Check ~/.local/lib/collie/server/updates/last.log", False)
            raise
    else:
        request = json.loads(sys.stdin.readline())
        if request["action"] != "check":
            start(request, SOURCE)
        print(json.dumps(inspect()))
