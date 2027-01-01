"""Compare registration and worktree ownership against the standalone host."""
import json
from pathlib import Path
import shutil
import sqlite3
import subprocess
import sys
import tempfile
from uuid import uuid4

SERVER = str(Path(sys.argv[1]).resolve())
WORKER = str(Path(__file__).resolve().parents[2] / "scripts/reference/host.py")
SESSION = f"session:{uuid4()}"
BLOCK = f"block:{uuid4()}"
SECOND = f"block:{uuid4()}"
CLAUDE, CODEX = str(uuid4()), str(uuid4())


def compare(home, native, main, linked):
    home.mkdir()
    # Compare with the pre-inbox Python host in legacy mode.
    config = home / ".config/collie"
    config.mkdir(parents=True)
    (config / "turn-briefs.json").write_text('{"decision_inbox":false}')
    tools = home / "bin"
    tools.mkdir()
    (tools / "git").symlink_to(shutil.which("git"))
    # No Python on the native search path. Inherited repository variables
    # must not make the provider's working directory look like the main one.
    env = dict(HOME=str(home), PATH=str(tools), COLLIE_SERVER_STATE=str(home), PYTHONDONTWRITEBYTECODE="1",
               REX_SESSION=SESSION, REX_BLOCK=BLOCK, GIT_DIR=str(main / ".git"), GIT_WORK_TREE=str(main),
               COLLIE_SERVER_TITLE="Fixture task", RUNE_HQ_LAUNCH="0123456789abcdef")
    program = [SERVER] if native else [sys.executable, WORKER]
    db = sqlite3.connect(home / "attention.sqlite3")
    db.executescript((Path(__file__).resolve().parents[1] / "src/schema.sql").read_text())
    db.execute("INSERT INTO reports VALUES ('initial',?,?,NULL)", (SESSION, BLOCK))
    db.execute("INSERT INTO task_notes VALUES ('pin',NULL,?,?,'decided',NULL,'Keep it',1)", (SESSION, BLOCK))
    db.execute("INSERT INTO review_tasks VALUES ('review','org/repo#12','claude','',?,?,NULL,0,1)", (SESSION, BLOCK))
    db.execute("INSERT INTO review_launches VALUES ('org/repo#12','claude',?,?)", (SESSION, BLOCK))
    db.commit()

    def emit(provider, source="startup", path=linked, error=None, event="SessionStart", **parts):
        payload = dict(hook_event_name=event, source=source, cwd=str(path),
                       session_id=parts.pop("session_id", CLAUDE if provider == "claude" else CODEX), **parts)
        result = subprocess.run([*program, f"{provider}-hook"], env=env, cwd=home, text=True,
                                input=json.dumps(payload), capture_output=True, timeout=8)
        if error:
            assert result.returncode and error in result.stderr, result
        else:
            assert result.returncode == 0, result.stderr
            assert result.stdout == ("{}\n" if provider == "codex" else "")

    def rows(query):
        return db.execute(query).fetchall()

    env["COLLIE_SERVER_REVIEW"] = "Org/Repo#12"
    emit("claude", path=linked / "subfolder")
    del env["COLLIE_SERVER_REVIEW"]
    original, = rows("SELECT id FROM agent_sessions")[0]
    assert rows("SELECT agent FROM reports") == rows("SELECT agent FROM task_notes") == [(original,)]
    assert rows("SELECT agent FROM review_tasks") == [(original,)]
    assert not rows("SELECT * FROM review_launches")
    assert rows("SELECT pr,agent FROM review_links") == [("org/repo#12", original)]
    assert rows("SELECT agent,branch FROM task_worktree_assignments") == [(original, "feature")]
    snapshot = rows("SELECT title,main_checkout,checkout_root,checkout_identity,worktree_stamp,review_pr,launch_stamp FROM agent_sessions")
    assert snapshot[0][1:3] == (str(main), str(linked)), snapshot
    assert snapshot[0][-1] == "0123456789abcdef"
    # Claude's background worker inherits the parent terminal and launch stamp.
    # A fresh job and its spare must not replace the interactive conversation.
    env["CLAUDE_CODE_SESSION_KIND"] = "bg"
    for source in ("resume", "startup"):
        emit("claude", source=source, session_id=str(uuid4()))
    del env["CLAUDE_CODE_SESSION_KIND"]
    assert rows("SELECT agent_id,archived_at FROM agent_sessions") == [(CLAUDE, None)]
    env["PATH"] = "/missing"
    emit("claude", path=linked / "subfolder")
    assert rows("SELECT title,main_checkout,checkout_root,checkout_identity,worktree_stamp,review_pr,launch_stamp FROM agent_sessions") == snapshot
    env["PATH"] = str(tools)
    emit("claude", event="PermissionRequest", tool_name="Bash", tool_input={"command": "fixture"})
    marker = home / "claude-permissions" / f"{SESSION}_{BLOCK}"
    assert marker.is_file()
    db.execute("INSERT INTO agent_activity VALUES(?, 'done',NULL,4,1)", (original,))
    db.execute("UPDATE agent_sessions SET title='Custom',title_user_set=1,window_position=8")
    db.execute("INSERT INTO task_cleanups VALUES('claim',?,?,?,'{}',NULL)", (original,SESSION,BLOCK))
    db.commit()
    emit("codex", error="conversation is finishing cleanup")
    db.execute("UPDATE task_cleanups SET agent=NULL,record=?", (json.dumps(dict(protected_worktrees=[str(linked)])),))
    db.commit()
    emit("codex", error="worktree is finishing cleanup")
    assert marker.is_file() and rows("SELECT agent_id,archived_at FROM agent_sessions") == [(CLAUDE, None)]
    db.execute("UPDATE task_cleanups SET completed=1")
    db.commit()
    emit("codex", source="compact")
    assert rows("SELECT agent_id FROM agent_sessions") == [(CLAUDE,)]
    emit("codex")
    assert not marker.exists() and not rows("SELECT id FROM questions WHERE resolved IS NULL")
    assert rows("SELECT agent_id FROM agent_sessions WHERE archived_at IS NULL") == [(CODEX,)]
    assert rows("SELECT agent_id FROM agent_sessions JOIN task_worktree_assignments ON agent=id") == [(CODEX,)]
    assert rows("SELECT agent FROM reports") == [(original,)]
    env["REX_BLOCK"] = SECOND
    emit("claude", source="resume", path=main, transcript_path=str(home / "thread.jsonl"))
    assert rows("SELECT id,title,window_position FROM agent_sessions WHERE provider='claude'") == [(original,"Custom",None)]
    assert rows("SELECT phase,revision FROM agent_activity") == [("done",4)]
    assert rows("SELECT agent,revision,block FROM turn_brief_jobs") == [(original,4,SECOND)]
    for table in ("reports", "task_notes", "questions"):
        assert rows(f"SELECT block FROM {table}") == [(SECOND,)]
    snapshot += rows("SELECT provider,block,checkout_root,main_checkout,checkout_identity,worktree_stamp FROM agent_sessions ORDER BY provider")
    def cli(*args, detached=False, fail=False):
        environment = {k:v for k,v in env.items() if not detached or not k.startswith("REX_")}
        result = subprocess.run([*program, *args], text=True, capture_output=True, env=environment, timeout=5)
        assert bool(result.returncode) == fail, result
        return result.stdout

    target = ["--conversation", CODEX]
    url = "https://example.org/issue?x=1#details"
    cli("rename", "  Important task  ", *target, detached=True)
    cli("rename", "bad\nname", *target, detached=True, fail=True)
    assert rows("SELECT title FROM agent_sessions WHERE provider='codex'") == [("Important task",)]
    cli("link", url, *target, detached=True)
    cli("link", url, "--label", " Task  notes ", *target, detached=True)
    assert cli("links") == ""
    assert cli("links", *target, detached=True) == f"Task notes\t{url}\n"
    cli("link", url, "--remove", fail=True)
    cli("link", url, "--remove", *target, detached=True)
    assert cli("links", *target, detached=True) == ""
    cli("link-pr", "https://github.com/Org/Repo/pull/11", "--review", *target, detached=True)
    assert rows("SELECT review_pr FROM agent_sessions WHERE provider='codex'") == [("org/repo#11",)]
    cli("link-pr", "org/repo#11", "--remove", *target, detached=True)
    assert rows("SELECT review_pr FROM agent_sessions WHERE provider='codex'") == [(None,)]
    cli("link-pr", "org/repo#12", "--remove")
    assert not rows("SELECT 1 FROM review_links")
    db.close()
    return snapshot


with tempfile.TemporaryDirectory() as tmp:
    root = Path(tmp).resolve()
    main, linked = root / "main repo", root / "linked checkout"
    for command in (["init", "-q", str(main)],
                    ["-C", str(main), "-c", "user.name=Fixture", "-c", "user.email=fixture@example.invalid",
                     "commit", "--allow-empty", "-qm", "fixture"],
                    ["-C", str(main), "worktree", "add", "-qb", "feature", str(linked)]):
        subprocess.run(["git", *command], check=True, env=dict(HOME=str(root), PATH="/usr/bin:/bin", GIT_CONFIG_NOSYSTEM="1"))
    (linked / "subfolder").mkdir()
    expected = compare(root / "legacy", False, main, linked)
    actual = compare(root / "native", True, main, linked)
    assert actual == expected, (actual, expected)


def prompt_links(home):
    """Use the real Python feed cache, with no Python available to Rust hooks."""
    home.mkdir()
    env = dict(HOME=str(home), PATH="/missing", RUNE_REX_HQ_STATE=str(home),
               REX_SESSION=SESSION, REX_BLOCK=BLOCK, PYTHONDONTWRITEBYTECODE="1")
    config = home / ".config/collie"
    config.mkdir(parents=True)
    (config / "review.json").write_text(json.dumps({
        "repositories": ["Org/Repo", "org/repo", "org/other"],
        "teams": ["Org/Team"], "ignored_authors": ["Auto[bot]"],
        "bot_gate": {"repositories": ["org/repo"], "review_labels": ["🔍 Straße", "needs, review"]},
    }))
    subprocess.run([sys.executable, "-c", """
import hq_review
from pathlib import Path
settings = hq_review.config()
hq_review.save_feed_cache(Path.home() / 'review-feed.json', settings.feed_key(), 1, 1,
    {'org/repo': [{'number': 7, 'updated': 'now'}]}, [], {},
    {'else/repo#9': {'key': 'else/repo#9', 'updated': 'now'}})
"""], cwd=Path(WORKER).parent, check=True, env=env)

    def emit(turn, prompt, *, replay=False):
        payload = dict(hook_event_name="UserPromptSubmit", session_id=CODEX, cwd=str(home),
                       turn_id=turn, prompt=prompt)
        output = subprocess.check_output([SERVER, "codex-hook"], env=env, input=json.dumps(payload), text=True)
        if replay:
            assert json.loads(output) == {}  # Duplicate turn
        else:
            assert "collie ask --decision" in json.loads(output)["hookSpecificOutput"]["additionalContext"]

    emit("implicit", "No explicit SessionStart before this prompt")
    with sqlite3.connect(home / "attention.sqlite3") as db:
        def role():
            return db.execute("SELECT review_pr FROM agent_sessions").fetchone()[0]

        (agent,) = db.execute("SELECT id FROM agent_sessions").fetchone()
        db.execute("INSERT INTO waits(session,block,note,until,id,pr,agent) VALUES(?,?,'',0,'wait','other/repo#7',?)",
                   (SESSION, BLOCK, agent))
        db.commit()
        emit("ambiguous", "/review-flow #7")
        assert role() is None
        db.execute("DELETE FROM waits")
        db.commit()
        emit("unique", "/review-flow #7 --depth=quick")
        assert role() == "org/repo#7"
        emit("linked", "/monitor-pr 9")
        assert role() == "else/repo#9"
        emit("linked", "/review-flow org/other#3", replay=True)
        assert role() == "else/repo#9"
        for i, prompt in enumerate((
            "/review-flow #7 #8", " /review-flow org/repo#7", "/review-flow #7 --focus",
            "/monitor-pr https://github.com.example.test/org/repo/pull/7",
            "/monitor-pr org/repo#2147483648", "/monitor-pr --repo org/other org/repo#7",
            "/review-flow org/repo#7\nextra text", "/review-flow #7 --depth --focus x",
        )):
            emit(f"invalid-{i}", prompt)
            assert role() == "else/repo#9"
        emit("quoted", """/review-flow --repo "Org/Other" #22 --depth=quick --focus 'check this'""")
        assert role() == "org/other#22"
        emit("walk", "Walk me through PR <https://github.com/org/repo/pull/1>. Start here.")
        assert role() == "org/repo#1"
        (config / "review.json").write_text("{}")
        emit("stale", "/review-flow #7")
        assert role() == "org/repo#1"
        assert set(db.execute("SELECT pr FROM review_links")) == {
            ("org/repo#7",), ("else/repo#9",), ("org/other#22",), ("org/repo#1",)}


with tempfile.TemporaryDirectory() as tmp:
    prompt_links(Path(tmp) / "test")


def handoffs(home):
    home.mkdir()
    config = home / ".config/collie"
    config.mkdir(parents=True)
    settings = config / "turn-briefs.json"
    env = dict(HOME=str(home), PATH="/usr/bin:/bin", COLLIE_SERVER_STATE=str(home),
               REX_SESSION=SESSION, REX_BLOCK=BLOCK)
    for provider, identity in [("codex", CODEX), ("claude", CLAUDE)]:
        env["REX_BLOCK"] = f"block:{uuid4()}"

        def run(*args, payload=None):
            return subprocess.run([SERVER, *args], env=env, cwd=home, check=True, timeout=10,
                                  text=True, input=json.dumps(payload), capture_output=True).stdout

        event = dict(hook_event_name="SessionStart", source="startup", session_id=identity, cwd=str(home))
        settings.write_text('{"enabled":false}')
        assert "collie ask --decision" in run(provider + "-hook", payload=event)
        settings.write_text('{"agent_handoffs":true,"enabled":false,"decision_inbox":false}')
        response = json.loads(run(provider + "-hook", payload=event))["hookSpecificOutput"]
        assert response["hookEventName"] == "SessionStart"
        assert "collie inspect" in response["additionalContext"]
        assert "collie workflow skill" in response["additionalContext"]
        assert "collie retro skill" in response["additionalContext"]
        for kind in ("review", "feature", "epic", "research"):
            assert f"trail-{kind}" in response["additionalContext"]
            assert f"flock-{kind}" not in response["additionalContext"]
        assert "collie update-task" in response["additionalContext"]
        assert "ask --decision" not in response["additionalContext"]
        assert json.loads(run(provider + "-hook", payload=dict(event, source="compact")))["hookSpecificOutput"] == response
        run("update-task", "Preserve the goal", "--decision", "Keep the worker disabled")
        with sqlite3.connect(home / "attention.sqlite3") as db:
            db.execute("""INSERT INTO turn_briefs SELECT agent,'reply',1,'Tests passed','[]','[]',
                          updated+10,NULL FROM agent_standing WHERE agent IN
                          (SELECT id FROM agent_sessions WHERE agent_id=?)""", (identity,))
        standing = json.loads(run("session", identity, "--json"))["where_it_stands"]
        assert standing["summary"] == "Tests passed"
        assert standing["handoff"]["summary"] == "Preserve the goal"
        assert standing["handoff"]["decisions"] == ["Keep the worker disabled"]
        assert run(provider + "-hook", payload=dict(event, source="fork")) == ("{}\n" if provider == "codex" else "")
        settings.write_text('{"agent_handoffs":false,"decision_inbox":false}')
        assert run(provider + "-hook", payload=dict(event, source="compact")) == ("{}\n" if provider == "codex" else "")
        assert run(provider + "-hook", payload=event) == ("{}\n" if provider == "codex" else "")


with tempfile.TemporaryDirectory() as tmp:
    handoffs(Path(tmp).resolve() / "handoffs")
