"""Start a real service and hold one fake Rex launch across concurrent requests."""
from concurrent.futures import ThreadPoolExecutor
from contextlib import contextmanager
from datetime import date
import hashlib
import json
import os
from pathlib import Path
import shutil
import sqlite3
import subprocess
import sys
import time
from urllib.error import HTTPError
from urllib.request import Request, urlopen
from uuid import uuid4

server = Path(sys.argv[1]).resolve()
root = Path(os.environ["COLLIE_SERVER_STATE"])
assert root == Path.home() and not any(root.iterdir()), "Run through cargo test with an empty temporary home"
day = date.today().isoformat()
notes = root / "notes"
scope = hashlib.sha256(os.fsencode(notes)).hexdigest()
session = "session:" + str(uuid4())
block = "block:" + str(uuid4())
bin_dir = root / "bin"
bin_dir.mkdir()
(bin_dir / "codex").symlink_to(shutil.which("false"))  # /usr/bin/false on macOS
rex = bin_dir / "rex"
rex.write_text(f"#!{sys.executable}\n" + """
import json, os, sys, time
from pathlib import Path
root = Path.home()
session, block = os.environ["TEST_SESSION"], os.environ["TEST_BLOCK"]
method = sys.argv[-2]
request = json.load(sys.stdin)
if method in ("session.create","session.new_window"):
    with (root / "calls").open("a") as f:
        print(method, file=f)
    if (root / "fail").exists():
        sys.exit(1)
    window = request["initial_windows"][0] if method == "session.create" else request
    (root / "label").write_text(window["window_label"])
    command = window["layout"]["block"]["options"]["command"]
    assert "launch-interactive" in command and not any("standup brief" in arg for arg in command)
    ticket = next(arg.split("=")[1] for arg in command if arg.startswith("--prompt-ticket="))
    file = root / "launch-prompts" / ticket
    assert file.stat().st_mode & 0o777 == 0o600
    (root / "captured").write_text(file.read_text())
    file.unlink()
    limit = time.monotonic()+3
    while not (root / "release").exists() and time.monotonic()<limit:
        time.sleep(.01)
    window = {"block_ids":[block]}
    print(json.dumps({"session_id":session,"initial_windows":[window]} if method=="session.create" else window))
elif method=="session.list":
    print(json.dumps({"sessions":[{"session_id":session,"label":"Default"}]}))
elif method=="session.list_blocks":
    print(json.dumps({"blocks":[] if (root/"closed").exists() else [{"block_id":block}]}))
elif method=="com.superlogical.terminal.process":
    print("{}")
else:
    raise RuntimeError(method)
""")
rex.chmod(0o700)
env = dict(os.environ, PATH=str(bin_dir) + os.pathsep + os.environ["PATH"],
           TEST_SESSION=session, TEST_BLOCK=block)
config = root / ".config/collie/today.json"
config.parent.mkdir(parents=True)
config.write_text(json.dumps(dict(notes_root=str(notes), brief_provider="codex",
                                  brief_skill="SKILL.md", brief_automatic=False)))
notes.mkdir()
(notes / "SKILL.md").touch()
(notes / "wiki/sources").mkdir(parents=True)
(notes / "raw").mkdir()
for name in ("new", "older", "cited", "expired"):
    (notes / f"raw/{name}.md").touch()
os.utime(notes / "raw/older.md", (time.time() - 1800,) * 2)
os.utime(notes / "raw/expired.md", (time.time() - 32*86400,) * 2)
(notes / "wiki/sources/read.md").write_text("x" * 65544 + "raw/cited.md")


@contextmanager
def running():
    child = subprocess.Popen([server, "serve", "--port", "0"], env=env,
                             stdout=subprocess.PIPE, text=True)
    try:
        endpoint = "http://" + child.stdout.readline().strip().split()[-1]
        token = (root / "token").read_text().strip()

        def launch(body=scope, expected=200):
            request = Request(endpoint + "/v1/today/brief", json.dumps({"scope": body}).encode(),
                              {"Authorization": "Bearer " + token, "Content-Type": "application/json"})
            try:
                with urlopen(request, timeout=8) as result:
                    assert result.status == expected
                    return json.load(result)["target"]
            except HTTPError as error:
                assert error.code == expected, (error.code, error.read())
                return json.load(error)["message"]
        yield launch
    finally:
        child.terminate()
        child.wait(timeout=8)


def wait(check):
    end = time.monotonic() + 6
    while not check():
        assert time.monotonic() < end, "scheduler failed to converge"
        time.sleep(.03)


with running() as launch:
    db = sqlite3.connect(root / "attention.sqlite3")
    assert "refresh Today" in launch("wrong", 409)
    launch(expected=409)
    assert db.execute("SELECT count(*) FROM brief_runs").fetchone()[0] == 0
    (notes / "wiki/inbox.md").write_text("## Open\n")
    with ThreadPoolExecutor(max_workers=5) as pool:
        first = pool.submit(launch)
        wait((root / "captured").exists)
        try:
            assert list(pool.map(lambda _: launch(), range(4))) == [None] * 4
            assert db.execute("SELECT ingest FROM brief_runs").fetchall() == [(2,)]
            prompt = (root / "captured").read_text()
            assert prompt.index("raw/older.md") < prompt.index("raw/new.md")
            assert "raw/cited.md" not in prompt and "raw/expired.md" not in prompt
        finally:
            (root / "release").touch()
        assert first.result() == {"session": session, "block": block}
    assert launch() == first.result()
    assert (root / "calls").read_text().splitlines() == ["session.create"]
    today = date.today()
    assert (root / "label").read_text() == f"standup · {today:%a %b} {today.day}"

# Simulate a crash after renaming the document and before committing SQLite.
(notes / "briefs").mkdir()
(notes / f"briefs/{day}.json").write_text(json.dumps({"version": 1, "date": day}))
with running() as launch:
    wait(lambda: db.execute("SELECT ready FROM brief_runs").fetchone()[0])
    assert "one minute" in launch(expected=409)
    assert db.execute("SELECT count(*) FROM brief_events WHERE level='success'").fetchone()[0] == 1
    db.execute("UPDATE brief_runs SET started=started-90")
    db.commit()
    assert launch() == first.result()
    assert (root / "calls").read_text().splitlines() == ["session.create", "session.new_window"]
    db.execute("UPDATE brief_runs SET started=started-90")
    db.execute("UPDATE brief_events SET at=at-90 WHERE level='info' AND dismissed IS NULL")
    db.commit()
(root / "closed").touch()
with running() as launch:
    wait(lambda: db.execute("SELECT error FROM brief_runs").fetchone()[0])
    assert "closed" in db.execute("SELECT error FROM brief_runs").fetchone()[0]
    assert db.execute("SELECT count(*) FROM brief_events WHERE level='success'").fetchone()[0] == 1
    assert db.execute("SELECT count(*) FROM brief_events WHERE level='info' AND dismissed IS NULL").fetchone()[0] == 0
    (root / "fail").touch()
    launch(expected=409)
    assert "Could not start" in db.execute("SELECT error FROM brief_runs").fetchone()[0]
    assert not list((root / "launch-prompts").iterdir())
    db.execute("UPDATE brief_runs SET error=NULL,started=started-3400")
    db.commit()
with running():
    wait(lambda: db.execute("SELECT error FROM brief_runs").fetchone()[0])
    assert "55 minutes" in db.execute("SELECT error FROM brief_runs").fetchone()[0]
