#!/usr/bin/env python3
"""Prove packaged Rex and SSH routes use private forwards and recover from a dropped link."""
import getpass
import json
import os
from concurrent.futures import ThreadPoolExecutor
from contextlib import ExitStack
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
import plistlib
import select
import shutil
import signal
import socket
import socketserver
import subprocess
import sys
import tempfile
import threading
import time
import fixture_login

QUESTION = "ace0" * 8
LATER_QUESTION = "bdec" * 8
REPORT = "47a0" * 12
REPORT_PAGE = b"<!doctype html><title>Forwarded report</title><h1>COLLIE_SSH_REPORT_FIXTURE</h1>"


class Echo(BaseHTTPRequestHandler):
    def do_GET(self):
        if self.path == f"/reports/{REPORT}/index.html" and self.server.attention["reports"]:
            self.reply(200, REPORT_PAGE, "text/html")
            return
        if self.path.partition("?")[0] == "/v1/attention":
            if self.headers.get("Authorization") != "Bearer " + "a" * 64:
                self.send_error(404 if self.server.android else 401)
                return
            if (gate := self.server.health_gate) is not None:
                phase = gate.read_text()
                if phase in ("once", "sustained"):
                    if phase == "once":
                        gate.write_text("sampled")
                    self.reply(503, b'{"message":"Fixture HQ attention is temporarily unavailable."}')
                    return
                if phase == "sampled":
                    gate.write_text("recovered")
            body = json.dumps(self.server.attention).encode()
        else:
            body = b"isolated-hq-forward"
        self.reply(200, body)

    def do_POST(self):
        if self.path == f"/v1/questions/{QUESTION}/resolve" and self.headers.get("Authorization") == "Bearer " + "a" * 64:
            if (gate := self.server.release_action) is not None:
                before = self.server.attention
                extra = dict(before["questions"][0], id=LATER_QUESTION, body="Arrived while an action was pending.")
                self.server.attention = dict(before, questions=[*before["questions"], extra])
                try:
                    deadline = time.monotonic() + 6
                    while not gate.is_file() and time.monotonic() < deadline:
                        time.sleep(.02)
                finally:
                    self.server.attention = before
            self.reply(409, b'{"message":"This specific question could not be resolved."}')
            return
        self.send_error(404)

    def reply(self, status, body, content_type="application/json"):
        self.send_response(status)
        self.send_header("Content-Type", content_type)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def log_message(self, *_):
        pass


def run(root, stack, binary, *, android=False, rust_server=None, openssh=False):
    rex = shutil.which("rex")
    if rex is None:
        raise RuntimeError("This proof requires Rex")
    socket = root / "rex.sock"
    config = root / "init.lua"
    config.touch()
    server = subprocess.Popen(
        [rex, "server", "run", "--listen", f"unix://{socket}", "--state-dir",
         str(root / "state"), "--config", str(config), "--restore=false"],
        stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
    )
    stack.callback(lambda: (server.terminate(), server.wait(timeout=10)))
    deadline = time.monotonic() + 6
    while not socket.is_socket():
        if time.monotonic() > deadline or server.poll() is not None:
            raise RuntimeError("Rex did not listen")
        time.sleep(.04)

    def sessions():
        return json.loads(subprocess.check_output(
            [rex, "--server", str(socket), "api", "call", "session.list"],
            text=True,
        ))["sessions"]

    layout = {"block": {"flavor": "com.superlogical.terminal.shell", "options": {
        "shell": "none", "command": ["/bin/sh", "-c", "echo BUNDLE_TERMINAL_READY; exec /bin/cat"],
    }}}
    if rust_server:
        # The isolation proof counts bytes delivered to the original PTY.
        layout["block"]["options"]["command"][-1] = (
            "stty raw -echo; echo BUNDLE_TERMINAL_READY; exec /bin/cat")
    if rust_server and not binary:
        # Keep the HTTP listener and raw echo PTY in one Rex process. The
        # app must discover the listener on this exact terminal before forwarding.
        preview = root / "preview.py"
        preview.write_text("""import http.server, os, pathlib, sys, threading, time, tty

class Download(http.server.BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_GET(self):
        self.send_response(200)
        self.end_headers()
        try:
            for _ in range(1024):
                self.wfile.write(os.urandom(16384))
                time.sleep(.01)
        except ConnectionError:
            pass

server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Download)
pathlib.Path(sys.argv[1]).write_text(str(server.server_port))
threading.Thread(target=server.serve_forever, daemon=True).start()
tty.setraw(0)
print("BUNDLE_TERMINAL_READY", flush=True)
while data := os.read(0, 4096):
    os.write(1, data)
""")
        layout["block"]["options"]["command"] = [
            sys.executable, "-I", str(preview), str(root / "preview.port")]
    ssh_panes = os.getenv("COLLIE_TEST_SSH_PANES") == "1"
    if ssh_panes:
        peer = {"block": {"flavor": "com.superlogical.terminal.shell", "label": "Peer shell", "options": {
            "shell": "none", "command": ["/bin/sh", "-c",
                                       "echo BUNDLE_TERMINAL_READY_PEER; stty raw -echo; exec /bin/cat"],
        }}}
        layout = {"split": {"direction": "horizontal", "ratio": .58, "before": layout, "after": peer}}
    created = json.loads(subprocess.check_output(
        [rex, "--server", str(socket), "api", "call", "session.create", "-"],
        input=json.dumps({"label": "Stable Rex terminal", "initial_windows": [{"layout": layout}]}),
        text=True,
    ))
    before = sessions()
    if rust_server:
        # Exercise the same application worker through real SSH forwards.
        # Keep Collie Server completely isolated from the user's host.
        import selectors
        state = root / "rust-state"
        notes = state / "notes"
        (notes / "briefs").mkdir(parents=True)
        (notes / "wiki").mkdir()
        (notes / "wiki/inbox.md").write_text("")
        env = dict(HOME=str(root), PATH="/usr/bin:/bin", COLLIE_HQ_STATE=str(state), COLLIE_NOTES_DIR=str(notes),
                   REX_SESSION=created["session_id"], REX_BLOCK=created["initial_windows"][0]["block_ids"][0])
        subprocess.run([sys.executable, "scripts/hq-host.py", "ask", "Check desktop SSH?"], env=env,
                       check=True, stdout=subprocess.DEVNULL)
        service = subprocess.Popen([rust_server, "serve", "--port", "0"],
                                   stdout=subprocess.PIPE, text=True, env=env)
        stack.callback(lambda: (service.terminate(), service.wait(timeout=10)))
        with selectors.DefaultSelector() as selector:
            selector.register(service.stdout, selectors.EVENT_READ)
            assert selector.select(15), "Collie Server did not start"
        line = service.stdout.readline().strip()
        assert line.startswith("Collie Server listening on 127.0.0.1:"), line
        token = root / "fixture token"
        token.write_text((state / "token").read_text().strip())
        port = int(line.rsplit(":", 1)[1])
        if openssh:
            prove_ssh_bundle(root, stack, binary, socket, token, port, None)
        elif binary:
            prove_pinned_bundle(root, stack, binary, socket, token, port)
        else:
            prove_android_preflight(root, stack, socket, token, port, state, rust_server)
        assert sessions() == before, "SSH added an extra Rex session"
        return
    endpoint = stack.enter_context(ThreadingHTTPServer(("127.0.0.1", 0), Echo))
    endpoint.health_gate = None
    endpoint.android = android
    endpoint.release_action = root / "release-hq-action" if os.getenv("COLLIE_TEST_HQ_ACTION_CONCURRENCY") else None
    endpoint.attention = {"questions": [{
        "id": QUESTION, "session": created["session_id"],
        "block": created["initial_windows"][0]["block_ids"][0],
        "body": "Check the terminal before continuing?", "kind": "question",
    }], "waits": [], "reports": [], "agents": [{
        "id": "cafe" * 8, "provider": "claude", "title": "Bundled Claude",
        "session": created["session_id"], "block": created["initial_windows"][0]["block_ids"][0],
        "cwd": str(root), "archived_at": None, "starting": False, "phase": "working",
    }], "review_links": [{"agent": "cafe" * 8, "key": "sample/fixture#7"}]}
    if os.environ.get("COLLIE_TEST_SSH_REPORT"):
        endpoint.attention["reports"] = [{
            "id": REPORT, "session": created["session_id"],
            "block": created["initial_windows"][0]["block_ids"][0],
            "modified": 1, "revision": "isolated-ssh-fixture",
        }]
    thread = threading.Thread(target=endpoint.serve_forever, daemon=True)
    thread.start()
    stack.callback(endpoint.shutdown)
    token = root / "fixture token"
    token.write_text("a" * 64)
    if android:
        prove_android_preflight(root, stack, socket, token, endpoint.server_port)
        assert sessions() == before, "Settings check created an extra Rex session"
        return
    if binary:
        proof = Path("artifacts/hq-read").resolve()
        endpoint.health_gate = root / "hq-read-gate"
        endpoint.health_gate.write_text("ready")
        env = dict(os.environ, COLLIE_SOCKET=str(socket),
                   COLLIE_HQ_URL=f"http://127.0.0.1:{endpoint.server_port}",
                   COLLIE_HQ_TOKEN_FILE=str(token), COLLIE_HQ_READ_PROOF=str(endpoint.health_gate),
                   XDG_CONFIG_HOME=str(root / "hq-read-config"), XDG_STATE_HOME=str(root / "hq-read-state"))
        if sys.platform == "darwin":
            env["HOME"] = str(root / "hq-read-home")
        subprocess.run([str(binary), "--proof", str(proof)], env=env, check=True, timeout=25)
        endpoint.health_gate = None
        if os.environ.get("COLLIE_TEST_HQ_READ_ONLY") == "1":
            return
    executable = root / "Collie client fixture"
    executable.write_text(f"#!{sys.executable}\n" + """import os
import time
from urllib.parse import urlsplit
from urllib.request import urlopen
url = os.environ["COLLIE_HQ_URL"]
assert urlsplit(url).hostname == "127.0.0.1"
with urlopen(url, timeout=5) as response:
    assert response.read() == b"isolated-hq-forward"
print(url)
time.sleep(.4)
""")
    executable.chmod(0o700)
    launcher = str(Path(__file__).with_name("run-with-rex.sh").resolve())
    env = {**os.environ, "COLLIE_SOCKET": str(socket), "COLLIE_HQ_PORT": str(endpoint.server_port),
           "COLLIE_LOCAL_HQ_PORT": "0", "COLLIE_CLIENT": rex, "COLLIE_BINARY": str(executable),
           "COLLIE_HQ_TOKEN_FILE": str(token)}

    def launch(_):
        return subprocess.check_output([launcher], env=env, text=True, timeout=25).strip()

    with ThreadPoolExecutor(max_workers=2) as pool:
        urls = list(pool.map(launch, range(2)))
    assert len(set(urls)) == 2 and all(url.startswith("http://127.0.0.1:") for url in urls)
    assert sessions() == before, "Launcher did not clean up its forwarding sessions"
    print("PASS two Collie launches use independent loopback HQ forwards and clean up their own Rex sessions")
    if binary:
        prove_bundle(root, binary, rex, socket, token, endpoint.server_port, sessions)
        deadline = time.monotonic() + 5
        while sessions() != before:
            if time.monotonic() > deadline:
                raise RuntimeError("Bundled Collie did not close its forward when the app exited")
            time.sleep(.05)
        if sys.platform.startswith("linux") and shutil.which("sshd") and shutil.which("ssh-keygen"):
            peer = created["initial_windows"][0]["block_ids"][1] if ssh_panes else None
            prove_ssh_bundle(root, stack, binary, socket, token, endpoint.server_port, peer)
            assert sessions() == before, "Direct SSH created extra Rex sessions"


def package_environment(root):
    env = {k: v for k, v in os.environ.items() if not k.startswith("COLLIE_")}
    if sys.platform != "darwin":
        # Exercise assembly and the native app's startup on Hermes. Apple
        # codesign and LaunchServices still require the MacBook.
        stubs = root / "package-tools"
        stubs.mkdir(exist_ok=True)
        for name, command in [("uname", "echo Darwin"), ("codesign", "exit 0")]:
            path = stubs / name
            path.write_text(f"#!/bin/sh\n{command}\n")
            path.chmod(0o700)
        env["PATH"] = f"{stubs}:{env['PATH']}"
    for key in list(env):
        if key.startswith(("RUNE_REX_", "RUNE_HQ_")):
            del env[key]
    env.update(HOME=str(root), XDG_CONFIG_HOME=str(root / "config"), XDG_STATE_HOME=str(root / "local"))
    env.pop("ZDOTDIR", None)
    fixture_login.keep_path(env, root / "login-profile")
    return env


def prove_bundle(root, binary, rex, socket, token, port, sessions):
    app = root / "Collie desktop fixture.app"
    package = Path(__file__).with_name("package-mac.sh").resolve()
    env = package_environment(root)

    command = [str(package), "--binary", str(binary), "--socket", str(socket),
               "--hq-token", str(token), "--rex-cli", rex, "--hq-port", str(port),
               "--output", str(app)]
    subprocess.run(command, env=env, check=True, timeout=30)
    contents = app / "Contents"
    with (contents / "Info.plist").open("rb") as metadata:
        plist = plistlib.load(metadata)
    assert plist["CFBundleExecutable"] == "collie"
    assert plist["CFBundleIconFile"] == "Collie"
    # Without them macOS refuses the recorder Collie starts instead of asking.
    assert plist["NSMicrophoneUsageDescription"] and plist["NSAudioCaptureUsageDescription"]
    icon =contents / "Resources/Collie.icns"
    assert icon.read_bytes() == (Path(__file__).parent.parent / "assets/Collie.icns").read_bytes()
    packaged = subprocess.check_output([contents / "MacOS/collie", "--version"],
                                       text=True, timeout=5).strip()
    assert packaged == f'collie {plist["CFBundleShortVersionString"]}'
    wrong = root / "stale Collie binary"
    wrong.write_text("#!/bin/sh\nprintf '%s\n' 'collie 0.0.0'\n")
    wrong.chmod(0o700)
    wrong_app = root / "Stale Collie should fail.app"
    rejected = subprocess.run([str(package), "--binary", wrong, "--demo", "--output", wrong_app],
                              env=env, capture_output=True, timeout=10)
    assert rejected.returncode and b"version does not match" in rejected.stderr
    assert not wrong_app.exists(), "Version mismatch left a half-built app"
    print("PASS the packaged binary agrees with its version and rejects an older build")
    settings = (contents / "Resources/collie.json").read_text()
    assert "a" * 64 not in settings, "App bundle contains the token itself"
    repeated = subprocess.run(command, env=env, timeout=30, capture_output=True)
    assert repeated.returncode != 0 and b"already exists" in repeated.stderr
    upgraded = root / "Collie desktop updated fixture.app"
    upgrade = [str(package), "--binary", str(binary), "--from-app", str(app), "--output", str(upgraded)]
    collision = subprocess.run([*upgrade, "--hq-port", str(port)], env=env, capture_output=True, timeout=10)
    assert collision.returncode and b"by itself" in collision.stderr and not upgraded.exists()
    corrupt = root / "Invalid Collie settings.app" / "Contents/Resources"
    corrupt.mkdir(parents=True)
    (corrupt / "collie.json").write_text('{"demo": 1, "socket": "/fixture/rex.sock"}')
    invalid = subprocess.run([str(package), "--binary", str(binary), "--from-app", str(corrupt.parent.parent),
                              "--output", str(upgraded)], env=env, capture_output=True, timeout=10)
    assert invalid.returncode and b"Could not read connection settings" in invalid.stderr and not upgraded.exists()
    subprocess.run(upgrade, env=env, check=True, timeout=30)
    assert (app / "Contents/Resources/collie.json").read_text() == settings
    contents = upgraded / "Contents"
    assert (contents / "Resources/collie.json").read_text() == settings
    shutil.rmtree(app)
    print("PASS a new version can reuse the existing app's Unix socket and HQ paths")
    shots = root / "shots"
    desktop_env = dict(env, COLLIE_BUNDLE_PROOF="1")
    if os.getenv("COLLIE_TEST_HQ_ACTION_CONCURRENCY"):
        desktop_env["COLLIE_HQ_ACTION_RELEASE"] = str(root / "release-hq-action")
    with subprocess.Popen([contents / "MacOS/collie", "--proof", shots],
                          env=desktop_env) as desktop:
        try:
            deadline = time.monotonic() + 10
            while not (shots / "hq-forward-ready").is_file():
                assert desktop.poll() is None and time.monotonic() < deadline, "Bundle did not start its first forward"
                time.sleep(.04)
            forwards = [item["session_id"] for item in sessions() if item["label"] == "Collie HQ connection"]
            assert len(forwards) == 1, "Bundle must have its own temporary Rex session"
            # Let the lifecycle pipe sit idle before the deliberate interruption.
            time.sleep(2.5)
            live = [item["session_id"] for item in sessions() if item["label"] == "Collie HQ connection"]
            assert live == forwards, "An idle lifecycle pipe replaced the healthy HQ forward"
            suspend = os.getenv("COLLIE_TEST_SUSPENDED_CLIENT") == "1"
            if suspend:
                desktop.send_signal(signal.SIGSTOP)
            try:
                subprocess.run([rex, "--server", str(socket), "session", "kill", forwards[0]],
                               check=True, stdout=subprocess.DEVNULL, timeout=5)
                if suspend:
                    time.sleep(3)
            finally:
                if suspend:
                    desktop.send_signal(signal.SIGCONT)
            assert desktop.wait(timeout=20) == 0, "Bundle did not recover the interrupted HQ connection"
            if suspend:
                print("PASS the app restores HQ and keeps its terminal and PR inspector after resuming")
        finally:
            if desktop.poll() is None:
                desktop.terminate()
                desktop.wait(timeout=5)
    shutil.rmtree(upgraded)


class SshRelay(socketserver.ThreadingTCPServer):
    daemon_threads = True

    def __init__(self, sshd_port):
        super().__init__(("127.0.0.1", 0), RelayHandler)
        self.sshd_port = sshd_port
        self.active = set()
        self.lock = threading.Lock()

    def cut_connections(self):
        with self.lock:
            for connection in self.active:
                try:
                    connection.shutdown(socket.SHUT_RDWR)
                except OSError:
                    pass


class RelayHandler(socketserver.BaseRequestHandler):
    def handle(self):
        with socket.create_connection(("127.0.0.1", self.server.sshd_port), timeout=3) as upstream:
            peers = {self.request: upstream, upstream: self.request}
            with self.server.lock:
                self.server.active.update(peers)
            try:
                while True:
                    for source in select.select(list(peers), [], [], .4)[0]:
                        data = source.recv(65536)
                        if not data:
                            return
                        peers[source].sendall(data)
            except OSError:
                pass
            finally:
                with self.server.lock:
                    self.server.active.difference_update(peers)


def ssh_fixture(root, stack):
    identity = root / "ssh-fixture"
    identity.mkdir(mode=0o700)
    for name in ("client", "host"):
        subprocess.run(["ssh-keygen", "-q", "-N", "", "-t", "ed25519", "-f", identity / name], check=True)
    (identity / "authorized").write_text((identity / "client.pub").read_text())
    with socket.socket() as reservation:
        reservation.bind(("127.0.0.1", 0))
        port = reservation.getsockname()[1]
    config = identity / "sshd.conf"
    config.write_text(f"""Port {port}
ListenAddress 127.0.0.1
HostKey {identity / 'host'}
AuthorizedKeysFile {identity / 'authorized'}
PidFile {identity / 'sshd.pid'}
PasswordAuthentication no
KbdInteractiveAuthentication no
StrictModes no
UsePAM no
AllowUsers {getpass.getuser()}
AllowTcpForwarding yes
AllowStreamLocalForwarding yes
LogLevel ERROR
""")
    log = identity / "sshd.log"
    with log.open("w") as output:
        daemon = subprocess.Popen([shutil.which("sshd"), "-D", "-e", "-f", config],
                                  stdout=subprocess.DEVNULL, stderr=output)
    stack.callback(lambda: (daemon.terminate(), daemon.wait(timeout=8)))
    deadline = time.monotonic() + 5
    while True:
        try:
            with socket.create_connection(("127.0.0.1", port), timeout=.2):
                break
        except OSError:
            assert daemon.poll() is None and time.monotonic() < deadline, log.read_text()
            time.sleep(.04)
    return identity, port


def prove_android_preflight(root, stack, rex_socket, token, hq_port, rust_state=None, rust_server=None):
    identity, port = ssh_fixture(root, stack)

    def fingerprint(name):
        return subprocess.check_output(["ssh-keygen", "-lf", identity / name], text=True).split()[1]

    # Isolate the remote home. Never let a test read the account's actual HQ token.
    credential = identity / ".local/state/collie-hq/token"
    credential.parent.mkdir(parents=True)
    credential.write_text(token.read_text() + "\n")
    gate = identity / "read-hq"
    gate.write_text("""#!/bin/sh
[ "$SSH_ORIGINAL_COMMAND" = 'cat "$HOME/.local/state/collie-hq/token"' ] || exit 1
HOME=$(dirname "$0")
cat "$HOME/.local/state/collie-hq/token"
""")
    gate.chmod(0o700)
    (identity / "authorized").write_text(f'command="{gate}" ' + (identity / "client.pub").read_text())
    profile = identity / "profile.json"
    profile.write_text(json.dumps(dict(
        host="127.0.0.1", user=getpass.getuser(), port=port, socket=str(rex_socket),
        fingerprint=fingerprint("host.pub"), hq=dict(port=hq_port, token=token.read_text()),
    )))
    env = dict(os.environ, COLLIE_PHONE_PROFILE=str(profile), COLLIE_TEST_HQ_CREDENTIAL=str(credential),
               COLLIE_SSH_PROOF_KEY=str(identity / "client"),
               COLLIE_SSH_PROOF_WRONG_PIN=fingerprint("client.pub"))
    if sys.platform.startswith("linux"):
        config = identity / "desktop"
        keys = config / "collie/ssh"
        keys.mkdir(parents=True)
        shutil.copy(identity / "client", keys / "device_ed25519")
        desktop = dict(env, XDG_CONFIG_HOME=str(config), XDG_STATE_HOME=str(identity / "state"),
                       COLLIE_FIXTURE_ROOT=str(config))
        desktop.pop("COLLIE_LIVE_SERVER_FIXTURE", None)
        if rust_state:
            desktop["COLLIE_LIVE_SERVER_FIXTURE"] = str(rust_state)
        desktop.pop("COLLIE_DEMO", None)
        desktop.pop("RUNE_REX_DEMO", None)
        subprocess.run(["cargo", "test", "--locked", "--lib",
                        "servers::desktop::tests::pinned_profile_survives_restart",
                        "--", "--ignored", "--exact"], env=desktop, check=True)
    if rust_server:
        recovery = dict(env, COLLIE_LIVE_SERVER_FIXTURE=str(rust_state),
                        COLLIE_PREVIEW_PORT=(root / "preview.port").read_text(),
                        COLLIE_TEST_SERVER=str(rust_server))
        subprocess.run(["cargo", "test", "--locked", "--lib",
                        "ssh::recovery::independent_transport_recovery",
                        "--", "--ignored", "--exact", "--nocapture"], env=recovery,
                       check=True, timeout=120)
    subprocess.run(["cargo", "test", "--locked", "--lib", "--features", "android-client",
                    "ssh::tests::settings_preflight_checks_pin_socket_and_hq_before_accepting_a_profile",
                    "--", "--ignored", "--exact"], env=env, check=True)


def source_launcher(root, binary, env):
    # Exercise the real argument and environment handling using the binary
    # already built for this test. Never bootstrap a second toolchain.
    scripts = root / "source/scripts"
    scripts.mkdir(parents=True)
    launcher = scripts / "run-mac.sh"
    shutil.copy(Path(__file__).with_name("run-mac.sh"), launcher)
    for stub in ("bootstrap.sh", "rustup"):
        tool = scripts / stub
        tool.write_text("#!/bin/sh\nexit 0\n")
        tool.chmod(0o700)
    target = root / "build target"
    (target / "debug").mkdir(parents=True)
    (target / "debug/collie").symlink_to(binary.resolve())
    return launcher, dict(env, PATH=f"{scripts}:{env['PATH']}", CARGO_TARGET_DIR=str(target),
                          RUNE_REX_DEMO="1", COLLIE_SOCKET="/missing", RUNE_REX_SOCKET="/missing",
                          RUNE_HQ_URL="http://127.0.0.1:1", RUNE_REX_HQ_URL="http://127.0.0.1:1")


def prove_pinned_bundle(root, stack, binary, rex_socket, token, hq_port):
    identity, port = ssh_fixture(root, stack)
    relay = stack.enter_context(SshRelay(port))
    threading.Thread(target=relay.serve_forever, daemon=True).start()
    stack.callback(relay.shutdown)
    env = package_environment(root)
    config = root / ("Library/Application Support/Collie" if sys.platform == "darwin" else "config/collie")
    keys = config / "ssh"
    keys.mkdir(parents=True)
    shutil.copy(identity / "client", keys / "device_ed25519")
    package = Path(__file__).with_name("package-mac.sh").resolve()
    setup = root / "public setup.txt"
    app = root / "Pinned SSH.app"
    updated = root / "Upgraded SSH.app"
    command = [package, "--binary", binary, "--collie-ssh", setup, "--output", app]
    options = ["--hq-token", token, "--hq-port", str(hq_port)]

    def fingerprint(name):
        return subprocess.check_output(["ssh-keygen", "-lf", identity / name], text=True).split()[1]

    profile = dict(name="Server", host="127.0.0.1", user=getpass.getuser(), port=relay.server_address[1],
                   socket=str(rex_socket), fingerprint=fingerprint("host.pub"))
    code = "collie-v1:" + json.dumps(profile)
    private = "collie-v1:" + json.dumps(dict(profile, hq_port=hq_port, hq_token=token.read_text()))
    launcher, source_env = source_launcher(root, binary, env)
    source = [launcher, "--collie-ssh", setup]
    setup.write_text(private)
    rejected = subprocess.run([*source, "--", "--check-connection"], env=source_env,
                              capture_output=True, timeout=10)
    assert rejected.returncode and b"--include-hq" in rejected.stderr
    assert token.read_bytes() not in rejected.stderr + rejected.stdout
    failure = subprocess.run(command, env=env, capture_output=True, timeout=20)
    assert failure.returncode and b"--include-hq" in failure.stderr and not app.exists()
    assert token.read_bytes() not in failure.stderr + failure.stdout
    setup.write_text(code)
    check = subprocess.check_output([*source, "--", "--check-connection"], env=source_env, timeout=15)
    assert b"Rex connected" in check and b"Terminal only" in check
    for conflict in ("--ssh", "--remote-socket", "--local"):
        mixed = subprocess.run([*source, conflict, "fixture"], env=source_env, capture_output=True, timeout=10)
        assert mixed.returncode
    check = subprocess.check_output([*source, *options, "--", "--check-connection"], env=source_env, timeout=15)
    assert b"Rex connected" in check and b"HQ connected" in check
    late_token = root / "restored token"
    prove_pinned_reconnect([*source, "--hq-token", late_token, "--hq-port", str(hq_port), "--"],
                           root / "proof-source", source_env, relay, restore=(token, late_token))
    print("PASS source launcher, pinned connection, terminal only, token and recovery")
    mixed = subprocess.run([*command, "--ssh", "fixture"], env=env, capture_output=True, timeout=10)
    assert mixed.returncode and not app.exists()
    subprocess.run(command, env=env, check=True, timeout=30)
    executable = app / "Contents/MacOS/collie"
    check = subprocess.check_output([executable, "--check-connection"], env=env, timeout=15)
    assert b"Rex connected" in check and b"Terminal only" in check
    shutil.rmtree(app)
    setup.write_text("collie-v1:" + json.dumps(dict(profile, fingerprint=fingerprint("client.pub"))))
    subprocess.run(command, env=env, check=True, timeout=30)
    failure = subprocess.run([executable, "--check-connection"], env=env, capture_output=True, timeout=15)
    assert failure.returncode > 0 and b"fingerprint differs" in failure.stderr
    assert b"Rex connected" not in failure.stdout
    shutil.rmtree(app)
    setup.write_text(code)
    subprocess.run([*command, *options], env=env, check=True, timeout=30)
    setup.unlink()
    subprocess.run([package, "--binary", binary, "--from-app", app, "--output", updated],
                   env=env, check=True, timeout=30)
    settings = Path("Contents/Resources/collie.json")
    assert (updated / settings).read_bytes() == (app / settings).read_bytes()
    assert token.read_bytes() not in (updated / settings).read_bytes()
    assert json.loads((updated / settings).read_text())["hq"]["token"] == str(token)
    shutil.rmtree(app)
    executable = updated / "Contents/MacOS/collie"
    check = subprocess.check_output([executable, "--check-connection"], env=env, timeout=15)
    assert b"Rex connected" in check and b"HQ connected" in check
    proof = root / "proof-pinned"
    # The launched app must use the same pinned pair as --check-connection,
    # even when run from a shell with an old local socket and server forward.
    stale = dict(env, COLLIE_SOCKET="/missing/old-rex.sock", RUNE_HQ_URL="http://127.0.0.1:1",
                 COLLIE_HQ_URL="http://127.0.0.1:1", COLLIE_HQ_TOKEN_FILE="/missing/old.token")
    prove_pinned_reconnect([executable], proof, stale, relay)
    # Exercise the running client's error path in a separate test bundle.
    # Old installations used rune-rex.json. A broken new file must never
    # activate that old destination or an unrelated shell connection.
    damaged = root / "Damaged.app"
    client = damaged / "Contents/MacOS/collie"
    client.parent.mkdir(parents=True)
    shutil.copy(executable, client)
    current = damaged / settings
    current.parent.mkdir()
    legacy = current.with_name("rune-rex.json")
    legacy.write_text(json.dumps(dict(demo=False, socket=str(rex_socket))))
    old = subprocess.check_output([client, "--check-connection"], env=env, timeout=15)
    assert b"Rex connected" in old
    inherited = dict(env, COLLIE_SOCKET=str(rex_socket), COLLIE_HQ_TOKEN_FILE=str(token),
                     COLLIE_HQ_URL=f"http://127.0.0.1:{hq_port}", COLLIE_BUNDLE_SSH_PROOF="invalid-settings")
    for case in ("malformed", "empty", "unreadable", "dangling", "missing"):
        if case == "malformed":
            current.write_text(json.dumps(dict(demo=False, collie_ssh="broken")))
        elif case == "empty":
            current.write_text(json.dumps(dict(demo=False)))
        elif case == "unreadable":
            current.unlink()
            current.mkdir()
        elif case == "dangling":
            current.rmdir()
            current.symlink_to("missing.json")
            rejected = subprocess.run([package, "--binary", binary, "--from-app", damaged, "--output", app],
                                      env=env, capture_output=True, timeout=30)
            assert rejected.returncode and b"Could not read connection settings" in rejected.stderr
            assert not app.exists()
        else:
            current.unlink()
            legacy.unlink()
        subprocess.run([client, "--proof", root / f"proof-{case}"], env=inherited, check=True, timeout=12)
    print("PASS invalid app settings keep inherited and older connections closed through retry")
    print("PASS pinned bundle, private setup rejection, host trust, upgrade, two SSH transports and recovery")
    if output := os.environ.get("COLLIE_PINNED_PROOF_DIR"):
        Path(output).mkdir(parents=True, exist_ok=True)
        shutil.copy(proof / "connection-details.png", output)


def prove_pinned_reconnect(command, proof, env, relay, restore=None):
    mode = "restore-token" if restore else "restart"
    process = subprocess.Popen([*command, "--proof", proof],
                               env=dict(env, COLLIE_BUNDLE_SSH_PROOF=mode))
    try:
        deadline = time.monotonic() + 15
        if restore:
            while not (proof / "terminal-ready").exists():
                assert process.poll() is None and time.monotonic() < deadline, "Missing token blocked Rex"
                time.sleep(.04)
            shutil.copyfile(*restore)
            (proof / "token-ready").touch()
        while not (proof / "ssh-ready").exists():
            assert process.poll() is None and time.monotonic() < deadline, "Embedded SSH did not start"
            time.sleep(.04)
        assert (proof / "ssh-ready").read_text() == "embedded"
        with relay.lock:
            assert len(relay.active) == 4, "Expected independent Rex and Collie SSH connections"
        relay.cut_connections()
        assert process.wait(timeout=22) == 0
    finally:
        if process.poll() is None:
            process.terminate()
            process.wait(timeout=5)


def prove_ssh_bundle(root, stack, binary, rex_socket, token, hq_port, peer):
    identity, port = ssh_fixture(root, stack)
    relay = stack.enter_context(SshRelay(port))
    threading.Thread(target=relay.serve_forever, daemon=True).start()
    stack.callback(relay.shutdown)
    proxy_port = relay.server_address[1]
    public_key = " ".join((identity / "host.pub").read_text().split()[:2])
    (identity / "known_hosts").write_text(f"[127.0.0.1]:{proxy_port} {public_key}\n")
    (identity / "unknown_hosts").touch()
    env = package_environment(root)
    package = Path(__file__).with_name("package-mac.sh").resolve()

    def run_mode(mode):
        known = identity / ("unknown_hosts" if mode == "untrusted" else "known_hosts")
        profile = identity / f"OpenSSH {mode}"
        profile.write_text(f"""Host fixture
  HostName 127.0.0.1
  Port {proxy_port}
  User {getpass.getuser()}
  IdentityFile {identity / 'client'}
  IdentitiesOnly yes
  UserKnownHostsFile {known}
  GlobalKnownHostsFile /dev/null
""")
        app = root / f"Collie direct SSH {mode}.app"
        options = ["--hq-token", str(token), "--hq-port", str(hq_port)] if mode == "restart" else []
        subprocess.run([str(package), "--binary", binary, "--ssh", "fixture", "--remote-socket", rex_socket,
                        "--ssh-config", profile, *options, "--output", app], env=env, check=True, timeout=30)
        settings = json.loads((app / "Contents/Resources/collie.json").read_text())
        assert "socket" not in settings and settings["ssh"]["host"] == "fixture"
        assert "client" not in settings.get("hq", {}), "Direct SSH should need no Rex CLI on the Mac"
        if mode == "restart":
            updated = root / "Collie direct SSH updated.app"
            subprocess.run([str(package), "--binary", binary, "--from-app", app, "--output", updated],
                           env=env, check=True, timeout=30)
            assert json.loads((updated / "Contents/Resources/collie.json").read_text()) == settings
            shutil.rmtree(app)
            app = updated
            print("PASS upgrading a direct SSH app preserves the verified SSH config and HQ token path")
        proof = root / f"proof-{mode}"
        desktop_env = dict(env, COLLIE_BUNDLE_SSH_PROOF=mode)
        if peer:
            desktop_env["COLLIE_BUNDLE_SSH_EXPECT_SPLIT"] = peer
        if mode == "restart" and os.environ.get("COLLIE_TEST_SSH_REPORT"):
            desktop_env["COLLIE_BUNDLE_SSH_REPORT"] = REPORT
        if mode == "restart" and peer:
            desktop_env["COLLIE_BUNDLE_SSH_PEER"] = peer
        desktop = subprocess.Popen([app / "Contents/MacOS/collie", "--proof", proof],
                                   env=desktop_env)
        try:
            if mode == "restart":
                deadline = time.monotonic() + 11
                while not (proof / "ssh-ready").is_file():
                    status = desktop.poll()
                    assert status is None, f"Bundled SSH proof exited with status {status} before its ready marker"
                    assert time.monotonic() < deadline, "Bundled SSH proof timed out waiting for its ready marker"
                    time.sleep(.04)
                assert len(relay.active) >= 2, "Rex traffic did not reach the SSH fixture"
                time.sleep(2.5)
                assert len(relay.active) >= 2, "An idle lifecycle pipe closed the healthy SSH forward"
                if os.getenv("COLLIE_TEST_SUSPENDED_CLIENT") == "1":
                    desktop.send_signal(signal.SIGSTOP)
                    try:
                        relay.cut_connections()
                        time.sleep(1.5)
                    finally:
                        desktop.send_signal(signal.SIGCONT)
                else:
                    relay.cut_connections()
            assert desktop.wait(timeout=21) == 0, f"Bundled SSH proof failed in {mode}"
            marker = proof / "ssh-ready"
            if marker.is_file():
                assert not Path(marker.read_text()).parent.exists(), "App kept its private SSH socket directory after exit"
            for name, destination in (
                ("connection-details.png", f"connection-{mode}.png"),
                ("split-before-ssh-drop.png", "split-before-ssh-drop.png"),
                ("split-after-ssh-reconnect.png", "split-after-ssh-reconnect.png"),
            ):
                screenshot = proof / name
                if screenshot.is_file():
                    artifacts = Path(os.environ.get("COLLIE_SSH_PROOF_DIR", "artifacts/bundle-ssh"))
                    artifacts.mkdir(parents=True, exist_ok=True)
                    shutil.copyfile(screenshot, artifacts / destination)
        finally:
            if desktop.poll() is None:
                desktop.terminate()
                desktop.wait(timeout=5)
        shutil.rmtree(app)

    for mode in ("restart", "terminal-only", "untrusted"):
        run_mode(mode)


if __name__ == "__main__":
    with ExitStack() as stack:
        directory = Path(stack.enter_context(tempfile.TemporaryDirectory(prefix="collie-launch-proof-")))
        android = sys.argv[1:] == ["--android-preflight"]
        rust = Path(sys.argv[2]).resolve() if sys.argv[1:2] == ["--server-preflight"] else None
        binary = Path(sys.argv[1]).resolve() if len(sys.argv) > 1 and not android and not rust else None
        openssh = sys.argv[1:2] == ["--openssh-bundle"]
        if openssh or sys.argv[1:2] == ["--pinned-bundle"]:
            rust, binary = map(Path, sys.argv[2:4])
        run(directory, stack, binary, android=android, rust_server=rust, openssh=openssh)
