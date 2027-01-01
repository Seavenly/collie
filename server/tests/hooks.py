"""Check both transition directions with the Python hook as the compatibility oracle."""
import json
from pathlib import Path
import sqlite3
import subprocess
import sys
import tempfile
from uuid import uuid4

SERVER = str(Path(sys.argv[1]).resolve())
WORKER = str(Path(__file__).resolve().parents[2] / "scripts/reference/host.py")


# Codex still expects an acknowledgement outside Rex. Drain large inputs
# without starting the legacy worker or opening the user's workspace.
with tempfile.TemporaryDirectory() as tmp:
    detached = subprocess.run([SERVER, "codex-hook"], input=json.dumps({"output": "a" * (8 * 1024**2)}),
                              env=dict(HOME=tmp, COLLIE_SERVER_STATE=tmp, PATH="/missing"),
                              capture_output=True, text=True, timeout=5, check=True)
    assert detached.stdout == "{}\n" and not detached.stderr
    assert not list(Path(tmp).iterdir())


# Reject invalid input before opening state. Missing IDs on non-start events
# are ignored, as in the provider hooks used by pre-upgrade sessions.
with tempfile.TemporaryDirectory() as tmp:
    env = dict(HOME=tmp, PATH="/missing", COLLIE_SERVER_STATE=tmp,
               REX_SESSION=f"session:{uuid4()}", REX_BLOCK=f"block:{uuid4()}")
    for provider in ("codex", "claude"):
        for payload, accepted in [
            ('{"hook_event_name":"Stop"}', True),
            ('{"hook_event_name":"Stop","session_id":"bad"}', provider == "claude"),
            ('{"hook_event_name":"SessionStart"}', False),
            ('{"session_id":"private-value",', False),
            ('{"hook_event_name":"PermissionRequest","tool_input":1e500}', False),
        ]:
            result = subprocess.run([SERVER, f"{provider}-hook"], env=env, input=payload,
                                    text=True, capture_output=True, timeout=5)
            assert (result.returncode == 0) == accepted, result.stderr
            assert result.stdout == ("{}\n" if accepted and provider == "codex" else "")
            assert "private-value" not in result.stderr and "os error" not in result.stderr
    assert not list(Path(tmp).iterdir())


def check(root, provider):
    config = root / ".config/collie"
    config.mkdir(parents=True)
    (config / "turn-briefs.json").write_text('{"decision_inbox":false}')
    env = dict(HOME=str(root), PATH="/missing", COLLIE_SERVER_STATE=str(root), PYTHONDONTWRITEBYTECODE="1",
               REX_SESSION=f"session:{uuid4()}", REX_BLOCK=f"block:{uuid4()}")
    session = str(uuid4())
    task = uuid4().hex

    def emit(native, event, tool, arguments, **extra):
        payload = dict(hook_event_name=event, tool_name=tool, tool_input=arguments,
                       cwd=str(root), turn_id=extra.pop("turn_id", "primary"), session_id=session, **extra)
        # No Python executable on PATH for the Rust command. An unexpected
        # fallback should fail rather than make a parity assertion vacuous.
        program = [SERVER] if native else [sys.executable, WORKER]
        output = subprocess.run([*program, f"{provider}-hook"], env=env, input=json.dumps(payload),
                                text=True, capture_output=True, check=True, timeout=5)
        assert output.stdout == ("{}\n" if provider == "codex" else "")
        assert not output.stderr

    emit(True, "UnrecognizedEvent", None, None)
    args = {"é": ["private 🐕", None, {"other": True}], "a": "\n\t\x7f", "key": 17}
    args["measurements"] = [1.0, -0.0, 0.0001, 0.000099, -1e-5, 1e-6, 1e-9, 1e-10, 1e15,
                            1e16, 1e22, 1.2345678901234567, 5e-324, sys.float_info.max]
    args["nested"] = [{"id": 2**80 + 1, "negative": -(2**100), "text": "18446744073709551616"}]
    emit(True, "PermissionRequest", "mcp__private", args)
    db = sqlite3.connect(root / "attention.sqlite3")
    pending = db.execute("SELECT pending_owner,body FROM questions").fetchall()
    assert pending == [(f"{provider}:{session}", f"Approve mcp__private in the {provider.title()} terminal.")]
    adjacent = dict(args, nested=[dict(args["nested"][0], id=2**80)])
    emit(True, "PostToolUse", "mcp__private", adjacent)
    assert db.execute("SELECT pending_owner,body FROM questions WHERE resolved IS NULL").fetchall() == pending
    emit(False, "PostToolUse", "mcp__private", args)
    assert not db.execute("SELECT 1 FROM questions WHERE resolved IS NULL").fetchall()
    db.execute("INSERT INTO agent_sessions(id,provider,agent_id,session,block,cwd,title) VALUES(?,?,?,?,?,?,?)",
               (task, provider, session, env["REX_SESSION"], env["REX_BLOCK"], str(root), "Test"))
    db.commit()
    emit(False, "PermissionRequest", "mcp__private", args)
    emit(True, "PermissionRequest", "mcp__private", dict(reversed(list(args.items()))))
    assert db.execute("SELECT agent FROM questions WHERE resolved IS NULL").fetchall() == [(task,)]
    emit(True, "PostToolUse", "mcp__private", args)
    assert not db.execute("SELECT 1 FROM questions WHERE resolved IS NULL").fetchall()
    assert "private 🐕" not in "".join(db.iterdump())
    if provider == "codex":
        emit(True, "PermissionRequest", "Bash", {"command": "echo ok", "metadata": 2**80})
        assert db.execute("SELECT count(*) FROM questions WHERE resolved IS NULL").fetchone() == (1,)
        emit(False, "PostToolUse", "Bash", {"command": "echo ok"})
        assert not db.execute("SELECT 1 FROM questions WHERE resolved IS NULL").fetchall()
    tool = "AskUserQuestion" if provider == "claude" else "request_user_input"
    prompts = {"questions": [{"question": " Choose café ", "options": [{"label": "A (Recommended)"}]},
                             {"question": "Secret?", "isSecret": True, "options": [{"label": "sensitive"}]}]}
    for native in (True, False):
        call = str(uuid4())
        emit(native, "PreToolUse", tool, prompts, tool_use_id=call)
        emit(not native, "PreToolUse", tool, prompts, tool_use_id=call)
        row, = db.execute("SELECT body,value FROM questions JOIN question_details ON question=id WHERE resolved IS NULL")
        assert row[0] == "Choose café\nSecret?"
        assert json.loads(row[1]) == {"context": "", "groups": [{"heading": "Choose café", "options": [
            {"label": "A", "text": "", "recommended": True}]}]}
        emit(not native, "PostToolUse", tool, prompts, tool_use_id=call)
        assert not db.execute("SELECT 1 FROM questions WHERE resolved IS NULL").fetchall()
    emit(True, "PostToolUse", "Bash", {"command": "gh pr create"}, tool_response={
        "stdout": "https://github.com/Org/Repo/pull/4\nsee https://github.com/Org/Repo/pull/2"})
    assert db.execute("SELECT agent,pr FROM review_links").fetchall() == [(task, "org/repo#4")]
    # A tool can emit a long build log before printing the PR address.
    # Exercise the whole pipe and verify the final line reaches Rust.
    emit(True, "PostToolUse", "Bash", {"command": "gh pr create"}, tool_response={
        "stdout": "x" * (8 * 1024**2) + "\nhttps://github.com/Org/Repo/pull/5"})
    assert db.execute("SELECT agent,pr FROM review_links ORDER BY pr").fetchall() == [
        (task, "org/repo#4"), (task, "org/repo#5")]
    path = root / "A preview.HTML"
    path.touch()
    if provider == "claude":
        emit(True, "PostToolUse", "Write", {"file_path": path.name})
    else:
        emit(True, "PostToolUse", "apply_patch", {"command": f"*** Add File: {path.name}\n*** End Patch"})
    assert db.execute("SELECT agent,path FROM task_pages").fetchall() == [(task, str(path.resolve()))]
    if provider == "codex":
        db.execute("INSERT INTO agent_activity VALUES(?, 'working', 'parent', 1, 1)", (task,))
        db.commit()
        first, second = str(uuid4()), str(uuid4())
        for child in (first, second):
            emit(True, "SubagentStart", None, None, agent_id=child)
            emit(False, "UserPromptSubmit", None, None, agent_id=child)
        emit(True, "UserPromptSubmit", None, None, agent_id=first, turn_id="next")
        for child in (first, second, None):
            emit(True, "PreToolUse", "request_user_input_async", {"questions": [{"title": child or "root"}]},
                 tool_use_id="shared", agent_id=child)
        emit(True, "SubagentStop", None, None, agent_id=first)
        emit(True, "SubagentStart", None, None, agent_id=first)
        emit(True, "PreToolUse", "request_user_input", prompts, tool_use_id="late", agent_id=first)
        emit(True, "Stop", None, None, agent_id=second)
        assert set(db.execute("SELECT body FROM questions WHERE resolved IS NULL")) == {(second,), ("root",)}
        assert sorted(db.execute("SELECT returned FROM codex_subagents WHERE child=?", (first,))) == [(0,), (1,)]
        emit(False, "SubagentStop", None, None, agent_id=second)
        emit(True, "SubagentStop", None, None, agent_id=first, turn_id="next")
        assert list(db.execute("SELECT body FROM questions WHERE resolved IS NULL")) == [("root",)]
        assert db.execute("SELECT sum(returned) FROM codex_subagents").fetchone() == (3,)
        assert db.execute("SELECT phase FROM agent_activity").fetchone() == ("working",)
        emit(True, "PostToolUse", "request_user_input_async", {}, tool_use_id="shared")
        assert list(db.execute("SELECT body FROM questions WHERE resolved IS NULL")) == [("root",)]
        db.execute("UPDATE questions SET resolved=1")
    # Begin and interrupt an existing conversation offline. A replay must
    # neither advance its revision nor replace the first prompt excerpt.
    db.execute("DELETE FROM agent_activity")
    db.execute("CREATE TABLE push_previews(agent TEXT PRIMARY KEY, revision INTEGER, prompt TEXT, reply TEXT, updated INTEGER)")
    db.execute("UPDATE agent_sessions SET title_auto=1")
    db.commit()
    transcript = root / "thread.jsonl"
    if provider == "codex":
        (root / ".codex").mkdir()
        index = root / ".codex/session_index.jsonl"
        index.write_text(json.dumps(dict(id=session, thread_name=" Provider  suggestion ")))
    else:
        transcript.write_text(json.dumps({"type": "ai-title", "aiTitle": " Provider  suggestion "}))
    for prompt in ("  private  fixture\n" + "é" * 2048, "wrong"):
        emit(True, "UserPromptSubmit", None, None, prompt=prompt, transcript_path=str(transcript))
    assert db.execute("SELECT phase,revision FROM agent_activity").fetchone() == ("working", 1)
    assert db.execute("SELECT revision,prompt FROM push_previews").fetchone() == (2, ("private fixture " + "é"*200)[:160])
    assert db.execute("SELECT title FROM agent_sessions").fetchone() == ("Provider suggestion",)
    db.execute("UPDATE agent_sessions SET title='Local', title_user_set=1, title_auto=0")
    db.commit()
    end = "Interrupt" if provider == "codex" else "SessionEnd"
    if provider == "codex":
        emit(True, end, None, None, turn_id="older")
        assert db.execute("SELECT phase FROM agent_activity").fetchone() == ("working",)
    else:
        transcript.write_text(json.dumps({"type": "custom-title", "customTitle": "First observed"}))
    emit(True, end, None, None)
    assert db.execute("SELECT phase,revision FROM agent_activity").fetchone() == ("idle", 2)
    emit(True, "UserPromptSubmit", None, None, transcript_path=str(transcript), turn_id="second")
    assert db.execute("SELECT title FROM agent_sessions").fetchone() == ("Local",)
    if provider == "claude":
        emit(True, end, None, None)
        transcript.write_text(json.dumps({"type": "custom-title", "customTitle": "Later rename"}))
        emit(True, "UserPromptSubmit", None, None, transcript_path=str(transcript))
        assert db.execute("SELECT title FROM agent_sessions").fetchone() == ("Later rename",)
    if provider == "codex":
        before = db.execute("SELECT count(*) FROM codex_turns").fetchone()
        emit(True, "UserPromptSubmit", None, None, turn_id=None)
        emit(True, "UserPromptSubmit", None, None, turn_id="")
        assert db.execute("SELECT phase,turn,revision FROM agent_activity").fetchone() == ("working", None, 4)
        assert db.execute("SELECT count(*) FROM codex_turns").fetchone() == before
    db.execute("UPDATE agent_sessions SET archived_at=1")
    db.commit()
    emit(True, "PermissionRequest", "Bash", {"command": "stale"})
    assert not db.execute("SELECT 1 FROM questions WHERE resolved IS NULL").fetchall()
    db.close()


for name in ("codex", "claude"):
    with tempfile.TemporaryDirectory() as tmp:
        check(Path(tmp), name)


def hidden_threads(root):
    """Codex writes a session's title from a second thread it never saves. That thread
    reports the same terminal but no transcript, and must not take the terminal over."""
    address = dict(REX_SESSION=f"session:{uuid4()}", REX_BLOCK=f"block:{uuid4()}")
    real, hidden = str(uuid4()), str(uuid4())
    transcript = root / "rollout.jsonl"
    transcript.touch()

    def run(native):
        home = root / ("rust" if native else "python")
        home.mkdir()
        env = dict(HOME=str(home), PATH="/missing", COLLIE_SERVER_STATE=str(home), PYTHONDONTWRITEBYTECODE="1",
                   **address)
        program = [SERVER] if native else [sys.executable, WORKER]
        if not native:
            with sqlite3.connect(home / "attention.sqlite3") as db:
                db.executescript((Path(__file__).resolve().parents[1] / "src/schema.sql").read_text())

        def emit(session, event, path, **extra):
            payload = dict(hook_event_name=event, session_id=session, cwd=str(root), transcript_path=path,
                           permission_mode="bypassPermissions", **extra)
            subprocess.run([*program, "codex-hook"], env=env, input=json.dumps(payload), text=True,
                           check=True, timeout=5, stdout=subprocess.DEVNULL)

        emit(real, "SessionStart", str(transcript), source="startup")
        emit(real, "UserPromptSubmit", str(transcript), turn_id="real-turn", prompt="Fix the build")
        emit(hidden, "SessionStart", None, source="startup")
        emit(hidden, "UserPromptSubmit", None, turn_id="title-turn",
             prompt="Generate a concise, single-line task title")
        emit(hidden, "Stop", None, turn_id="title-turn", last_assistant_message="Fix the build",
             stop_hook_active=False)
        db = sqlite3.connect(home / "attention.sqlite3")
        owners = db.execute("SELECT agent_id, archived_at FROM agent_sessions").fetchall()
        phase = db.execute("SELECT phase FROM agent_activity").fetchall()
        db.close()
        return owners, phase

    for native in (True, False):
        owners, phase = run(native)
        assert owners == [(real, None)], ("native" if native else "python", owners)
        assert phase == [("working",)], ("native" if native else "python", phase)


with tempfile.TemporaryDirectory() as tmp:
    hidden_threads(Path(tmp))


def reply_parity(root, provider):
    session = str(uuid4())
    agent = uuid4().hex
    transcript = root / "thread.jsonl"
    source = root / "reply with spaces.htm"
    source.touch()
    cases = [
        "Fixed it.\n\nShould I open the PR now? Or do you want to look first?",
        "Earlier: Why did this fail?\n\nIt is fixed.\n\n**Want me to merge it?**",
        "Earlier: Why did this fail?\n\n## Calls for you\n- Pick a branch\n\n### Next\n\n**Want me to merge it?**",
        "Documentation [here](https://example.com/a?b=c).\n\n> Reply in a quote?\n\n"
        "\x60\x60\x60text\nWhich fixture should I use?\n\x60\x60\x60\n\nRun \x60npm test\x60?",
        "https://example.com/a?key=value\n\n**Decisions I made:**\n- Deploy the change",
        "Two calls for you:\n\n- **K1: Cache policy**\n  - Another option?\n"
        "→ Keep it as built. More context.\n\n- **K2: Eviction**: LRU or oldest?",
        "- Should I push it? Do you want to wait?\n- **Q2** Which branch?",
        " ".join(f"Should I choose option {n}?" for n in range(9)),
        "❓ **Q1: Straße wählen?**\nRecommendation: Über die Brücke.\n\n❓ Q1: Straße wählen?",
        "❓ Do you want STRASSE?\n\n❔ Do you want Straße?",
        f"Here is [the report]({source.as_uri()}).\n\nIs this ready for review?",
        "**Summary**\n- " + "Fairly long overview with accents á " * 1200 + "\n\nReady to proceed?",
        "❓ Q1: Keep this?\n→ Yes.\n" + "".join(f"❓ Q{i}: Pick one?\n" for i in range(2, 9)) + "❓ Q1: Keep this?",
        "No more work.\n\n- Changed? Yes.\n\n## Next\n\nWhich do you prefer?",
    ]
    address = dict(REX_SESSION=f"session:{uuid4()}", REX_BLOCK=f"block:{uuid4()}")

    def run(native):
        home = root / ("rust" if native else "python")
        config = home / ".config/collie"
        config.mkdir(parents=True)
        (config / "turn-briefs.json").write_text(json.dumps(dict(enabled=True, decision_inbox=False, sources=["codex", "claude"])))
        env = dict(HOME=str(home), PATH="/missing", COLLIE_SERVER_STATE=str(home), PYTHONDONTWRITEBYTECODE="1",
                   **address)
        program = [SERVER] if native else [sys.executable, WORKER]
        with sqlite3.connect(home / "attention.sqlite3") as db:
            db.executescript((Path(__file__).resolve().parents[1] / "src/schema.sql").read_text())
            db.execute("INSERT INTO agent_sessions(id,provider,agent_id,session,block,cwd,title) VALUES(?,?,?,?,?,?,?)",
                       (agent, provider, session, env["REX_SESSION"], env["REX_BLOCK"], str(root), "Test"))
            db.execute("CREATE TABLE push_previews(agent TEXT PRIMARY KEY,revision INTEGER,prompt TEXT,reply TEXT,updated INTEGER)")
            db.commit()
            for index, reply in enumerate(cases):
                for event in ("UserPromptSubmit", "Stop", "Stop"):
                    payload = dict(session_id=session, turn_id=str(index), hook_event_name=event,
                                   transcript_path=str(transcript), prompt="Initial prompt", last_assistant_message=reply)
                    subprocess.run([*program, f"{provider}-hook"], env=env, input=json.dumps(payload), text=True,
                                   check=True, timeout=5, stdout=subprocess.DEVNULL)
                yield (
                    db.execute("SELECT phase,revision,turn FROM agent_activity").fetchall(),
                    db.execute("SELECT summary FROM agent_last_reply").fetchall(),
                    db.execute("SELECT revision,prompt,reply FROM push_previews").fetchall(),
                    [(key, body, json.loads(details) if details else None) for key, body, details in db.execute(
                        "SELECT event_key,body,value FROM questions LEFT JOIN question_details ON question=id "
                        "WHERE resolved IS NULL ORDER BY questions.rowid")],
                    db.execute("SELECT path FROM task_pages").fetchall(),
                    db.execute("SELECT transcript,revision,source_turn,source_reply FROM turn_brief_jobs").fetchall(),
                )

    for i, (legacy, rust) in enumerate(zip(run(False), run(True), strict=True)):
        for column, (expected, actual) in enumerate(zip(legacy, rust, strict=True)):
            assert expected == actual, (provider, i, column, str(expected)[:600], str(actual)[:600])


for name in ("claude", "codex"):
    with tempfile.TemporaryDirectory() as tmp:
        reply_parity(Path(tmp), name)
