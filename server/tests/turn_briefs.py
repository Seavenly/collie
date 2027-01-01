"""Use disposable provider commands to drive the actual turn-brief monitor."""
from hashlib import sha256
import json
import os
from pathlib import Path
import sqlite3
import subprocess
import sys
import time
from uuid import uuid4

root = Path(os.environ["COLLIE_SERVER_STATE"])
assert root == Path.home() and not any(root.iterdir())
sys.path.insert(0, "../scripts/reference")
import hq_turn_briefs as reference

tools = root / "bin"
tools.mkdir()
settings = root / ".config/collie/turn-briefs.json"
settings.parent.mkdir(parents=True)
source = Path("src/terminal/hooks/briefs")
assert (source / "prompt.txt").read_text().rstrip() == reference.SYSTEM
assert json.loads((source / "schema.json").read_text()) == json.loads(reference.SCHEMA)
raw = {"standing": " Verified   the edit. ", "decisions": ["Use Rust", ""],
       "asks": [{"ref": "Q2", "question": "Move it?", "context": "Ready now",
                 "options": [{"ref": "A", "text": "Yes"}], "recommended": "A"},
                {"question": "Keep both?", "recommended": "Keep one"}]}
(root / "answer").write_text(json.dumps(raw))
for name in ("claude", "codex"):
    tool = tools / name
    tool.write_text("#!" + sys.executable + "\n" + """
import sys, time, json
from pathlib import Path
root = Path.home()
args = sys.argv[1:]
prompt = sys.stdin.read()
name = Path(sys.argv[0]).name
assert "private tool output" not in prompt and "hidden note" not in prompt
data = json.loads((root / "answer").read_text())
if name == "claude":
    assert "--no-session-persistence" in args and args[args.index("--tools") + 1] == ""
    assert "--strict-mcp-config" in args and "--setting-sources" in args
    assert "[Engineer] Start" in prompt and "[Agent ran] Edit: file.rs" in prompt
    assert "[Agent] Done" in prompt
    (root / "writing").touch()
    deadline = time.monotonic() + 12
    while not (root / "release").exists():
        assert time.monotonic() < deadline
        time.sleep(.02)
    print(json.dumps({"structured_output": data, "total_cost_usd": 0.03}))
else:
    assert "--ephemeral" in args and "--ignore-user-config" in args and "--ignore-rules" in args
    assert args[args.index("--sandbox")+1] == "read-only" and "[Agent] Exact reply" in prompt
    if (root / "fail").exists():
        sys.exit(5)
    Path(args[args.index("--output-last-message")+1]).write_text(json.dumps(data))
""")
    tool.chmod(0o700)

def until(check):
    deadline = time.monotonic() + 14
    while not check():
        assert time.monotonic() < deadline, db.execute("SELECT * FROM turn_brief_jobs").fetchall()
        time.sleep(.03)

def configure(name):
    tmp = settings.with_suffix(".new")
    tmp.write_text(json.dumps(dict(enabled=True, decision_inbox=False, provider=name, sources=[name], model="fixture")))
    tmp.replace(settings)

def agent(provider):
    key, identity, session, block = uuid4().hex, str(uuid4()), f"session:{uuid4()}", f"block:{uuid4()}"
    db.execute("INSERT INTO agent_sessions(id,provider,agent_id,session,block,cwd,title) VALUES(?,?,?,?,?,?,?)",
               (key, provider, identity, session, block, str(root), "Example"))
    db.execute("INSERT INTO agent_activity VALUES(?, 'done', NULL, 2, 1)", (key,))
    db.execute("""INSERT INTO turn_brief_jobs(agent,provider,conversation,session,block,transcript,revision,
               requested,generation,source_turn,source_reply) VALUES(?,?,?,?,?,?,2,1,'first','turn','Exact reply')""",
               (key, provider, identity, session, block, str(root / "turn.jsonl")))
    return key, identity, session, block

records = [
    dict(type="user", message=dict(content="Start")),
    dict(type="user", message=dict(content="<system-reminder>hidden note")),
    dict(type="user", message=dict(content=[dict(type="tool_result", content="private tool output")])),
    dict(type="assistant", message=dict(content=[dict(type="tool_use", name="Edit", input=dict(file_path="file.rs"))])),
    dict(type="assistant", message=dict(id="finished", stop_reason="end_turn", content=[dict(type="text", text="Done")])),
    dict(type="assistant", isSidechain=True, message=dict(content=[dict(type="text", text="hidden note")])),
]
(root / "turn.jsonl").write_text("\n".join(map(json.dumps, records)))
env = dict(os.environ, PATH=str(tools) + os.pathsep + "/usr/bin:/bin")
child = subprocess.Popen([sys.argv[1], "serve", "--port", "0"],
                         env=env, stdout=subprocess.PIPE, text=True)
try:
    assert child.stdout.readline()
    db = sqlite3.connect(root / "attention.sqlite3", isolation_level=None)
    key, identity, session, block = agent("claude")
    event = f"reply:claude:{identity}:2:" + sha256(b"#q2").hexdigest()
    db.execute("""INSERT INTO questions(id,session,block,event_key,body,created,resolved,kind,agent)
               VALUES('keep',?,?,?,'Old',1,2,'reply',?)""", (session, block, event, key))
    # The reply parser's first pass: a misread heading this turn, and a card from an earlier turn.
    for name, turn, mark in (("heading", 2, "#1"), ("earlier", 1, "#1")):
        db.execute("""INSERT INTO questions(id,session,block,event_key,body,created,kind,agent)
                   VALUES(?,?,?,?,?,1,'reply',?)""", (name, session, block,
                   f"reply:claude:{identity}:{turn}:" + sha256(mark.encode()).hexdigest(), "1: A heading", key))
    other = agent("codex")[0]
    configure("claude")
    until((root / "writing").exists)
    db.execute("UPDATE turn_brief_jobs SET generation='second',failed=? WHERE agent=?", (int(time.time()), key))
    (root / "release").touch()
    time.sleep(2.3)
    assert not db.execute("SELECT * FROM turn_briefs").fetchall()
    assert db.execute("SELECT generation FROM turn_brief_jobs WHERE agent=?", (key,)).fetchone() == ("second",)
    db.execute("UPDATE turn_brief_jobs SET failed=NULL WHERE agent=?", (key,))
    until(lambda: db.execute("SELECT 1 FROM turn_briefs WHERE agent=?", (key,)).fetchone())
    expected = reference.parse(raw, .03)
    stored = db.execute("SELECT reply,standing,decisions,asks,cost FROM turn_briefs WHERE agent=?", (key,)).fetchone()
    assert (stored[0], stored[1], json.loads(stored[2]), json.loads(stored[3]), stored[4]) == (
        "finished", expected["standing"], expected["decisions"], expected["asks"], .03)
    body, details = reference.card(expected["asks"][0])
    saved = db.execute("""SELECT body,resolved,value FROM questions JOIN question_details ON question=id
                        WHERE id='keep'""").fetchone()
    assert saved[:2] == (body, 2) and json.loads(saved[2]) == details
    assert db.execute("SELECT count(*) FROM questions WHERE agent=?", (key,)).fetchone() == (4,)
    states = dict(db.execute("SELECT id,resolved IS NULL FROM questions WHERE agent=? AND id IN ('heading','earlier')", (key,)))
    assert states == {"heading": 0, "earlier": 1}, states
    (root / "fail").touch()
    configure("codex")
    until(lambda: db.execute("SELECT failed FROM turn_brief_jobs WHERE agent=? AND failed IS NOT NULL", (other,)).fetchone())
    (root / "fail").unlink()
    db.execute("UPDATE turn_brief_jobs SET failed=1 WHERE agent=?", (other,))
    until(lambda: db.execute("SELECT 1 FROM turn_briefs WHERE agent=? AND reply='turn'", (other,)).fetchone())
    assert not db.execute("SELECT * FROM turn_brief_jobs").fetchall()
    print("PASS isolated turn writers, replacement jobs, retry, transcript filtering and question dispositions")
finally:
    child.terminate()
    child.wait(timeout=8)
