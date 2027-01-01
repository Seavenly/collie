"""Compare native upgrades to the legacy writer on disposable historical schemas."""
from pathlib import Path
import json
import re
import runpy
import sqlite3
import subprocess
import sys
import tempfile
from contextlib import closing

binary = Path(sys.argv[1]).resolve()
scripts = Path(__file__).resolve().parents[2] / "scripts"
sys.path.insert(0, str(scripts))
host = runpy.run_path(str(scripts / "reference/host.py"))
other = "deadbeef-0000-4000-8000-000000000000"


def seed(db, version):
    db.row_factory = sqlite3.Row
    if version < 3:
        db.executescript("""
          CREATE TABLE agent_sessions(id TEXT PRIMARY KEY, provider TEXT NOT NULL, agent_id TEXT NOT NULL,
            session TEXT NOT NULL, block TEXT NOT NULL, cwd TEXT NOT NULL, title TEXT NOT NULL,
            archived_at INTEGER, resume_ticket TEXT, ticket_at INTEGER, UNIQUE(provider,agent_id));
          CREATE TABLE questions(id TEXT PRIMARY KEY, session TEXT NOT NULL, block TEXT NOT NULL,
            event_key TEXT NOT NULL, body TEXT NOT NULL, created INTEGER NOT NULL, resolved INTEGER,
            kind TEXT NOT NULL DEFAULT 'question', UNIQUE(session,block,event_key));
          CREATE TABLE waits(session TEXT NOT NULL, block TEXT NOT NULL, note TEXT NOT NULL,
            until INTEGER NOT NULL, pr TEXT, PRIMARY KEY(session,block));
          CREATE TABLE reports(id TEXT PRIMARY KEY, session TEXT NOT NULL, block TEXT NOT NULL,
            UNIQUE(session,block));
          CREATE TABLE agent_archive_cleaned(agent TEXT PRIMARY KEY, archived_at INTEGER NOT NULL, result TEXT);
          CREATE TABLE question_notices(question TEXT PRIMARY KEY, agent TEXT, dismissed INTEGER);
          INSERT INTO waits VALUES('s','one','pending',123,'org/repo#1');
          INSERT INTO reports VALUES('report','s','shared');
          INSERT INTO question_notices VALUES('q',NULL,NULL);
        """)
    else:
        host["initialize_db"](db)
        if version < 5:
            for name, in db.execute("SELECT name FROM sqlite_schema WHERE type='trigger'").fetchall():
                db.execute(f'DROP TRIGGER "{name}"')
            for index in ("agent_sessions_live", "agent_sessions_archive_age",
                          "agent_sessions_archive_ticket", "review_links_by_agent"):
                db.execute(f'DROP INDEX "{index}"')
            db.execute("DROP TABLE archive_revision")
            db.execute("DROP TABLE task_cleanup_history")
        if version < 4:
            db.execute("DROP TABLE codex_turns")
        db.executescript("""
          DROP TABLE codex_subagents;
          DROP TABLE engineering_editions;
          DROP INDEX questions_recent_closed;
          ALTER TABLE agent_sessions DROP COLUMN launch_stamp;
          ALTER TABLE agent_sessions DROP COLUMN last_archived_at;
          ALTER TABLE conversation_opens DROP COLUMN background_job;
          ALTER TABLE brief_events DROP COLUMN publication;
          ALTER TABLE brief_runs DROP COLUMN ingest;
          ALTER TABLE turn_brief_jobs DROP COLUMN generation;
          ALTER TABLE turn_brief_jobs DROP COLUMN source_reply;
          ALTER TABLE turn_brief_jobs DROP COLUMN source_turn;
          INSERT INTO turn_brief_jobs VALUES('a','codex','agent','s','one','/log',17,20,NULL);
          INSERT INTO brief_events(id,title,body,level,at) VALUES('e','B','body','ok',5);
          INSERT INTO agent_activity VALUES('a','working','turn',1,2);
        """)
    db.executescript("""
      INSERT INTO agent_sessions(id,provider,agent_id,session,block,cwd,title,archived_at) VALUES
       ('a','codex','agent','s','one','/tmp','active',NULL),
       ('b','codex','second','s','shared','/tmp','old',7),
       ('c','claude','third','s','shared','/tmp','current',NULL);
      INSERT INTO agent_archive_cleaned VALUES('b',9,'{"progress":{"steps":[{"holding_folder":"/saved"}]}}');
    """)
    if version < 3:
        db.executemany("INSERT INTO questions VALUES(?,?,?,?,?,?,NULL,?)", [
            ("q","s","one","manual","manual",5,"question"),
            ("m","s","one",f"reply:claude:{other}:message","wrong owner",6,"reply"),
            ("p","s","free",f"codex-permission:{other}:event","pending",7,"approval"),
            ("n","s","free","codex:invalid:event","plain",8,"question"),
        ])
        if version:
            db.executescript("""
              ALTER TABLE waits ADD COLUMN id TEXT;
              UPDATE waits SET id = 'wait-id';
            """)
            host["hq_wait"].migrate(db)
        if version == 2:
            host["hq_task_attention"].migrate_conversation_attention(db)
    db.execute(f"PRAGMA user_version={version}")
    db.commit()


def snapshot(db):
    db.row_factory = sqlite3.Row
    assert db.execute("PRAGMA integrity_check").fetchone()[0] == "ok"
    objects = sorted(tuple(r) for r in db.execute(
        "SELECT type,name,tbl_name FROM sqlite_schema WHERE name NOT LIKE 'sqlite_%'"))
    data = {}
    for kind, table, _ in objects:
        if kind not in ("table", "view"):
            continue
        data[table + ".columns"] = sorted(tuple(r)[1:] for r in db.execute(f'PRAGMA table_info("{table}")'))
        rows = []
        for row in db.execute(f'SELECT * FROM "{table}"'):
            values = dict(row)
            for name, length in [("epoch",16), ("generation",32), ("id",32)]:
                if (table == "archive_revision" and name == "epoch"
                        or table == "turn_brief_jobs" and name == "generation"
                        or table in ("active_waits","waits") and name == "id" and values[name] != "wait-id"):
                    assert re.fullmatch(f"[0-9a-f]{{{length}}}", values[name])
                    values[name] = "generated"
            if values.get("id") == "m" and values.get("resolved"):
                values["resolved"] = "resolved"
            rows.append(sorted(values.items()))
        data[table] = sorted(rows, key=repr)
    return objects, data


def migrate(root, copies):
    env = dict(HOME=str(root), PATH=str(root / "empty"), COLLIE_SERVER_STATE=str(root))
    with closing(sqlite3.connect(root / "attention.sqlite3")) as db:
        children = [subprocess.Popen([binary, "dismissals", "--json"], env=env,
                                     stdout=subprocess.PIPE, stderr=subprocess.PIPE) for _ in range(copies)]
        for child in children:
            output, error = child.communicate(timeout=20)
            assert child.returncode == 0, error
        assert db.execute("PRAGMA user_version").fetchone()[0] == host["hq_schema"].VERSION
        return snapshot(db)


for version in range(host["hq_schema"].VERSION):
    with tempfile.TemporaryDirectory() as directory, closing(sqlite3.connect(":memory:")) as legacy:
        root = Path(directory)
        seed(legacy, version)
        with closing(sqlite3.connect(root / "attention.sqlite3")) as db:
            legacy.backup(db)
        file = root / "attention.sqlite3"
        before = file.read_bytes()
        checked = subprocess.run([binary, "check-upgrade", file],
                                 env=dict(HOME=directory, PATH=str(root / "empty")),
                                 capture_output=True, timeout=20)
        assert checked.returncode == 0, checked.stderr
        assert f"from schema {version} to {host['hq_schema'].VERSION}".encode() in checked.stdout and not checked.stderr
        assert file.read_bytes() == before and list(root.iterdir()) == [file]
        host["initialize_db"](legacy)
        objects, data = snapshot(legacy)
        actual_objects, actual = migrate(root, 6 if version in (0, 10) else 1)
        assert actual_objects == objects, (version, set(actual_objects) ^ set(objects))
        for name, rows in data.items():
            assert actual[name] == rows, (version, name, actual[name], rows)
        print("PASS upgrade", version, "to", host["hq_schema"].VERSION)


# A late index failure must roll back earlier ALTER, copy and DROP operations.
# A retry after the conflict is removed should be indistinguishable from first use.
with tempfile.TemporaryDirectory() as directory, closing(
        sqlite3.connect(Path(directory) / "attention.sqlite3")) as db:
    root = Path(directory)
    seed(db, 0)
    db.execute("CREATE TABLE questions_recent_closed (marker TEXT)")
    db.commit()
    before = list(db.iterdump())
    failed = subprocess.run([binary, "dismissals", "--json"],
                            env=dict(HOME=directory, PATH=str(root / "empty"), COLLIE_SERVER_STATE=directory),
                            capture_output=True, timeout=20)
    assert failed.returncode != 0 and b"questions_recent_closed" in failed.stderr, failed.stderr
    assert db.execute("PRAGMA user_version").fetchone()[0] == 0
    assert list(db.iterdump()) == before
    db.execute("DROP TABLE questions_recent_closed")
    db.commit()
    migrate(root, 1)
    print("PASS interrupted schema upgrade rolls back and can be retried")


# The native preflight sees committed WAL pages, refuses future schemas and
# never writes the application database, creates a missing file or prints rows.
with tempfile.TemporaryDirectory() as directory:
    root = Path(directory)
    database = root / "private workspace.sqlite3"
    def preflight(ok):
        result = subprocess.run([binary, "check-upgrade", database],
                                env=dict(HOME=directory, PATH=str(root / "empty")),
                                capture_output=True, timeout=20)
        assert (result.returncode == 0) == ok, result.stderr
        assert b"PRIVATE_MARKER" not in result.stdout + result.stderr
        return result.stdout
    preflight(False)
    assert not database.exists()
    with closing(sqlite3.connect(database)) as db:
        seed(db, 1)
        assert db.execute("PRAGMA journal_mode=WAL").fetchone()[0] == "wal"
        db.execute("PRAGMA wal_autocheckpoint=0")
        db.execute("UPDATE questions SET body='PRIVATE_MARKER'")
        db.commit()
        assert b"from schema 1 to 11" in preflight(True)
        db.execute("PRAGMA user_version=11")
        db.commit()
        # A current version stamp on the old tables must not pass the preview.
        preflight(False)
        db.execute("PRAGMA user_version=999")
        db.commit()
        preflight(False)
        assert db.execute("PRAGMA user_version").fetchone()[0] == 999
        assert db.execute("SELECT body FROM questions").fetchone()[0] == "PRIVATE_MARKER"
    print("PASS native upgrade preview respects committed WAL changes and refuses future schemas")


# A terminal hook may be the first writer after an upgrade, before the service
# is running. Its registration must commit once and remain readable on rollback.
with tempfile.TemporaryDirectory() as directory:
    root = Path(directory)
    database = root / "attention.sqlite3"
    with closing(sqlite3.connect(database)) as db:
        seed(db, 0)
    session = "session:00000000-0000-0000-0000-000000000001"
    block = "block:00000000-0000-0000-0000-000000000002"
    env = dict(HOME=directory, PATH=str(root / "empty"), COLLIE_SERVER_STATE=directory,
               REX_SESSION=session, REX_BLOCK=block, COLLIE_SERVER_TITLE="Recovered terminal")
    payload = dict(hook_event_name="SessionStart", source="startup", cwd=directory, session_id=other)
    result = subprocess.run([binary, "codex-hook"], env=env, cwd=root, input=json.dumps(payload),
                            text=True, capture_output=True, timeout=20)
    assert result.returncode == 0, result.stderr
    context = json.loads(result.stdout)["hookSpecificOutput"]
    assert context["hookEventName"] == "SessionStart"
    assert "collie ask --decision" in context["additionalContext"]
    with closing(sqlite3.connect(database)) as db:
        assert db.execute("PRAGMA user_version").fetchone()[0] == host["hq_schema"].VERSION
    with host["open_db"](root) as db:
        matches = db.execute("SELECT session,block,title FROM agent_sessions WHERE agent_id=?", (other,)).fetchall()
        assert [tuple(row) for row in matches] == [(session, block, "Recovered terminal")]
        assert db.execute("SELECT body FROM questions WHERE id='q'").fetchone()[0] == "manual"
    print("PASS offline hook migrates historical state before registration and survives rollback")
