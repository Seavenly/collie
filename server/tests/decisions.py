"""Real HTTP server, tool calls and provider hooks in an isolated workspace."""
import json
from pathlib import Path
import sqlite3
import subprocess
import sys
import tempfile
from urllib.error import HTTPError
from urllib.request import Request, urlopen
from uuid import uuid4

binary = str(Path(sys.argv[1]).resolve())
with tempfile.TemporaryDirectory() as folder:
    home = Path(folder).resolve()
    config = home / ".config/collie"
    config.mkdir(parents=True)
    (config / "turn-briefs.json").write_text('{"agent_handoffs":true,"decision_inbox":true,"enabled":false}')
    env = dict(HOME=str(home), PATH="/usr/bin:/bin", COLLIE_HQ_STATE=str(home),
               REX_SESSION=f"session:{uuid4()}", REX_BLOCK=f"block:{uuid4()}")
    def run(*args, payload=None, fail=False):
        proc = subprocess.run([binary, *args], cwd=home, env=env, input=json.dumps(payload),
                              text=True, capture_output=True, timeout=10)
        assert bool(proc.returncode) == fail, (args, proc.stdout, proc.stderr)
        return proc.stdout.strip()

    child = subprocess.Popen([binary, "serve", "--port", "0"], env=env, cwd=home,
                             text=True, stdout=subprocess.PIPE)
    try:
        address = child.stdout.readline().strip().split()[-1]
        token = (home / "token").read_text().strip()
        db = sqlite3.connect(home / "attention.sqlite3", isolation_level=None)
        agents = []
        for provider in ("claude", "codex"):
            env["REX_BLOCK"] = f"block:{uuid4()}"
            event = dict(hook_event_name="SessionStart", source="startup", cwd=str(home), session_id=str(uuid4()))
            start = json.loads(run(provider+"-hook", payload=event))
            assert "ask --decision" in start["hookSpecificOutput"]["additionalContext"]
            agent = db.execute("SELECT id FROM agent_sessions WHERE block=?", (env["REX_BLOCK"],)).fetchone()[0]
            agents.append((agent, env["REX_BLOCK"]))
            def schedule(action, ticket=None):
                body = dict(session=env["REX_SESSION"], block=env["REX_BLOCK"], action=action, token=ticket)
                req = Request(f"http://{address}/v1/agents/{agent}/deferred-restart",
                              data=json.dumps(body).encode(),
                              headers={"Authorization":"Bearer "+token, "Content-Type":"application/json"})
                with urlopen(req, timeout=5) as response:
                    return json.load(response)["queued"]

            def queued():
                req = Request(f"http://{address}/v1/attention?scope=live", headers={"Authorization":"Bearer "+token})
                with urlopen(req, timeout=5) as response:
                    return next(item for item in json.load(response)["agents"] if item["id"] == agent).get("deferred_restart")

            assert schedule("queue")
            ticket = queued()
            assert ticket and not schedule("cancel", ticket) and not queued()
            restart = ("restart", "--conversation", event["session_id"])
            assert json.loads(run(*restart)) == {"queued": True}
            pending = queued()
            assert pending and pending != ticket
            run(*restart)
            run(*restart, "--when-idle")
            assert queued() == pending
            run("restart", "--conversation", event["session_id"], "--cancel")
            assert not queued()
            ask = ("ask", "--decision", "--blocking", "--key", "alert", "--context", "Avoid outages",
                   "--option", "A=Early", "--option", "B=Late", "--recommend", "A", "When?")
            q = run(*ask)
            assert run(*ask) == q
            run(*ask[:-1], "Changed?", fail=True)
            run("answer", q, "Early", fail=True)
            assert len(q) == 32, q
            def post(revision, action, text, owner=agent, status=200):
                data = json.dumps(dict(agent=owner, revision=revision, action=action, text=text)).encode()
                req = Request(f"http://{address}/v1/questions/{q}/respond", data=data,
                              headers={"Authorization":"Bearer "+token, "Content-Type":"application/json"})
                try:
                    with urlopen(req, timeout=5) as response:
                        assert response.status == status, response.read()
                except HTTPError as e:
                    assert e.code == status, (e.code, e.read())
            post(1, "ask", "Why?", "wrong", 409)
            watcher = subprocess.Popen([binary, "decision", q, "--wait", "5"], cwd=home,
                                       env=env, text=True, stdout=subprocess.PIPE)
            post(1, "ask", "Why?")
            thread = json.loads(watcher.communicate(timeout=8)[0])["decision"]
            assert thread["state"] == "follow_up" and thread["messages"][-1]["text"] == "Why?"
            post(1, "send", "Late", status=409)
            run("decision", q, "--revision", "2", "--reply", "Early warns faster")
            post(3, "send", "Early")
            run("decision", q, "--revision", "3", "--ack", fail=True)
            result = json.loads(run("decision", q, "--revision", "4", "--ack"))
            assert result["closed"] and result["decision"]["state"] == "accepted"
            post(4, "send", "Late", status=409)
            assert db.execute("SELECT body FROM question_answers WHERE question=?", (q,)).fetchone() == ("Early",)
            other = run("ask", "--decision", "--context", "Deploy", "Where?")
            prompt = dict(event, hook_event_name="UserPromptSubmit", turn_id=str(uuid4()), prompt="Test")
            reminder = run(provider+"-hook", payload=prompt)
            assert other in reminder and q not in reminder, reminder
            run("decision", other, "--revision", "1", "--answer", "Test")
            assert other not in run(provider+"-hook", payload=dict(prompt, turn_id=str(uuid4())))
            for flag in ("--supersede", "--withdraw"):
                obsolete = run("ask", "--decision", "--context", "Moved on", "Still needed?")
                assert json.loads(run("decision", obsolete, "--revision", "1", flag))["closed"]
            q = run("ask", "--decision", "--context", "Dismiss", "Required?")
            post(1, "dismiss", "")
            assert json.loads(run("decision", q))["decision"]["state"] == "dismissed"
            stop = dict(prompt, hook_event_name="Stop", last_assistant_message="Would you like me to continue?")
            run(provider+"-hook", payload=stop)
            assert not db.execute("SELECT id FROM questions WHERE kind='reply'").fetchall()
            if len(agents) == 2:
                run("depends-on", agents[0][0], "--reason", "Needs migration")
                env["REX_BLOCK"] = agents[0][1]
                run("decision", other, fail=True)
                run("depends-on", agent, "--reason", "Invalid cycle", fail=True)
                env["REX_BLOCK"] = agents[1][1]
                run("depends-on", agents[0][0], "--remove")
        print("PASS Claude and Codex decision lifecycle, ownership and dependencies")
    finally:
        child.terminate()
        child.wait(timeout=5)
