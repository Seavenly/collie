"""Linux Codex adoption with real writer locks, an isolated Rex catalog and SQLite."""
import fcntl
import json
import os
from pathlib import Path
import sqlite3
import subprocess
import sys
import tempfile
import time
from urllib.request import Request, urlopen
from uuid import uuid4

if not sys.platform.startswith("linux"):
    sys.exit(0)

binary = Path(sys.argv[1]).resolve()
with tempfile.TemporaryDirectory() as scratch:
    home = Path(scratch)
    session, block = f"session:{uuid4()}", f"block:{uuid4()}"
    thread = str(uuid4())
    locks = home / ".codex/thread-writer-locks"
    locks.mkdir(parents=True)
    folder = home / ".codex/sessions/2026/01/01"
    folder.mkdir(parents=True)
    transcript = folder / f"rollout-test-{thread}.jsonl"
    env = dict(HOME=scratch, PATH=f"{home}:/usr/bin:/bin", COLLIE_SERVER_STATE=scratch,
               COLLIE_SERVER_LAUNCH="0123456789abcdef", COLLIE_SERVER_REVIEW="other/repo#123",
               COLLIE_SERVER_TITLE="Unrelated parent")
    db = sqlite3.connect(home / "attention.sqlite3")
    db.executescript((Path(__file__).parents[1] / "src/schema.sql").read_text())
    rex = home / "rex"
    rex.write_text(f"""#!/usr/bin/python3
import json, sys, os
from pathlib import Path
mode = Path(os.environ["HOME"], "mode").read_text()
pid = {os.getpid()}
method = sys.argv[-2]
data = json.load(sys.stdin)
if method == "session.list":
    reply = dict(sessions=[dict(session_id="{session}", label="Default")])
elif method == "session.list_blocks":
    reply = dict(blocks=[dict(block_id="{block}", creator_name="com.superlogical.terminal",
                              label="shell" if mode == "fallback" else "Mobile app")])
elif method.endswith(".process"):
    Path(os.environ["HOME"], "probed").touch()
    reply = dict(foreground=dict(name="codex",pid=pid))
elif method.endswith(".program_status"):
    reply = dict(records=[dict(owner=dict(pid=pid + (mode == "changed")),effective_app="codex",
                               state="working" if mode == "busy" else "idle")])
elif method.endswith(".title"):
    reply = dict(title="Original title")
elif method == "session.view":
    reply = dict(windows=[dict(layers=[dict(blocks=[dict(block_id="{block}",creator_name="com.superlogical.terminal")])])])
elif method == "block.close":
    assert data == dict(session_id="{session}",block_id="{block}")
    reply = {{}}
else:
    sys.exit(1)
print(json.dumps(reply))
""")
    rex.chmod(0o700)

    def scan(mode="ready", *options):
        (home / "mode").write_text(mode)
        return json.loads(subprocess.check_output([binary, "adopt", *options], env=env, timeout=10))

    def save(source):
        transcript.write_text(json.dumps(dict(type="session_meta", payload=dict(
            source=source, id=thread, cwd=scratch))) + "\n")

    def writer(identity):
        handle = (locks / f"{identity}.lock").open("w")
        fcntl.flock(handle, fcntl.LOCK_EX)
        return handle

    save("cli")
    assert scan() == []
    with writer(thread):
        assert scan("changed") == [] and scan("busy") == []
        with writer(uuid4()):
            assert scan() == []
        save({"subagent": "review"})
        assert scan() == []
        save("cli")
        assert scan("fallback", "--dry-run") == ["Original title"]
        assert not db.execute("SELECT * FROM agent_sessions").fetchall()
        (home / "probed").unlink()
        (home / "mode").write_text("ready")
        server = subprocess.Popen([binary, "serve", "--port", "0"], env=env, text=True, stdout=subprocess.PIPE)
        try:
            url = "http://" + server.stdout.readline().split()[-1]
            auth = {"Authorization": "Bearer " + (home / "token").read_text().strip(), "Content-Type": "application/json"}
            def api(path, body=None):
                data = None if body is None else json.dumps(body).encode()
                with urlopen(Request(url + path, data=data, headers=auth), timeout=5) as response:
                    return json.load(response)
            # Snapshot refresh used to start an immediate scan on the first tick.
            for _ in range(10):
                assert not api("/v1/attention?scope=live")["agents"]
                time.sleep(.1)
            assert not (home / "probed").exists(), "The server scanned Rex without a request"
            assert scan() == ["Mobile app"] and scan() == []
            row = db.execute("SELECT session,block,agent_id,title,launch_stamp,review_pr FROM agent_sessions").fetchone()
            assert row == (session, block, thread, "Mobile app", None, None), row
            for _ in range(60):
                agents = api("/v1/attention?scope=live")["agents"]
                if agents:
                    break
                time.sleep(.1)
            assert len(agents) == 1 and agents[0]["title"] == "Mobile app", agents
            api("/v1/terminals/close", dict(session=session,block=block,agent=agents[0]["id"],background_viewer=False))
            assert db.execute("SELECT archived_at IS NOT NULL FROM agent_sessions").fetchall() == [(1,)]
            assert scan() == [], "A stale status must not resurrect an archived task"
        finally:
            server.terminate()
            server.wait(timeout=10)
    print("PASS CLI preview, ownership checks, manual-only adoption and exact Archive")
