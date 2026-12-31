"""Exercise the authenticated Chat API against disposable provider homes."""

from concurrent.futures import ThreadPoolExecutor
import http.client
import json
import sqlite3
import subprocess
import sys
import time
import uuid
import zlib
from pathlib import Path

root = Path.home()
token = (root / "token").read_text().strip()
db = sqlite3.connect(root / "attention.sqlite3")


def read(agent, query="", auth=token, status=200, find="", plain=False, compact=False, wait=False):
    conn = http.client.HTTPConnection(sys.argv[1], timeout=6)
    conn.request(
        "GET",
        f"/v1/agents/{agent}/chat{query}",
        headers={"Authorization": f"Bearer {auth}", "collie-chat-find": find,
                 "collie-chat-compact": str(int(compact)), "collie-chat-wait": str(int(wait))},
    )
    response = conn.getresponse()
    raw = response.read()
    conn.close()
    assert response.status == status, (response.status, status, raw[:100])
    if status == 200:
        assert response.getheader("Cache-Control") == "no-store"
        assert b"hidden-input" not in raw
        return raw.decode() if plain else json.loads(raw)


def user_record(provider, session, *texts):
    if provider == "claude":
        return {
            "type": "user",
            "sessionId": session,
            "message": {"content": "\n".join(texts)},
        }
    return {
        "type": "response_item",
        "payload": {
            "type": "message",
            "role": "user",
            "content": [{"type": "input_text", "text": text} for text in texts],
        },
    }


def permission(agent, action, question="", status=200):
    conn = http.client.HTTPConnection(sys.argv[1], timeout=6)
    conn.request(
        "POST",
        "/v1/chat/permission",
        json.dumps({"agent": agent, "question": question, "action": action}),
        headers={
            "Authorization": f"Bearer {token}",
            "Content-Type": "application/json",
        },
    )
    response = conn.getresponse()
    raw = response.read()
    conn.close()
    assert response.status == status, (action, response.status, raw[:60])
    if status == 200:
        return json.loads(raw)


def approvals(task, session, provider, rex, block):
    env = {
        "HOME": str(root),
        "COLLIE_SERVER_STATE": str(root),
        "REX_SESSION": rex,
        "REX_BLOCK": block,
        "PATH": "/usr/bin:/bin",
    }
    for action in ["allow", "deny", "terminal"]:
        permission(task, "watch")
        payload = {
            "hook_event_name": "PermissionRequest",
            "session_id": session,
            "turn_id": "fixture",
            "tool_name": "Bash",
            "tool_input": {"command": f"echo {action}"},
        }
        with subprocess.Popen(
            [sys.argv[2], f"{provider}-hook"],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            env=env,
            text=True,
        ) as proc:
            proc.stdin.write(json.dumps(payload))
            proc.stdin.close()
            deadline = time.monotonic() + 5
            while True:
                q = db.execute(
                    "SELECT id FROM questions WHERE agent=? AND resolved IS NULL AND kind='approval'",
                    (task,),
                ).fetchone()
                if q:
                    break
                assert proc.poll() is None and time.monotonic() < deadline, (
                    provider,
                    proc.poll(),
                )
                time.sleep(0.03)
            qid = q[0]
            view = permission(task, "watch", qid)
            assert view["input"] == payload["tool_input"]
            permission(task, "allow", uuid.uuid4().hex, 409)
            permission(task, action, qid)
            assert proc.wait(timeout=4) == 0, proc.stderr.read()
            output = proc.stdout.read().strip()
            if action == "terminal":
                assert output in ("", "{}")
            else:
                assert (
                    json.loads(output)["hookSpecificOutput"]["decision"]["behavior"]
                    == action
                )
            permission(task, action, qid, 409)


for provider in ("claude", "codex"):
    task = uuid.uuid4().hex
    session = str(uuid.uuid4())
    cwd = str(root / provider)
    Path(cwd).mkdir()
    rex, block = f"session:{uuid.uuid4()}", f"block:{uuid.uuid4()}"
    db.execute(
        """INSERT INTO agent_sessions (id,provider,agent_id,cwd,session,block,title)
        VALUES(?,?,?,?,?,?,?)""",
        (task, provider, session, cwd, rex, block, provider),
    )
    db.commit()
    if provider == "codex":
        source = root / ".codex/sessions/2026/01/02" / f"rollout-test-{session}.jsonl"
        header = {"type": "session_meta", "payload": {"id": session, "cwd": cwd}}
        hidden = {
            "type": "response_item",
            "payload": {
                "type": "message",
                "role": "developer",
                "content": "hidden-input",
            },
        }
        message = {
            "type": "response_item",
            "payload": {
                "type": "message",
                "role": "assistant",
                "content": [{"type": "output_text", "text": "Hello"}],
            },
        }
    else:
        source = root / ".claude/projects/test" / f"{session}.jsonl"
        header = {
            "sessionId": session,
            "cwd": cwd,
            "type": "user",
            "message": {"content": "Hi"},
        }
        hidden = {
            "sessionId": session,
            "type": "assistant",
            "message": {"content": [{"type": "thinking", "thinking": "hidden-input"}]},
        }
        message = {
            "sessionId": session,
            "type": "assistant",
            "message": {"content": [{"type": "text", "text": "Hello"}]},
        }
    source.parent.mkdir(parents=True)
    if provider == "claude":
        empty = read(task, compact=True)
        assert not empty["entries"] and empty["end"] == empty["source_end"] == 0
        assert len(empty["generation"]) == 24
        poll = f"?generation={empty['generation']}&after=0"
        source.touch()
        assert read(task, poll, wait=True) == empty
        read(task, "?index=prompts", status=404)
        read(task, "?generation=" + "1" * 24 + "&after=0", status=404)
        source.write_text(json.dumps(dict(header, sessionId=str(uuid.uuid4()))) + "\n")
        read(task, status=404)
        source.unlink()
        db.execute("UPDATE agent_sessions SET archived_at=unixepoch() WHERE id=?", (task,))
        db.commit()
        read(task, status=404)
        db.execute("UPDATE agent_sessions SET archived_at=NULL WHERE id=?", (task,))
        # UserPromptSubmit can arrive before Claude flushes the first record.
        db.execute("INSERT INTO agent_activity VALUES(?, 'working', NULL, 1, unixepoch())", (task,))
        db.commit()
        assert read(task, poll) == empty
        db.execute("UPDATE agent_activity SET phase='done', revision=2 WHERE agent=?", (task,))
        db.commit()
        read(task, status=404)
    else:
        read(task, status=404)
    instructions = "# AGENTS.md instructions\n\n<INSTRUCTIONS>\nhidden-input\n</INSTRUCTIONS>"
    environment = "<environment_context>\n<cwd>/home/test</cwd>\n</environment_context>"
    question = "# AGENTS.md instructions\n\nCan you explain this file?"
    records = (
        header,
        user_record(provider, session, instructions, environment),
        hidden,
        user_record(provider, session, question),
        message,
    )
    source.write_text("".join(json.dumps(row) + "\n" for row in records))
    read(task, auth="wrong", status=404)
    read(task, "?path=/tmp/test", status=400)
    first = read(task)
    if provider == "claude":
        assert first["generation"] != empty["generation"]
        assert read(task, poll) == first
    assert first["entries"][-2]["text"] == question
    assert first["entries"][-1]["text"] == "Hello"
    query = f"?generation={first['generation']}&after={first['end']}"
    with source.open("a") as stream:
        stream.write(json.dumps(message))
    assert read(task, query)["entries"] == []
    with source.open("a") as stream:
        stream.write("\n")
    delta = read(task, query)
    assert [row["text"] for row in delta["entries"]] == ["Hello"]
    with source.open("a") as stream:
        for _ in range(120):
            stream.write(json.dumps(message).replace("Hello", "newer") + "\n")
    assert not any(e["text"] == "Hello" for e in read(task)["entries"])
    found = read(task, "?index=find", find="HELLO")
    assert len(found["entries"]) == 2
    assert read(task, "?index=find", find="hidden-input")["entries"] == []
    assert found["source_end"] == source.stat().st_size
    if provider == "codex":
        rows = [
            {
                "type": "response_item",
                "payload": {
                    "type": "function_call",
                    "name": "spawn_agent",
                    "call_id": "A1",
                    "arguments": json.dumps({"message": "Inspect recovery"}),
                },
            },
            {
                "type": "response_item",
                "payload": {
                    "type": "function_call_output",
                    "call_id": "A1",
                    "output": "Agent returned",
                },
            },
            {"type": "turn_context", "payload": {"model": "example-model", "effort": "high"}},
            {
                "type": "event_msg",
                "payload": {
                    "type": "token_count",
                    "info": {
                        "last_token_usage": {"total_tokens": 127, "input_tokens": 125},
                        "model_context_window": 2048,
                    },
                },
            },
        ]
    else:
        rows = [
            {
                "sessionId": session,
                "type": "assistant",
                "effort": "high",
                "message": {
                    "model": "example-model",
                    "usage": {"input_tokens": 120, "cache_read_input_tokens": 5},
                    "content": [
                        {
                            "type": "tool_use",
                            "id": "A1",
                            "name": "Agent",
                            "input": {"description": "Inspect recovery"},
                        }
                    ],
                },
            },
            {
                "sessionId": session,
                "type": "user",
                "message": {
                    "content": [
                        {
                            "type": "tool_result",
                            "tool_use_id": "A1",
                            "content": "Agent returned",
                        }
                    ]
                },
            },
        ]
    with source.open("a") as stream:
        for row in rows:
            stream.write(json.dumps(row) + "\n")
    assert read(task, "?index=agents")["entries"][0]["call"] == "A1"
    assert (
        read(task, "?index=output", find="A1")["entries"][0]["text"] == "Agent returned"
    )
    assert not read(task, "?index=output", find="a1")["entries"]
    # A detail request may expand only a visible tool from this exact log.
    full = "line of output " * 1500 + "end"
    output = json.loads(json.dumps(rows[1] if provider == "codex" else rows[-1]))
    if provider == "codex":
        output["payload"]["output"] = full
    else:
        output["message"]["content"][0]["content"] = full
    with source.open("a") as stream:
        stream.write(json.dumps(output) + "\n")
    page = read(task)
    item = page["entries"][-1]
    assert item["text"].endswith("… [truncated]")
    query = f"?generation={page['generation']}&detail={item['offset']}&part={item['index']}"
    assert read(task, query, plain=True) == full
    preview = read(task, compact=True)["entries"][-1]
    assert len(preview["text"].encode()) < 550 and preview["text"].endswith("… [truncated]")
    assert read(task, query, plain=True, compact=True) == full
    assert read(task, "?index=output", find="A1", compact=True)["entries"][-1]["text"] == item["text"]
    # A long wait must release scarce read permits and see the next complete
    # record. The same generation and cursor must still work for legacy reads.
    after = f"?generation={page['generation']}&after={page['end']}"
    if sys.platform.startswith("linux"):
        with ThreadPoolExecutor(max_workers=1) as pool:
            pending = pool.submit(read, task, after, wait=True, compact=True)
            time.sleep(0.15)
            assert not pending.done()
            assert not read(task, after)["entries"]
            with source.open("a") as stream:
                stream.write(json.dumps(message) + "\n")
            assert pending.result(timeout=4)["entries"] == read(task, after)["entries"]
    # Measure actual response bodies separately from the encrypted Rex
    # benchmark. Use distinct source slices, not a repeated compressible line.
    sample = (Path(__file__).parent / "live.rs").read_text()
    before = read(task)
    cursor = f"?generation={before['generation']}&after={before['end']}"
    with source.open("a") as stream:
        for part in range(8):
            fragment = sample[part * 3072 : (part + 1) * 3072].strip()
            assert len(fragment) > 1024
            if provider == "codex":
                output["payload"]["output"] = fragment
            else:
                output["message"]["content"][0]["content"] = fragment
            stream.write(json.dumps(output) + "\n")
    legacy = read(task, cursor, plain=True).encode()
    reduced = read(task, cursor, plain=True, compact=True).encode()
    pages = json.loads(reduced)
    assert len(pages["entries"]) == 8 and all(e["preview"] for e in pages["entries"])
    assert pages["end"] == json.loads(legacy)["end"]
    last = pages["entries"][-1]
    detail = f"?generation={pages['generation']}&detail={last['offset']}&part={last['index']}"
    assert read(task, detail, plain=True) == fragment
    reuse = read(task, f"?generation={pages['generation']}&after={pages['end']}", plain=True, compact=True)
    assert not json.loads(reuse)["entries"]
    sizes = [len(zlib.compress(wire)) for wire in (legacy, reduced, reuse.encode())]
    assert sizes[1] < sizes[0] * 0.6 and sizes[2] < sizes[1], sizes
    print(f"{provider} compressed JSON bytes, eight results. Full {sizes[0]}, compact {sizes[1]}, unchanged cursor {sizes[2]}")
    failed = "Process exited with code 1\n" + "é" * 2000
    if provider == "codex":
        output["payload"]["output"] = failed
    else:
        output["message"]["content"][0].update(content=failed, is_error=True)
    with source.open("a") as stream:
        stream.write(json.dumps(output) + "\n")
    failure = read(task, compact=True)["entries"][-1]
    assert failure["failed"] and failure["text"] == failed
    read(task, query, auth="wrong", status=404)
    read(task, query.replace(page["generation"], "0" * 24), status=404)
    read(task, query + "&image=1", status=400)
    read(task, f"?generation={page['generation']}&detail={first['entries'][-1]['offset']}", status=404)
    usage = read(task)["usage"]
    assert usage["model"] == "example-model" and usage["tokens"] in (125, 127), usage
    assert usage["effort"] == "high", usage
    approvals(task, session, provider, rex, block)
    db.execute("UPDATE agent_sessions SET archived_at=unixepoch() WHERE id=?", (task,))
    db.commit()
    assert read(task)["entries"]
    db.execute("UPDATE agent_sessions SET cwd=? WHERE id=?", (str(root), task))
    db.commit()
    read(task, status=404)
    db.execute("UPDATE agent_sessions SET cwd=? WHERE id=?", (cwd, task))
    db.commit()
    moved = source.rename(source.with_suffix(".moved"))
    source.symlink_to(moved)
    read(task, status=404)
