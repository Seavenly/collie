"""Compare Rust's live HTTP endpoint with the original reader on the same host."""
from datetime import date
import gzip
import hashlib
from http.client import HTTPConnection
import json
from pathlib import Path
import runpy
import sys
import time

sys.path.insert(0, "../scripts/reference")
host = runpy.run_path("../scripts/reference/host.py")
root = host["workspace"]()
address = sys.argv[1]
token = (root / "token").read_text().strip()
path = "/v1/attention?scope=live"


def get(uri=path, auth=token, **headers):
    connection = HTTPConnection(address, timeout=5)
    try:
        connection.request("GET", uri, headers={"Authorization": "Bearer " + auth, **headers})
        response = connection.getresponse()
        return response.status, response.headers, response.read()
    finally:
        connection.close()


assert json.loads(get()[2])["decision_inbox"] is True
config = root / ".config/collie"
config.mkdir(parents=True, exist_ok=True)
(config / "turn-briefs.json").write_text('{"decision_inbox":false}')
assert get("/internal/runtime")[0] == 404
assert get(auth="wrong", **{"If-None-Match": "*"})[0] == 404
page = root / "notes.md"
page.write_text("note")
report = root / "reports" / ("a" * 48)
report.mkdir(parents=True)
(report / "index.html").write_text("report")
now = int(time.time())
with host["open_db"](root) as db:
    db.execute("""INSERT INTO agent_sessions (id, provider, agent_id, session, block, cwd, title, checkout_root)
        VALUES ('one', 'codex', 'thread', 's', 'b', '/', 'Test', '/')""")
    db.execute("""INSERT INTO agent_sessions (id, provider, agent_id, session, block, cwd, title, archived_at)
        VALUES ('old', 'codex', 'archived', 's2', 'b2', '/', 'Archive', 1)""")
    db.execute("INSERT INTO reports (id, agent, session, block) VALUES (?, 'one', 's', 'b')", (report.name,))
    db.execute("INSERT INTO task_pages (agent, path, created, seen) VALUES ('one', ?, 1, 2)", (str(page),))
    db.execute("INSERT INTO review_links (agent, pr) VALUES ('one', 'org/repo#1')")
    db.execute("""INSERT INTO review_launches (pr, provider, session, block)
        VALUES ('org/repo#1', 'codex', 's', 'b')""")
    for index, url in enumerate(("https://www.example.org/docs/test", "https://team.slack.com/archives/C1/p1700000000000000")):
        db.execute("INSERT INTO task_links (id, agent, url, created) VALUES (?, 'one', ?, ?)",
                   (str(index), url, now))
    db.execute("""INSERT INTO waits (id, agent, session, block, note, until, calendar, link)
        VALUES (?, 'one', 's', 'b', 'Check', ?, 1, ?)""", (host["hq_wait"].time_id(now - 30), now + 86400, url))
    db.execute("""INSERT INTO waits (id, session, block, note, until, pr, condition)
        VALUES ('w2', 'free', 'b', 'Approval on #1', 0, 'org/repo#1', 'approval')""")
    db.execute("""INSERT INTO questions (id, agent, session, block, kind, event_key, body, created)
        VALUES ('async', 'one', 's', 'b', 'question', 'codex-async:thread:1:call', 'Follow up?', ?)""", (now,))
    for index in range(3):
        key = f"q{index}"
        db.execute("""INSERT INTO questions (id, agent, session, block, kind, event_key, body, created)
            VALUES (?, 'one', 's', 'b', 'reply', ?, ?, ?)""",
                   (key, f"reply:codex:thread:1:{index}", f"{index} ¿Listo? " + "猫" * 5000, now))
        db.execute("INSERT INTO question_notices (question, agent) VALUES (?, 'one')", (key,))
    db.execute("INSERT INTO question_review VALUES ('q1', 'org/repo#1', 'lib.rs', 'hello')")
    db.execute("INSERT INTO question_details VALUES ('q1', ?)", (json.dumps({"text": "abc"}),))
    db.execute("""INSERT OR REPLACE INTO today_counts (id, day, slice, brief, opened, fyi, updated_at)
        VALUES (1, ?, 2, 3, 4, 5, ?)""", (date.today().isoformat(), now))


def compare():
    status, headers, data = get()
    assert status == 200, status
    actual = json.loads(data)
    with host["open_db"](root) as db:
        expected = host["attention"](root, db, None, live=True)
    assert actual.keys() == expected.keys()
    for key in expected:
        assert actual[key] == expected[key], (key, str(actual[key])[:800], str(expected[key])[:800])
    digest = hashlib.sha256(data).hexdigest()
    assert headers["ETag"] == f'"{digest}"'
    assert get(**{"If-None-Match": headers["ETag"]})[::2] == (304, b"")
    status, headers, compressed = get(**{"Accept-Encoding": "gzip"})
    assert status == 200 and headers["Content-Encoding"] == "gzip"
    assert gzip.decompress(compressed) == data
    assert headers["ETag"] == f'W/"gzip-{digest}"'
    assert get(**{"Accept-Encoding": "gzip", "If-None-Match": headers["ETag"]})[::2] == (304, b"")
    return actual


before = compare()
assert [q["id"] for q in before["questions"] if q["asynchronous"]] == ["async"]
assert len(before["reports"]) == 1 and len(before["agents"]) == 1
assert before["notifications"][0]["title"] == "3 questions from Test"
with host["open_db"](root) as db:
    db.execute("UPDATE question_notices SET dismissed = ? WHERE question = 'q0'", (now,))
page.unlink()
(report / "index.html").unlink()
after = compare()
assert not after["reports"] and not after["task_pages"]
assert after["notifications"][0]["title"] == "2 questions from Test"


def verify_archive():
    with host["open_db"](root) as db:
        db.execute("""INSERT INTO waits (id, agent, session, block, note, until)
            VALUES ('parked', 'old', 's2', 'b2', 'Archived', 0)""")
        for i in range(1050):
            db.execute("""INSERT INTO agent_sessions
                (id, provider, agent_id, session, block, cwd, title, archived_at)
                VALUES (?, 'codex', ?, ?, 'b', '/', 'Archive', 2)""", (f"a{i}", f"t{i}", f"s{i}"))
    status, headers, data = get("/v1/attention", **{"If-None-Match": "*"})
    assert status == 200 and not headers.get("ETag")
    with host["open_db"](root) as db:
        assert json.loads(data) == host["attention"](root, db, None)
    version = json.loads(get()[2])["archive_version"]
    base = "/v1/archive?version=" + version
    assert get(base + "&before=+10")[0] == 400
    assert get(base + "&before=9223372036854775808")[0] == 400
    assert get(base + "&version=" + version)[0] == 400
    assert get(base, auth="wrong")[0] == 404
    for stable in (False, True):
        before = None
        ids = []
        while True:
            uri = base + ("&format=pages-v1" if stable else "")
            if before is not None:
                uri += f"&before={before}"
            status, headers, data = get(uri)
            assert status == 200
            with host["open_db"](root) as db:
                agents, cursor = host["agent_attention"](db, None, now, archive=True, before=before, stable=stable)
                waits = host["hq_archive"].waits(db, (agent["id"] for agent in agents))
            if stable:
                expected = json.loads(host["hq_archive"].page_body(agents, waits, cursor))
                assert headers["X-Collie-Archive-Version"] == version
                assert get(uri, **{"If-None-Match": headers["ETag"]})[0] == 304
            else:
                expected = dict(agents=agents, waits=waits, version=version, next=cursor)
                assert not headers.get("ETag")
            page = json.loads(data)
            assert page == expected
            ids.extend(row["id"] for row in page["agents"])
            before = page["next"]
            if before is None:
                break
        assert len(set(ids)) == len(ids) == 1051

    with host["open_db"](root) as db:
        db.execute("UPDATE agent_sessions SET title = 'Revised' WHERE id = 'a1049'")
    validator = {"If-None-Match": headers["ETag"]}
    assert get(uri, **validator)[0] == 409
    updated = json.loads(get()[2])["archive_version"]
    status, headers, data = get(uri.replace(version, updated), **validator)
    assert status == 304 and headers["X-Collie-Archive-Version"] == updated


verify_archive()


def post(uri, payload=None, status=200, auth=token):
    connection = HTTPConnection(address, timeout=5)
    try:
        connection.request("POST", "/v1/" + uri, b"" if payload is None else json.dumps(payload),
                           {"Authorization": "Bearer " + auth})
        response = connection.getresponse()
        body = response.read()
        assert response.status == status, (uri, response.status, body)
        return json.loads(body) if status == 200 else None
    finally:
        connection.close()


def verify_commands():
    active, archived, missing = (ch * 32 for ch in "abc")
    first, second, other = (ch * 32 for ch in "def")
    with host["open_db"](root) as db:
        for agent, at in [(active, None), (archived, 1)]:
            db.execute("""INSERT INTO agent_sessions
                (id, provider, agent_id, session, block, cwd, title, archived_at)
                VALUES (?, 'codex', ?, ?, 'b', '/', 'Task', ?)""", (agent, agent, agent, at))
            db.execute("INSERT INTO waits (id, agent, session, block, note, until) VALUES (?, ?, ?, 'b', 'Test', 0)",
                       (agent, agent, agent))
        db.execute("INSERT INTO agent_activity (agent, phase, revision) VALUES (?, 'done', 5)", (active,))
        for identity, suffix in [(first, "1:1"), (second, "1:2"), (other, "10:1")]:
            db.execute("""INSERT INTO questions (id, agent, session, block, kind, event_key, body, created)
                VALUES (?, ?, ?, 'b', 'reply', ?, 'Check', ?)""",
                       (identity, active, active, "reply:codex:key:" + suffix, now))
            db.execute("INSERT INTO question_notices (question, agent) VALUES (?, ?)", (identity, active))
    links = f"agents/{active}/links"
    url = "https://example.org/notes?view=2#here"
    post(links, {"url": "https://account@example.org"}, 409)
    post(links, {"url": url})
    post(links, {"url": url, "label": "  User   notes "})
    post(links, {"url": url})
    pulls = f"agents/{active}/pulls"
    post(pulls, {"pr": "https://github.com/Owner/Repo/pull/12/?view=2"})
    post(pulls, {"pr": "owner/repo#12"})
    post(pulls, {"pr": "owner/repo#012"}, 409)
    post(f"agents/{archived}/pulls", {"pr": "owner/repo#12"}, 409)
    with host["open_db"](root) as db:
        link, = db.execute("SELECT * FROM task_links WHERE agent=?", (active,))
        assert link["label"] == "User notes" and link["url"] == url
        assert [r[0] for r in db.execute("SELECT pr FROM review_links WHERE agent=?", (active,))] == ["owner/repo#12"]
    post(f"agents/{archived}/links", {"remove": True, "id": link["id"]}, 409)
    post(links, {"remove": True, "id": link["id"]})
    post(pulls, {"remove": True, "pr": "owner/repo#12"})
    with host["open_db"](root) as db:
        assert not db.execute("SELECT * FROM review_links WHERE agent=?", (active,)).fetchall()
        assert not db.execute("SELECT * FROM task_links WHERE agent=?", (active,)).fetchall()
    post(f"agents/{active}/name", {"name": "oops"}, 404, "wrong")
    post(f"agents/{active}/name", {"name": "line\nbreak"}, 409)
    post(f"agents/{active}/name", {"name": "  新しい名前  "})
    post(f"agents/{active}/seen", {"revision": True}, 409)
    post(f"agents/{active}/seen", {"revision": 4})
    with host["open_db"](root) as db:
        assert db.execute("SELECT phase FROM agent_activity WHERE agent=?", (active,)).fetchone()[0] == "done"
    post(f"agents/{active}/seen", {"revision": 5})
    post(f"waits/{active}/clear")
    post(f"waits/{archived}/clear", status=409)
    post(f"notifications/{first}/dismiss")
    entries = [{"id": archived, "archived_at": 1}, {"id": missing, "archived_at": 1}]
    post("archive/hide-old", {"entries": entries}, 409)
    with host["open_db"](root) as db:
        assert not db.execute("SELECT * FROM agent_archive_hidden WHERE agent=?", (archived,)).fetchall()
        assert db.execute("SELECT title FROM agent_sessions WHERE id=?", (active,)).fetchone()[0] == "新しい名前"
        assert tuple(db.execute("SELECT phase,revision FROM agent_activity WHERE agent=?", (active,)).fetchone()) == ("idle", 6)
        assert [r[0] for r in db.execute("SELECT id FROM waits WHERE id IN (?,?)", (active, archived))] == [archived]
        assert [r[0] for r in db.execute("SELECT question FROM question_notices WHERE agent=? AND dismissed IS NULL",
                                        (active,))] == [other]
    post("notifications/all/dismiss")
    assert post("archive/hide-old", {"entries": entries[:1]}) == {"hidden": 1}
    post(f"agents/{archived}/archive-visibility", {"hidden": False, "archived_at": 2}, 409)
    post(f"agents/{archived}/archive-visibility", {"hidden": False, "archived_at": 1})
    with host["open_db"](root) as db:
        assert not db.execute("SELECT * FROM agent_archive_hidden WHERE agent=?", (archived,)).fetchall()
        assert not db.execute("SELECT * FROM question_notices WHERE dismissed IS NULL").fetchall()


verify_commands()


def verify_dismissals():
    config = root / ".config/collie"
    config.mkdir(parents=True, exist_ok=True)
    (config / "turn-briefs.json").write_text(json.dumps({"enabled": True, "decision_inbox": False, "sources": []}))
    transcript = root / ".claude/projects/example/excerpt.jsonl"
    transcript.parent.mkdir(parents=True)
    entries = [
        {"type": "user", "message": {"content": "Please check"}},
        {"type": "user", "message": {"content": " <system-reminder>internal"}},
        {"type": "user", "message": {"content": [{"type": "tool_result", "text": "secret"}]}},
        {"type": "user", "message": {"content": [{"type": "image"}]}},
        {"type": "assistant", "message": {"content": [
            {"type": "tool_use", "name": "Shell", "input": {"command": "echo  hello\n world"}},
            {"type": "text", "text": "確認 " * 2100}]}},
        {"type": "assistant", "isSidechain": True, "message": {"content": [{"type": "text", "text": "secret"}]}},
    ]
    transcript.write_text("fragment\n{invalid\n" + "\n".join(map(json.dumps, entries)))
    questions = [(str(i)*32, kind, key) for i, (kind, key) in enumerate([
        ("question", "manual:example"), ("approval", "approve:1"), ("reply", "reply:claude:brief:1"),
        ("reply", "reply:claude:2"), ("question", "tool:3")])]
    with host["open_db"](root) as db:
        db.execute("""INSERT INTO agent_sessions (id, provider, agent_id, session, block, cwd, title)
          VALUES ('example','claude','excerpt','example','b','/','Example')""")
        db.execute("""INSERT INTO turn_briefs (agent, reply, revision, standing, decisions, asks, written)
          VALUES ('example','reply',1,'Update','["ok"]','[]',10)""")
        for identity, kind, key in questions:
            db.execute("""INSERT INTO questions (id, agent, session, block, kind, event_key, body, created)
                VALUES (?, 'example', 'example', 'b', ?, ?, 'Check', ?)""", (identity, kind, key, now))
        db.execute("""INSERT INTO questions (id, agent, session, block, kind, event_key, body, created)
            VALUES (?, 'old', 's2', 'b2', 'question', 'archived', 'Check', ?)""", ("9"*32, now))
        for identity, _, _ in questions:
            host["hq_dismissals"].record(db, identity)
        def examples():
            return {row["question"]: {k:v for k,v in row.items() if k != "at"}
                    for row in host["hq_dismissals"].listed(db)}
        expected = examples()
        assert "Agent ran" in expected["2"*32]["turn"] and "secret" not in expected["2"*32]["turn"]
        assert expected["2"*32]["brief"]["settings"]["effort"] == "low"
        db.execute("DELETE FROM question_dismissals")
    post("questions/" + "9"*32 + "/resolve", status=409)
    for identity, _, _ in questions:
        post(f"questions/{identity}/resolve")
    transcript.unlink()
    post("questions/" + "2"*32 + "/resolve")
    with host["open_db"](root) as db:
        assert examples() == expected
        assert db.execute("SELECT count(*) FROM questions WHERE agent='example' AND resolved IS NULL").fetchone()[0] == 0


verify_dismissals()
