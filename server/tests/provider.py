"""Compare native provider launches with the legacy CLI in a disposable home."""
from concurrent.futures import ThreadPoolExecutor
import json
import os
from pathlib import Path
import shutil
import sqlite3
import subprocess
import sys
import tempfile
from uuid import uuid4

native = Path(sys.argv[1]).resolve()
legacy = Path(__file__).resolve().parents[2] / "scripts/reference/host.py"


def exercise(home):
    tools = home / "Nico's tools"
    tools.mkdir()
    binary = tools / "collie-server"
    shutil.copy(native, binary)
    state = home / "state 🐕's"
    tickets = state / "launch-prompts"
    tickets.mkdir(parents=True)
    session, block = f"session:{uuid4()}", f"block:{uuid4()}"
    env = dict(PATH=str(tools), HOME=str(home), COLLIE_SERVER_STATE=str(state),
               REX_SESSION=session, REX_BLOCK=block, PYTHONDONTWRITEBYTECODE="1")
    for name in ("claude", "codex"):
        fake = tools / name
        fake.write_text(f"#!{sys.executable}\n" + """
import json, os, sqlite3, sys
from pathlib import Path
args = sys.argv[1:]
if "--settings" in args:
    args[1] = json.loads(args[1])
state = Path(os.environ["COLLIE_SERVER_STATE"])
with sqlite3.connect(state / "attention.sqlite3") as db:
    pending = db.execute("SELECT * FROM review_launches").fetchall()
print(json.dumps(dict(args=args, pending=pending, title=os.getenv("COLLIE_SERVER_TITLE"),
    stamp=os.getenv("COLLIE_SERVER_LAUNCH"), review=os.getenv("COLLIE_SERVER_REVIEW"))))
sys.exit(17)
""")
        fake.chmod(0o700)
    subprocess.run([binary, "dismissals"], env=env, capture_output=True, check=True)
    db = sqlite3.connect(state / "attention.sqlite3")

    def run(args, rust, code):
        program = [binary] if rust else [sys.executable, legacy]
        settings = env if rust else dict(env, COLLIE_PRIVATE_NATIVE_EXE=str(binary))
        result = subprocess.run([*program, *args], env=settings, cwd=home, text=True, timeout=10,
                                capture_output=True)
        assert result.returncode == code, result
        return json.loads(result.stdout)

    for provider, config in [("claude", "claude-settings"), ("codex", "codex-hooks")]:
        expected = run([config], False, 0)
        actual = run([config], True, 0)
        assert expected == actual, (expected, actual)
        for depth in (None, "quick", "detailed", "feedback", "walkthrough"):
            ticket = uuid4().hex
            path = tickets / ticket
            args = ["launch-interactive", provider, "--title=A test", "--state", state,
                    "--prompt-ticket", ticket]
            if depth:
                args.extend(["--review", "Team/Repo#42", "--review-depth", depth])
            results = []
            for rust in (False, True):
                path.write_text("Check 'this'\n $(echo shell)  🐕")
                result = run(args, rust, 17)
                assert not path.exists()
                assert result["pending"] == ([["team/repo#42", provider, session, block]] if depth else [])
                assert not db.execute("SELECT 1 FROM review_launches").fetchall()
                results.append(result)
            assert results[0] == results[1], results

    def claim():
        return subprocess.run([binary, *args], env=env, cwd=home, capture_output=True, timeout=10)

    path.write_text("Claim once")
    with ThreadPoolExecutor(max_workers=4) as pool:
        results = [task.result() for task in [pool.submit(claim) for _ in range(4)]]
    assert sorted(r.returncode for r in results) == [1, 1, 1, 17], results
    assert all(b"already used" in r.stderr for r in results if r.returncode != 17)
    for invalid in ("expired", "link", "oversize"):
        if invalid == "link":
            path.symlink_to(binary)
        else:
            path.write_text("x" * (8193 if invalid == "oversize" else 10))
            if invalid == "expired":
                os.utime(path, (1, 1))
        result = claim()
        assert result.returncode == 1 and not result.stdout and not list(tickets.iterdir()), result
    assert not db.execute("SELECT 1 FROM review_launches").fetchall()


with tempfile.TemporaryDirectory() as temp:
    # The server reports its own resolved path. On macOS /tmp is a symlink.
    exercise(Path(temp).resolve())
