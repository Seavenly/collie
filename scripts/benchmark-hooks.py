"""Time each Codex invocation with a new process and a disposable workspace."""
import argparse
import json
from math import ceil
import os
from pathlib import Path
import shlex
import shutil
import sqlite3
from statistics import median
import subprocess
import sys
import tempfile
from time import perf_counter
from uuid import uuid4

HOST = Path(__file__).with_name("hq-host.py").resolve()


def run(root, program, trials):
    state = root / uuid4().hex
    session = str(uuid4())
    env = dict(HOME=str(root), COLLIE_HQ_STATE=str(state), PATH=os.defpath, PYTHONDONTWRITEBYTECODE="1",
               REX_SESSION=f"session:{uuid4()}", REX_BLOCK=f"block:{uuid4()}")

    def emit(event, turn, **fields):
        payload = json.dumps(dict(hook_event_name=event, session_id=session, cwd=str(root),
                                  turn_id=str(turn), **fields)).encode()
        start = perf_counter()
        output = subprocess.check_output([*program, "codex-hook"], env=env, input=payload, timeout=10)
        elapsed = 1000 * (perf_counter() - start)
        assert json.loads(output) == {}
        if turn > 0:
            samples.setdefault(event, []).append(elapsed)

    samples = {}
    emit("SessionStart", 0, source="startup")
    for i in range(trials + 1):
        emit("UserPromptSubmit", i, prompt="Please check the build.")
        tool = dict(tool_name="Bash", tool_input={"command": "check"})
        emit("PermissionRequest", i, **tool)
        emit("PostToolUse", i, **tool)
        emit("Stop", i, last_assistant_message="The build passed.\n\nShould I run the integration checks?")
    with sqlite3.connect(state / "attention.sqlite3") as db:
        assert db.execute("SELECT revision, phase FROM agent_activity").fetchone() == (2*(trials+1), "done")
        assert db.execute("SELECT kind FROM questions WHERE resolved IS NULL").fetchall() == [("reply",)]
        assert db.execute("SELECT count(*) FROM questions WHERE kind='approval'").fetchone()[0] == trials+1
    for event, values in samples.items():
        p95 = sorted(values)[ceil(.95 * len(values)) - 1]
        print(f"{event:20} median {median(values):6.2f} ms  p95 {p95:6.2f} ms")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("server", type=Path)
    parser.add_argument("--trials", type=int, default=20)
    args = parser.parse_args()
    if args.trials < 1:
        parser.error("Use at least one trial.")
    for name, command in (("Python HQ", [sys.executable, HOST]), ("Collie Server", [args.server.resolve()])):
        print(name)
        with tempfile.TemporaryDirectory() as tmp:
            run(Path(tmp), command, args.trials)
    print("Installed hook with explicit Python interpreter")
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        release = root / ".local/lib/collie-server/releases/test"
        release.mkdir(parents=True)
        entry = root / ".local/bin/collie-hq"
        entry.parent.mkdir()
        current = release.parent.parent / "current"
        current.symlink_to(release)
        entry.symlink_to(current / "collie-hq")
        shutil.copy(args.server, release / "collie-server")
        worker = release / "collie-hq"
        worker.write_bytes(f"#!{sys.executable}\n".encode() + HOST.read_bytes().split(b"\n", 1)[1])
        worker.chmod(0o700)
        for source in HOST.parent.glob("hq_*.py"):
            shutil.copy(source, release)
        run(root, [sys.executable, entry], args.trials)
        print("Newly launched agent")
        settings = json.loads(subprocess.check_output(
            [sys.executable, entry, "codex-hooks"],
            env=dict(HOME=str(root), PATH=os.defpath, PYTHONDONTWRITEBYTECODE="1")))
        command = shlex.split(settings["hooks"]["SessionStart"][0]["hooks"][0]["command"])
        assert command[-1] == "codex-hook"
        run(root, command[:-1], args.trials)
