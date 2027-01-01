"""Exercise native timers and pull watches with isolated Git and provider fixtures."""
from contextlib import contextmanager, closing
from http.client import HTTPConnection
import json
import os
from pathlib import Path
import re
import sqlite3
import subprocess
import sys
import time

root = Path.home()
if sys.argv[1:3] == ["api", "graphql"]:
    query = sys.argv[-1]
    if "CollieWatchedPulls" not in query:
        sys.exit(1)
    pulls = json.loads((root / "fixture").read_text())
    data = {}
    for index, number in re.findall(r'p(\d+): repository\(owner: "org", name: "repo"\) \{ pullRequest\(number: (\d+)\)', query):
        data[f"p{index}"] = {"pullRequest": pulls.get(number)}
    assert 1 <= len(data) <= 8
    if (root / "hold").exists():
        (root / "waiting").touch()
        for _ in range(120):
            if not (root / "hold").exists():
                break
            time.sleep(.05)
    print(json.dumps({"data": data}))
    # Partial responses are usable even when gh returns a nonzero status.
    sys.exit(1)

sys.path.insert(0, "../scripts/reference")
import hq_wait

binary = sys.argv[1]
session = "session:00000000-0000-0000-0000-000000000001"
blocks = [f"block:00000000-0000-0000-0000-{i:012}" for i in range(6)]
agent = "1"*32
github = root / ".local/bin/gh"
github.parent.mkdir(parents=True)
github.write_text(f'#!{sys.executable}\nimport runpy\nrunpy.run_path({str(Path(__file__).resolve())!r},run_name="__main__")\n')
github.chmod(0o700)
os.environ["PATH"] = f"{github.parent}:/usr/bin:/bin"
config = root / ".config/collie"
config.mkdir(parents=True)
(config / "review.json").write_text(json.dumps({"ignored_authors": ["team-bot"]}))
subprocess.run(["git", "init", "--quiet", str(root)], check=True)
subprocess.run(["git", "-C", str(root), "remote", "add", "origin", "git@github.com:Org/Repo.git"], check=True)


def cli(*args, block=0):
    return subprocess.check_output([binary, *args], text=True, timeout=5, cwd=root,
                                   env=dict(os.environ, REX_SESSION=session, REX_BLOCK=blocks[block])).strip()


def eventually(check):
    for _ in range(120):
        if check():
            return
        time.sleep(.05)
    raise AssertionError("Timeout waiting for monitor")


def query(sql, *args):
    with closing(sqlite3.connect(root / "attention.sqlite3")) as db:
        return db.execute(sql, args).fetchall()


@contextmanager
def running():
    with subprocess.Popen([binary, "serve", "--port", "0"], stdout=subprocess.PIPE,
                          text=True) as server:
        try:
            address = server.stdout.readline().split()[-1]
            token = (root / "token").read_text().strip()

            def post(block, status=200, path="/v1/waits", **options):
                with closing(HTTPConnection(address, timeout=4)) as client:
                    client.request("POST", path, json.dumps(dict(session=session, block=blocks[block], **options)),
                                   {"Authorization": "Bearer " + token})
                    response = client.getresponse()
                    body = json.load(response)
                    assert response.status == status, (path, response.status, body)
                    return body
            yield post
        finally:
            server.terminate()
            server.wait(timeout=8)


def pull(stamp, login="team-bot", state="OPEN", checks="FAILURE"):
    return dict(title="Fixture", state=state, merged=state=="MERGED", reviewDecision="APPROVED",
                updatedAt=stamp, reviews={"totalCount": 1}, comments={"totalCount": 0},
                latestOpinionatedReviews={"pageInfo": {"hasNextPage": False}, "nodes": [
                    {"id": login, "state": "APPROVED", "submittedAt": stamp,
                     "author": {"login": login, "__typename": "User"}}]},
                commits={"nodes": [{"commit": {"oid": "head", "statusCheckRollup": {"state": checks}}}]})


def fixture(entries):
    pending = root / "pending"
    pending.write_text(json.dumps(entries))
    pending.replace(root / "fixture")


def result(i):
    return query("SELECT result FROM waits WHERE block=?", blocks[i])[0][0]


assert cli("show-wait") == "This terminal has no wait."
with closing(sqlite3.connect(root / "attention.sqlite3")) as db, db:
    db.execute("""INSERT INTO agent_sessions(id,agent_id,provider,session,block,cwd,title)
        VALUES (?, 'thread', 'codex', ?, ?, ?, 'Test')""", (agent, session, blocks[0], str(root)))
cli("wait", "Read (https://example.org/a(b)).", "--until-cleared", "--conversation", "thread", block=1)
assert cli("show-wait").endswith("Until cleared")
assert query("SELECT url FROM task_links WHERE agent=?", agent) == [("https://example.org/a(b)",)]
cli("clear-wait")
cli("wait-pr", "#1")
assert cli("show-wait") == "Approval on #1\norg/repo#1 · approval"
assert query("SELECT pr FROM review_links WHERE agent=?", agent) == [("org/repo#1",)]
cli("wait-pr", "www.github.com/Org/Repo/pulls/1/files", "--for", "merge", block=1)
cli("wait-pr", "org/repo#2", "--for", "change", block=2)
cli("wait-pr", "org/repo#3", block=3)
first = pull("2026-02-04T12:00:00Z")
fixture({"1": first, "2": first})
(root / "hold").touch()
with running() as post:
    eventually((root / "waiting").exists)
    post(4, note="Timeout", seconds=1)
    post(5, note="Preview", seconds=True, status=400)
    post(5, note="Bad URL", manual=True, link="https://user@localhost", status=400)
    post(5, note="Conflict", manual=True, agent=agent, status=409)
    post(5, note="Bad day", when="feb 30", status=400)
    post(5, note="No time", keep_time=True, status=400)
    post(5, note="Bad target", pr="org/repo#9999999999", status=400)
    # No clients subscribe to the stream during this entire test.
    eventually(lambda: result(4) is not None)
    assert (root / "hold").exists()
    assert query("SELECT count(*) FROM wait_events") == [(1,)]
    (root / "hold").unlink()
    eventually(lambda: query("SELECT count(*) FROM waits WHERE baseline IS NOT NULL") == [(3,)])
    expected = hq_wait.Pull.parse(first, {"team-bot"}).baseline()
    assert json.loads(query("SELECT baseline FROM waits WHERE agent=?", agent)[0][0]) == json.loads(json.dumps(expected))
    assert query("SELECT watch_error FROM waits WHERE block=?",blocks[3])[0][0]
    post(0, pr="#1", note="Updated", agent=agent)
    time.sleep(.35)
    assert result(0) is None, "ignored reviewer triggered an approval"
    assert query("SELECT count(*) FROM wait_events") == [(1,)]

second = pull("2026-02-04T12:05:00Z", "reviewer", checks="SUCCESS")
fixture({"1": second, "2": second, "3": pull("2026-02-04T12:05:00Z",state="CLOSED")})
with running() as post:
    eventually(lambda: result(0) is not None)
    assert result(0) == "PR #1 approved by reviewer"
    assert result(1) is None
    assert result(2) == "PR #2: checks passed"
    assert result(3) == "PR #3 was closed"
    assert query("SELECT title,body,level FROM wait_events WHERE agent=?", agent) == [
        ("Test is ready","PR #1 approved by reviewer · Fixture · Updated","success")]
    assert query("SELECT count(*) FROM wait_events") == [(4,)]
    fixture({"1": pull("2026-02-04T12:10:00Z", state="MERGED"), "2": second})
    post(5, pr="org/repo#4")
    eventually(lambda: result(1) == "PR #1 merged")
    assert not query("SELECT id FROM waits WHERE agent=?",agent)
    assert query("SELECT count(*) FROM wait_events") == [(5,)]
    assert query("SELECT count(*) FROM review_links WHERE agent=?",agent) == [(1,)]
