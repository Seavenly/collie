"""Exercise the agent's three Today commands offline and compare against Python."""
from concurrent.futures import ThreadPoolExecutor
from hashlib import sha256
import json
import os
from pathlib import Path
import sqlite3
import subprocess
import sys
import time
from uuid import uuid4

root = Path.home()
server = Path(sys.argv[1]).resolve()
host = Path(__file__).resolve().parents[2] / "scripts/reference/host.py"
notes = root / "notes with spaces"
day = "2026-03-09"
source = root / "brief.tmp"
address = dict(REX_SESSION=f"session:{uuid4()}", REX_BLOCK=f"block:{uuid4()}")
env = dict(HOME=str(root), COLLIE_SERVER_STATE=str(root), TZ="America/New_York", PATH="/missing",
           PYTHONDONTWRITEBYTECODE="1", **address)


def run(*args, native=True, valid=True, **extra):
    program = [server] if native else [sys.executable, host]
    result = subprocess.run([*program, *args], env=dict(env, **extra), text=True, capture_output=True, timeout=10)
    if valid:
        assert result.returncode == 0, result
        return result.stdout.strip()
    assert result.returncode and not result.stdout and "Could not start" not in result.stderr, result
    return result.stderr


example = ["brief-example", "--date", day]
doc = json.loads(run(*example, native=False))
assert json.loads(run(*example)) == doc
assert doc["window"] == {"from": "2026-03-06T08:00:00-05:00", "to": "2026-03-09T08:00:00-04:00"}
run("brief-example", "--date", "2026-02-29", valid=False)
doc["outlook"]["meetings"] = [dict(at=day + "T19:00Z", title="Standup", url="https://example.org/meeting")]
doc["items"][0]["refs"] = [dict(kind="session", label="Review", session_id=str(uuid4())),
                          dict(kind="jira", label="Work", key="ABC-42", url="https://example.org/42")]
doc["items"][0]["text"] = "Straße"
check = ["check-brief", "--date", day, source]
raw = json.dumps(doc, indent=4, ensure_ascii=False) + "\n"
for bad in [raw.replace('"tag":', '"tag": "fyi", "tag":'), raw.replace('"version": 1', '"version": true'),
            raw.replace('"number": 42', '"number": false'), raw.replace('"ABC-42"', '"bad"'),
            raw.replace("https://", "https://user@"), raw.replace("Standup", "a\\u2014b"),
            raw.replace("Standup", "a\\u200bb"), raw.replace("T19:00Z", "T19:00"),
            raw.replace("2026-03-06", "2026-03-12"), raw.replace('"refs":', '"unknown":'),
            json.dumps(dict(doc, items=doc["items"] + [dict(doc["items"][0], text=" STRASSE ")])),
            json.dumps(dict(doc, did=doc["did"] * 41)), raw + "{}", " " * 1048576 + raw]:
    source.write_text(bad)
    for native in (True, False):
        run(*check, native=native, valid=False)
source.write_text(raw)
assert run(*check) == "ok"
link = root / "link"
link.symlink_to(source)
run(*check[:-1], link, valid=False)
assert not (root / "attention.sqlite3").exists()
run("dismissals", native=False)
config = root / ".config/collie/today.json"
config.parent.mkdir(exist_ok=True, parents=True)
config.write_text(json.dumps(dict(notes_root="~/notes with spaces", brief_provider="claude",
                                  brief_skill="skills/standup/SKILL.md", brief_automatic=False)))
skill = notes / "skills/standup/SKILL.md"
skill.parent.mkdir(parents=True)
skill.touch()
scope = sha256(os.fsencode(notes.resolve())).hexdigest()
db = sqlite3.connect(root / "attention.sqlite3")
identifier = uuid4().hex
db.execute("INSERT INTO brief_runs(id,scope,day,started,session,block) VALUES(?,?,?,?,?,?)",
           (identifier, scope, day, int(time.time()) - 2800, *address.values()))
db.commit()
publish = ["publish-brief", "--run", identifier, source]
destination = notes / "briefs" / (day + ".json")
assert "no longer active" in run(*publish, valid=False)
db.execute("UPDATE brief_runs SET ingest=1")
db.commit()
assert "no longer active" in run(*publish, valid=False, REX_BLOCK="block:" + str(uuid4()))
skill.unlink()
skill.symlink_to(source)
run(*publish, valid=False)
skill.unlink()
skill.touch()
destination.parent.symlink_to(root)
run(*publish, valid=False)
assert not (root / destination.name).exists()
destination.parent.unlink()
assert not db.execute("SELECT ready FROM brief_runs").fetchone()[0]
assert not db.execute("SELECT count(*) FROM brief_events").fetchone()[0]
db.execute("UPDATE brief_runs SET session=NULL,block=NULL")
db.commit()
with ThreadPoolExecutor(max_workers=2) as pool:
    def attempt():
        return subprocess.run([server, *publish], env=env, text=True, capture_output=True, timeout=8)
    jobs = [pool.submit(attempt) for _ in range(2)]
    time.sleep(.25)
    assert not any(job.done() for job in jobs)
    db.execute("UPDATE brief_runs SET session=?,block=?", tuple(address.values()))
    db.commit()
    success, stale = sorted((job.result() for job in jobs), key=lambda r: r.returncode)
    assert success.returncode == 0 and success.stdout.strip() == str(destination), success
    assert stale.returncode and "no longer active" in stale.stderr, stale
assert destination.read_text() == raw and destination.stat().st_mode & 0o777 == 0o600
assert list(destination.parent.iterdir()) == [destination]
assert db.execute("SELECT ready FROM brief_runs").fetchone()[0]
assert db.execute("SELECT title,level,day,publication FROM brief_events").fetchall() == [
    ("Morning brief ready", "success", day, "today")]
run(*publish, native=False, valid=False)
