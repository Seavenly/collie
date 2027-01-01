"""Real HTTP server, tool calls and provider hooks in an isolated workspace."""
import json
from pathlib import Path
import sqlite3
import subprocess
import sys
import tempfile
import time
from urllib.error import HTTPError
from urllib.request import Request, urlopen
from uuid import uuid4

def retro_checks(run, url, provider, home):
    def retro(*args, **kw):
        result = run("retro", *args, **kw)
        if not kw.get("fail"):
            return json.loads(result)

    # Use the actual example to catch drift between the bundled instructions and CLI.
    example = json.loads(run("retro", "skill").split("```json")[1].split("```")[0])
    example["source"] = url
    item = example["findings"][0]
    item["refs"] = [url.replace("/agent/", "/trail/")]
    retro("save", payload=dict(example, findings=[item, item]), fail=True)
    retro("save", payload=dict(example, findings=[dict(item, status="accepted")]), fail=True)
    retro("save", payload=dict(example, findings=[dict(item, refs=["https://example.com"])]), fail=True)
    assert not retro("recent", "--source", url)
    capture = retro("save", payload=example)
    assert (home / "retros.sqlite3").stat().st_mode & 0o077 == 0
    assert retro("save", payload=example) == capture
    assert retro("show", capture["id"]) == capture
    [finding] = retro("list", "--pending", "--source", url)
    assert finding["status"] == "proposed" and finding["target"] == item["target"]
    assert finding["sources"] == (1 if provider == "claude" else 2)
    def change(status, version, fail=False):
        return retro("set", str(finding["id"]), status, "--version", str(version),
                     "--note", "Fixture check", fail=fail)
    change("implemented", 1, fail=True)
    change("watching", 1)
    change("accepted", 1, fail=True)
    change("deferred", 2)
    assert not retro("list", "--pending", "--source", url)
    change("accepted", 3)
    [ready] = retro("list", "--status", "accepted", "--target", item["target"])
    assert ready["version"] == 4
    change("implemented", 4)
    change("accepted", 5, fail=True)
    final = change("reverted", 5)
    assert len(final["findings"][0]["history"]) == 6
    assert retro("save", payload=example) == final
    clean = retro("save", payload=dict(example, findings=[]))
    assert retro("recent", "--limit", "1")[0]["id"] == clean["id"]
    assert retro("list", "--pattern", item["pattern"])[0]["status"] == "reverted"


binary = str(Path(sys.argv[1]).resolve())
with tempfile.TemporaryDirectory() as folder:
    home = Path(folder).resolve()
    config = home / ".config/collie"
    config.mkdir(parents=True)
    # Exercise both providers with no host configuration.
    assert not (config / "turn-briefs.json").exists()
    env = dict(HOME=str(home), PATH="/usr/bin:/bin", COLLIE_SERVER_STATE=str(home),
               REX_SESSION=f"session:{uuid4()}", REX_BLOCK=f"block:{uuid4()}")
    def run(*args, payload=None, fail=False):
        proc = subprocess.run([binary, *args], cwd=home, env=env, input=json.dumps(payload),
                              text=True, capture_output=True, timeout=10)
        assert bool(proc.returncode) == fail, (args, proc.stdout, proc.stderr)
        return proc.stdout.strip()

    skill = Path(__file__).resolve().parents[2] / "skills/collie/SKILL.md"
    assert run("skill") == skill.read_text().strip()
    for flags, name in [((), "collie-retro"), (("--consume",), "collie-retro-consume")]:
        assert run("retro", "skill", *flags) == (skill.parents[1] / name / "SKILL.md").read_text().strip()
    assert not (home / "attention.sqlite3").exists()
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
            config_cmd = "claude-settings" if provider == "claude" else "codex-hooks"
            matcher = json.loads(run(config_cmd))["hooks"]["SessionStart"][0]["matcher"]
            assert "compact" in matcher.split("|")

            def context(source, **extra):
                payload = dict(event, source=source, **extra)
                output = json.loads(run(provider+"-hook", payload=payload) or "{}")
                if not output:
                    return ""
                hook = output["hookSpecificOutput"]
                assert hook["hookEventName"] == "SessionStart"
                return hook["additionalContext"]

            assert not context("compact")
            start = context("startup")
            assert "request_user_input_async" in start and "AskUserQuestion" in start
            assert "MUST publish" in start and "collie ask --decision" in start
            assert "collie inspect" in start
            assert "collie workflow skill" in start and "collie retro skill" in start
            for kind in ("review", "feature", "epic", "research"):
                assert f"trail-{kind}" in start
                assert f"flock-{kind}" not in start
            assert "collie skill" in start and "collie update-task" in start
            agent = db.execute("SELECT id FROM agent_sessions WHERE block=?", (env["REX_BLOCK"],)).fetchone()[0]
            agents.append((agent, env["REX_BLOCK"]))
            def schedule(action, ticket=None):
                body = dict(session=env["REX_SESSION"], block=env["REX_BLOCK"], action=action, token=ticket)
                req = Request(f"http://{address}/v1/agents/{agent}/deferred-restart",
                              data=json.dumps(body).encode(),
                              headers={"Authorization":"Bearer "+token, "Content-Type":"application/json"})
                with urlopen(req, timeout=5) as response:
                    return json.load(response)["queued"]

            def attention():
                req = Request(f"http://{address}/v1/attention?scope=live", headers={"Authorization":"Bearer "+token})
                with urlopen(req, timeout=5) as response:
                    return next(item for item in json.load(response)["agents"] if item["id"] == agent)

            def queued():
                return attention().get("deferred_restart")

            def with_trail_result():
                # Live attention omits workflow details when its 20 ms read
                # budget expires. Retry only a missing cue, never a wrong token.
                deadline = time.monotonic() + 2
                snapshot = attention()
                while "trail_result" not in snapshot and time.monotonic() < deadline:
                    time.sleep(0.025)
                    snapshot = attention()
                return snapshot

            # Opening the exact Trail clears its sidebar cue without consuming
            # the pending provider turn or an unrelated agent activity revision.
            result = str(uuid4())
            # The listener can be ready before the separate Trails migration.
            # Leave database creation to the server and wait for the exact table.
            path = home / "workflows.sqlite3"
            deadline = time.monotonic() + 10
            while not path.exists() and time.monotonic() < deadline:
                time.sleep(.025)
            with sqlite3.connect(f"{path.as_uri()}?mode=rw", uri=True) as workflows:
                while not workflows.execute(
                    "SELECT 1 FROM sqlite_master WHERE type='table' AND name='trail_handoffs'"
                ).fetchone():
                    if time.monotonic() >= deadline:
                        raise AssertionError("Server did not initialize trail_handoffs")
                    time.sleep(.025)
                workflows.execute("""INSERT INTO trail_handoffs
                    (run,owner,token,title,evidence,attention,seen,delivery)
                    VALUES(?,?,?,'Feature · complete','',0,0,'queued')""",
                    (f"feature-{provider}", agent, result))
                workflows.commit()
                initial = with_trail_result()
                assert initial["trail_result"]["token"] == result
                for seen in (str(uuid4()), result):
                    req = Request(f"http://{address}/v1/agents/{agent}/seen",
                                  data=json.dumps(dict(revision=0, trail_token=seen)).encode(),
                                  headers={"Authorization":"Bearer "+token, "Content-Type":"application/json"})
                    with urlopen(req, timeout=5) as response:
                        assert response.status == 200
                    if seen != result:
                        updated = with_trail_result()
                        assert updated["trail_result"]["token"] == result
                    else:
                        updated = attention()
                        assert "trail_result" not in updated
                    assert workflows.execute("SELECT seen FROM trail_handoffs WHERE token=?",
                                             (result,)).fetchone() == (int(seen == result),)
                    assert updated.get("phase_revision") == initial.get("phase_revision")
                assert workflows.execute("SELECT delivery FROM trail_handoffs WHERE token=?",
                                         (result,)).fetchone() == ("queued",)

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
            run(*(arg for arg in ask if arg != "--blocking"), fail=True)
            run(*ask[:-2], "B", "When?", fail=True)
            db.execute("UPDATE question_details SET value=json_set(value,'$.extension',42,'$.decision.extension',7) WHERE question=?", (q,))
            run("answer", q, "Early", fail=True)
            assert len(q) == 32, q
            host = (home / "reference-host").read_text()
            url = f"collie://{host}/agent/{agent}"
            assert json.loads(run("inspect", url))["data"]["id"] == agent
            result = json.loads(run("inspect", f"collie://{host}/decision/{q}"))
            assert result["data"]["body"] == "When?" and url in result["related"]
            wrong = "zzzz" if host != "zzzz" else "aaaa"
            run("inspect", f"collie://{wrong}/agent/{agent}", fail=True)
            def post(revision, action, text, owner=agent, status=200, **extra):
                data = json.dumps(dict(agent=owner, revision=revision, action=action, text=text, **extra)).encode()
                req = Request(f"http://{address}/v1/questions/{q}/respond", data=data,
                              headers={"Authorization":"Bearer "+token, "Content-Type":"application/json"})
                try:
                    with urlopen(req, timeout=5) as response:
                        assert response.status == status, response.read()
                except HTTPError as e:
                    assert e.code == status, (e.code, e.read())
            post(1, "ask", "Why?", "wrong", 409)
            for action in ("reply", "answer", "withdraw", "supersede", "ack"):
                post(1, action, "CLI only", status=409)
            watcher = subprocess.Popen([binary, "decision", q, "--wait", "5"], cwd=home,
                                       env=env, text=True, stdout=subprocess.PIPE)
            post(1, "ask", "Why?")
            thread = json.loads(watcher.communicate(timeout=8)[0])["decision"]
            assert thread["state"] == "follow_up" and thread["messages"][-1]["text"] == "Why?"
            post(1, "send", "Late", status=409)
            assert thread["delivery"] == "queued"
            assert run(*ask) == q
            assert json.loads(run("decision", q))["decision"] == thread
            post(2, "notify", "", status=409)
            db.execute("UPDATE question_details SET value=json_remove(value,'$.decision.delivery') WHERE question=?", (q,))
            post(2, "notify", "")
            assert json.loads(run("decision", q))["decision"] == thread
            post(2, "notify", "", status=409)
            notice = dict(event, hook_event_name="UserPromptSubmit", turn_id=str(uuid4()),
                          prompt=f"Collie · Follow-up question · collie inspect 'collie://{host}/decision/{q}'")
            for guidance in (run(provider+"-hook", payload=notice), context("compact")):
                assert "same Markdown as Chat" in guidance and "`code`" in guidance and "--reply" in guidance
            markdown = "**Page after three failures.**\n\n- Check `worker.ts`.\n- Review retries.\n\n```ts\nconst retries = 3;\n```"
            reply = ("decision", q, "--revision", "2", "--reply", markdown)
            run(*reply, "--question", "Changed?", "--option", "C=Third", "--recommend", "D", fail=True)
            assert json.loads(run("decision", q))["question"] == "When?"
            revised = json.loads(run(*reply, "--question", "How many failures?", "--context", "Retry policy",
                                     "--option", "A=Early", "--option", "C=Third", "--recommend", "C"))
            assert revised["decision"]["messages"][-1]["text"] == markdown
            req = Request(f"http://{address}/v1/attention?scope=live", headers={"Authorization":"Bearer "+token})
            with urlopen(req, timeout=5) as response:
                displayed = next(item for item in json.load(response)["questions"] if item["id"] == q)
            assert displayed["details"]["decision"]["messages"][-1]["text"] == markdown
            assert "same Markdown as Chat" not in context("resume")
            assert revised["question"] == "How many failures?" and revised["context"] == "Retry policy"
            assert revised["groups"][0]["options"][1]["recommended"]
            assert "delivery" not in revised["decision"]
            assert revised["decision"]["messages"][-1]["changes"] == ["Question", "Context", "Choices", "Recommendation"]
            run(*reply, "--free-text", fail=True)
            post(2, "send", "Late", status=409)
            answer = "A - Early\n\nOnly for production alerts."
            post(3, "send", answer)
            run("decision", q, "--revision", "3", "--ack", fail=True)
            result = json.loads(run("decision", q, "--revision", "4", "--ack"))
            assert result["closed"] and result["decision"]["state"] == "accepted"
            assert result["extension"] == 42 and result["decision"]["extension"] == 7
            run(*ask, fail=True)
            post(4, "send", "Late", status=409)
            assert db.execute("SELECT body FROM question_answers WHERE question=?", (q,)).fetchone() == (answer,)
            q = run("ask", "--decision", "--context", "Review", "--option", "A=One", "Choose?")
            post(1, "ask", "Explain")
            changed = json.loads(run("decision", q, "--revision", "2", "--reply", "One", "--recommend", "A"))
            assert changed["groups"][0]["options"][0]["recommended"]
            post(3, "ask", "Can I write my own?")
            changed = json.loads(run("decision", q, "--revision", "4", "--reply", "Yes", "--free-text"))
            assert changed["groups"] == [] and len(changed["decision"]["messages"]) == 4
            post(5, "dismiss", "")
            other = run("ask", "--decision", "--context", "Deploy", "Where?")
            prompt = dict(event, hook_event_name="UserPromptSubmit", turn_id=str(uuid4()), prompt="Test")
            reminder = run(provider+"-hook", payload=prompt)
            assert "collie ask --decision" in reminder
            assert other in reminder and q not in reminder, reminder
            # A mid-turn compaction must not reset activity, register a different
            # conversation or expose the pending decision to delegated work.
            def snapshot():
                return [db.execute(f"SELECT * FROM {table} ORDER BY 1").fetchall()
                        for table in ("agent_sessions", "agent_activity", "codex_turns", "questions")]
            before = snapshot()
            assert not context("compact", session_id=str(uuid4()))
            assert not context("compact", agent_id=str(uuid4()))
            compact = context("compact", session_title="Do not rename")
            assert start in compact and other in compact and q not in compact
            assert "open revision 1" in compact and "Where?" not in compact
            assert snapshot() == before
            assert other in context("resume")
            run("decision", other, "--revision", "1", "--answer", "Test")
            assert context("compact") == start
            assert other not in run(provider+"-hook", payload=dict(prompt, turn_id=str(uuid4())))
            for flag in ("--supersede", "--withdraw"):
                obsolete = run("ask", "--decision", "--context", "Moved on", "Still needed?")
                assert json.loads(run("decision", obsolete, "--revision", "1", flag))["closed"]
            q = run("ask", "--decision", "--context", "Dismiss", "Required?")
            post(1, "dismiss", "")
            assert json.loads(run("decision", q))["decision"]["state"] == "dismissed"
            def inbox():
                req = Request(f"http://{address}/v1/attention?scope=live", headers={"Authorization":"Bearer "+token})
                with urlopen(req, timeout=5) as response:
                    return {item["id"]: item["details"]["decision"] for item in json.load(response)["questions"]
                            if item["agent"] == agent and item["kind"] == "question"}

            def roster():
                return {key: [v["revision"], (v.get("draft") or {}).get("token")]
                        for key, v in inbox().items() if v["state"] in ("open", "follow_up")}

            first, second, third = [run("ask", "--decision", "--context", "Grill", title)
                                    for title in ("Which region?", "Which service?", "When to deploy?")]
            q = first
            assert inbox()[q]["batching"] is True
            post(1, "stage", "Private east", roster=roster())
            stale = roster()
            assert inbox()[q]["draft"]["answer"] == "Private east"
            assert "Private east" not in run("inspect", f"collie://{host}/decision/{q}")
            assert "Private east" not in context("resume")
            assert json.loads(run("decision", q))["decision"]["messages"] == []
            post(1, "stage", "Private west", roster=stale)
            q = second
            post(1, "now", "Stale", roster=stale, status=409)
            post(1, "finish", "Premature", roster=roster(), status=409)
            post(1, "ask", "Which services are available?")
            assert inbox()[first]["draft"]["answer"] == "Private west"
            assert json.loads(run("decision", first))["decision"]["state"] == "open"
            run("decision", q, "--revision", "2", "--reply", "One or two.")
            post(3, "stage", "Two", roster=roster())
            q = third
            post(1, "finish", "Tomorrow", roster=roster())
            items = inbox()
            assert not roster() and len(items) == 3
            assert all(v["state"] == "answered" and v["delivery"] == "queued" for v in items.values())
            # Stand in for the idle Rex delivery claim exercised in resume::inbox.
            batch = uuid4().hex
            db.executemany("INSERT INTO inbox_items VALUES(?,?,?,?,'answered')",
                           [(batch,agent,key,v["revision"]) for key,v in items.items()])
            ref = f"collie://{host}/inbox/{batch}"
            check = json.loads(run("inspect", ref))
            assert {i["response"] for i in check["data"]} == {"Private west", "Two", "Tomorrow"}
            assert all(v["batch"] == batch for v in inbox().values())
            notice = dict(prompt, turn_id=str(uuid4()), prompt=f"Collie · 3 answers received · collie inspect '{ref}'")
            guidance = run(provider+"-hook", payload=notice)
            assert "same Markdown as Chat" not in guidance
            assert "ack-inbox" in guidance and first not in guidance and "Private west" not in guidance
            run("ack-inbox", f"collie://{wrong}/inbox/{batch}", fail=True)
            if len(agents) > 1:
                env["REX_BLOCK"] = agents[0][1]
                run("ack-inbox", ref, fail=True)
                env["REX_BLOCK"] = agents[1][1]
            # Even a conflict on the last member must roll back the earlier acks.
            db.execute("UPDATE inbox_items SET revision=99 WHERE batch=? AND question=?", (batch, first))
            run("ack-inbox", ref, fail=True)
            assert len(inbox()) == 3
            db.execute("UPDATE inbox_items SET revision=2 WHERE batch=? AND question=?", (batch, first))
            assert "3 answers" in run("ack-inbox", ref)
            run("ack-inbox", ref, fail=True)
            assert not inbox()
            q = run("ask", "--decision", "--context", "Immediate", "Where first?")
            later = run("ask", "--decision", "--context", "Immediate", "Where next?")
            post(1, "stage", "Here", roster=roster())
            with sqlite3.connect(home / "workflows.sqlite3") as workflows:
                workflows.execute("INSERT INTO flock_history(id,program,owner,state,created) VALUES(?,?,?,'complete',1)",
                                  ("feature-" + provider, "Feature", agent))
            evidence = json.loads(run("retro", "context"))
            assert evidence["reference"] == url
            assert [t["id"] for t in evidence["trails"]] == ["feature-" + provider]
            assert any(d["state"] == "accepted" for d in evidence["decisions"])
            assert "Here" not in json.dumps(evidence)
            assert "journal" in json.loads(run("retro", "context", url, "--days", "7", "--profile", "demo"))
            run("retro", "context", f"collie://{wrong}/agent/{agent}", fail=True)
            retro_checks(run, url, provider, home)
            q, later = later, q
            post(1, "now", "", roster=roster())
            q, later = later, q
            assert inbox()[later]["state"] == "open"
            run("decision", q, "--revision", "2", "--ack")
            run("decision", later, "--revision", "1", "--withdraw")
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
