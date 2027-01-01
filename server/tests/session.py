"""Compare session handoffs against the legacy executable, with no worker on the native path."""
import json
from pathlib import Path
import sqlite3
import subprocess
import sys
from uuid import uuid4

server = str(Path(sys.argv[1]).resolve())
scripts = Path(__file__).resolve().parents[2] / "scripts"
root = Path.home()
runs = root / "runs"
env = dict(HOME=str(root), COLLIE_EPIC_ROOT=str(runs), CLAUDE_CONFIG_DIR=str(root / "custom-claude"),
           CODEX_HOME=str(root / "custom-codex"), PATH="/missing", TZ="UTC", COLLIE_SERVER_STATE=str(root),
           PYTHONDONTWRITEBYTECODE="1")


def command(native, reference, raw=True, error=None):
    program = [server] if native else [sys.executable, str(scripts / "reference/host.py")]
    result = subprocess.run([*program, "session", reference, *(["--json"] if raw else [])],
                            env=env, text=True, capture_output=True, timeout=8)
    if error:
        assert result.returncode and error in result.stderr, result
        return
    assert not result.returncode, result
    return json.loads(result.stdout) if raw else result.stdout


def compare(reference):
    for raw in (False, True):
        expected = command(False, reference, raw)
        actual = command(True, reference, raw)
        assert actual == expected, (actual, expected)
    return actual


subprocess.run([sys.executable, str(scripts / "reference/host.py"), "dismissals"], env=env, check=True)
db = sqlite3.connect(root / "attention.sqlite3")
first, second = "abcdef" + "0" * 26, "abcdef" + "1" * 26
claude, codex = str(uuid4()), str(uuid4())
for agent, provider, conversation in [(first, "claude", claude), (second, "codex", codex)]:
    db.execute("""INSERT INTO agent_sessions(id,provider,agent_id,session,block,cwd,title,main_checkout)
                  VALUES(?,?,?,'session:123456789',?,'/app/lib','Cache expiry','/app')""",
               (agent, provider, conversation, "block:" + agent))
db.execute("INSERT INTO review_links VALUES('owner/repo#123',?)", (first,))
db.execute("UPDATE agent_sessions SET review_pr='owner/repo#123' WHERE id=?", (first,))
db.execute("INSERT INTO task_notes VALUES('1',?,'s','b','decided',NULL,'Keep the keys',1764600000)", (first,))
db.execute("""INSERT INTO turn_briefs(agent,reply,revision,standing,decisions,asks,written)
              VALUES(?,'r',1,'Testing','["Kept keys"]','[]',1764600000)""", (first,))
db.execute("INSERT INTO agent_last_reply VALUES(?,'Ready',1764600001)", (second,))
report = uuid4().hex
db.execute("INSERT INTO reports SELECT ?,session,block,id FROM agent_sessions WHERE id=?", (report, first))
db.execute("""INSERT INTO questions(id,agent,session,block,event_key,body,created)
              SELECT 'q',id,session,block,'key','Deploy?',1764600001 FROM agent_sessions WHERE id=?""", (first,))
db.execute("""INSERT INTO waits(id,agent,session,block,note,until,link,watch_error)
              SELECT 'w',id,session,block,'QA',1764600002,'https://example.org','Offline'
              FROM agent_sessions WHERE id=?""", (first,))
db.execute("INSERT INTO task_links VALUES ('1',?,'https://example.org/a','',1764600000)", (first,))
db.commit()
for reference, error in [("abcdef", "matches 2 sessions"), ("abcde", "No Collie"), ("000000", "No Collie")]:
    command(True, reference, error=error)

def write(path, data):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(data) + "\n")
    return path


project = Path(env["CLAUDE_CONFIG_DIR"]) / "projects"
thread = write(project / "one" / f"{claude}.jsonl", dict(sessionId=claude, cwd="/app"))
folder = Path(env["CODEX_HOME"]) / "sessions/2026/10/09"
rollout = write(folder / f"rollout-2026-{codex}_{uuid4()}.jsonl",
                dict(type="session_meta", payload=dict(id=codex, cwd="/app")))
write(runs / "epic-PRJ-1/epic.json", dict(title="Fallback", holder=dict(session="bg-job-" + claude[:10])))
write(runs / "epic-PRJ-2/epic.json", dict(title="Ambiguous", holder=dict(session="session:12345678")))
write(root / "epic-titles.json", [dict(key="epics", evidence={"PRJ-1": "Cached title"})])
write(root / "outside", dict(title="Should stay private", holder=dict(session=claude)))
(runs / "epic-PRJ-3").mkdir()
(runs / "epic-PRJ-3/epic.json").symlink_to(root / "outside")
page = root / "reports" / report / "index.html"
page.parent.mkdir(parents=True)
page.write_text("<p>QA</p>")
info = compare(" " + first[:7].upper() + " ")
assert info["epics"] == [{"key": "PRJ-1", "title": "Cached title"}]
assert info["transcripts"] == [str(thread)]
assert info["report"]["url"] == "collie://report/" + report
assert info["open_requests"][0]["body"] == "Deploy?"
db.execute("UPDATE waits SET result='Approved', watch_error=NULL")
db.commit()
assert compare(first)["wait"]["result"] == "Approved"
thread.unlink()
thread.symlink_to(page)
assert compare(first)["transcripts"] == []
thread.unlink()
write(thread, dict(sessionId=claude, cwd="/app"))
assert compare(codex)["transcripts"] == [str(rollout)]
write(project / "two" / f"{claude}.jsonl", dict(sessionId=claude, cwd="/elsewhere"))
assert compare(first)["transcripts"] == []
write(project / "one" / f"{codex}.jsonl", dict(sessionId=codex, cwd="/app"))
assert compare(second)["transcripts"] == []
db.execute("UPDATE agent_sessions SET archived_at=1764600002 WHERE id=?", (first,))
db.commit()
assert compare(claude)["epics"] == []
