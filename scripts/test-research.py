#!/usr/bin/env python3
"""Run approved Research Trails with disposable state and two offline providers."""
import hashlib
import json
from pathlib import Path
import shutil
import sqlite3
import subprocess
import sys
import tempfile
import time
import urllib.request
import uuid


def comparable(value):
    """Discard clocks and run identifiers, retaining the actual evidence and strategy."""
    if isinstance(value, list):
        return [comparable(v) for v in value]
    if isinstance(value, dict):
        volatile = {"run", "root", "at", "investigationDate", "research_seconds_remaining",
                    "estimated_step_seconds", "session", "finished", "created", "started", "updated"}
        return {k: comparable(v) for k, v in value.items() if k not in volatile}
    return value


def provider(name):
    """Capture only fixture metadata. No tools, provider login or network."""
    argv = sys.argv[1:]
    if "--model" not in argv:
        sys.exit(1)
    home = Path.home()
    prompt = json.load(sys.stdin)
    job = prompt["job"]
    lens = job["lens"]
    assert lens in ("plan", "investigate", "challenge", "synthesis")
    if name == "claude":
        assert "--strict-mcp-config" in argv
        tools = argv[argv.index("--tools") + 1]
        assert tools in ("", "WebSearch")
        web = bool(tools)
        ephemeral, resume = "--no-session-persistence", "--resume"
    else:
        assert "features.shell_tool=false" in argv
        web = 'web_search="live"' in argv
        assert web or 'web_search="disabled"' in argv
        ephemeral, resume = "--ephemeral", "resume"
    if web:
        assert lens == "investigate" and "offline-only" not in str(prompt)
    if lens in ("challenge", "investigate"):
        assert ephemeral in argv and resume not in argv
    session = argv[argv.index(resume) + 1] if resume in argv else str(uuid.uuid4())
    with (home / "calls").open("a") as stream:
        # Hash inputs so concurrent fixture writes stay within PIPE_BUF.
        digest = hashlib.sha256(json.dumps(comparable(job), sort_keys=True).encode()).hexdigest()
        print(json.dumps(dict(lens=lens, provider=name, web=web, session=session, digest=digest,
                              ephemeral=ephemeral in argv, resumed=resume in argv,
                              seen="tile measurement" in str(prompt))), file=stream)
    if lens == "investigate" and (home / "slow").exists() and job["task"] == "Check offline loading":
        time.sleep(45)
        (home / "late").touch()
    if (home / "pause").exists() and lens == "challenge":
        time.sleep(60)
        (home / "late").touch()
    if (home / "lost-session").exists() and resume in argv:
        # Provider silently assigned a different conversation after compaction.
        session = str(uuid.uuid4())

    result = dict(summary="Investigate tile size", tasks=[], findings=[], gaps=[])
    url = "https://example.org/tiles"
    if lens == "plan":
        if "tile measurement" not in str(prompt):
            result["tasks"] = ["Compare tile size", "Check offline loading"]
        elif "Measure compression" not in str(prompt):
            result["tasks"] = ["Compare tile size", "Measure compression"]
        if job["data"].get("local"):
            result["local"] = []
            if "tile measurement" not in str(prompt):
                files = job["data"]["local"]["files"]
                if files:
                    result["local"].append(dict(action="read", path=files[0], query="", start=1))
                if not files or (home / "compute").exists():
                    query = (home / "compute").read_text()
                    result["local"].append(dict(action="experiment", path=files[0] if files else "",
                                                query=query, start=1))
    if lens == "investigate":
        # Identical support rows collapse when workers finish in the same
        # second. Give each question a distinct, stable observation.
        sample = hashlib.sha256(job["task"].encode()).hexdigest()[:12]
        result["findings"] = [dict(claim="A tile fits", evidence="tile measurement " + sample,
                                   source=url if web else "supplied table")]
        if job["task"] == "Measure compression":
            if (home / "delay-compression").exists():
                time.sleep(2)
            result["findings"].append(dict(claim="Compression needs testing", evidence="no compression sample",
                                          source=url if web else "table"))
        if web:
            for finding in result["findings"]:
                finding["origin"] = url
    if lens == "challenge":
        if (home / "expect-file").exists():
            assert "PINNED_TEXT" in str(prompt) and "UNCOMMITTED" not in str(prompt)
        if job["data"].get("local"):
            result["local"] = []
            if (home / "recheck").exists():
                result["local"] = [dict(action="measure",path="data.txt",query="CURRENT",start=1)]
        if job["data"].get("allowCheck") and (home / "recheck").exists():
            result["tasks"] = ["Verify the cache on the oldest supported phone"]
        result["summary"] = "Unresolved objection about compression"
    if lens == "synthesis":
        # Intentionally omit the objection. The host must preserve it.
        result["summary"] = "Keep the tile cache"
        result.update(changes=["Recheck storage on smaller devices"],
                      overturned=["The cache does not need replacement"],
                      recommendations=[dict(text="Keep the cache", evidence=["F1"])],
                      plan="Measure cache use on two phones before release.")
    if job.get("format") == "edition":
        assert lens == "synthesis" and not web
        result = dict(theme="Tile research", intro="Storage matters", pick_event="", pick_reason="",
                      stories=[], recommendations=[])
    usage = dict(input_tokens=42, output_tokens=11)
    observed = web and not (home / "drop-links").exists()
    if name == "claude":
        if observed:
            print(json.dumps(dict(type="user", tool_use_result=dict(results=[dict(content=[dict(url=url)])]))))
        print(json.dumps(dict(type="result", session_id=session, structured_output=result, usage=usage)))
    else:
        print(json.dumps(dict(type="thread.started", thread_id=session)))
        if observed:
            print(json.dumps(dict(type="item.completed", item=dict(type="web_search", results=[dict(url=url)]))))
        print(json.dumps(dict(type="turn.completed", usage=usage)))
        Path("result.json").write_text(json.dumps(result))


def exercise(server, home):
    state = home / "state"
    env = dict(HOME=str(home), PATH=f"{home}:/usr/bin:/bin", COLLIE_SERVER_STATE=str(state),
               REX_SESSION=f"session:{uuid.uuid4()}", REX_BLOCK=f"block:{uuid.uuid4()}")
    for name in ("codex", "claude"):
        path = home / name
        shutil.copyfile(__file__, path)
        path.chmod(0o700)

    def cli(*args, data=None, deny=False):
        resp = subprocess.run([server, *args], env=env, cwd=home, text=True, input=json.dumps(data),
                              capture_output=True, timeout=20)
        assert (resp.returncode != 0) == deny, (resp.stdout, resp.stderr)
        return resp.stderr if deny else resp.stdout

    def api(action, **data):
        body = json.dumps(dict(action=action, **data)).encode()
        headers = {"Authorization": "Bearer " + (state / "token").read_text().strip()}
        with urllib.request.urlopen(urllib.request.Request(url, body, headers), timeout=10) as response:
            return json.load(response)

    def start():
        nonlocal process, url
        process = subprocess.Popen([server, "serve", "--port", "0"], cwd=home, env=env,
                                   stdout=subprocess.PIPE, text=True)
        url = "http://" + process.stdout.readline().split()[-1] + "/v1/workflows"
        for _ in range(150):
            if (state / "workflows.sqlite3").exists() and "config" in api("list"):
                return
            time.sleep(.05)
        raise TimeoutError("Research server did not start")

    def calls():
        path = home / "calls"
        return [json.loads(line) for line in path.read_text().splitlines()] if path.exists() else []

    def launch(request):
        before = len(calls())
        proposal = json.loads(cli("workflow", "propose", "-", data=request))
        assert proposal["state"] == "awaiting approval" and "receipt" not in proposal
        draft = api("proposal", id=proposal["proposal"])
        assert draft["research"]["objective"] == request["input"]["objective"], draft
        assert draft["owner"] and len(calls()) == before
        assert "Approve" in cli("workflow", "start", "-", data=draft, deny=True)
        args = dict(draft, key=str(uuid.uuid4()))
        altered = dict(draft["input"], web=not draft["research"]["web"])
        assert "error" in api("start", **dict(args, input=altered))
        run = api("start", **args)
        assert "id" in run, run
        assert api("start", **args)["id"] == run["id"]
        return run["id"]

    def wait(run_id, paused_after=None):
        until = time.monotonic() + 35
        while time.monotonic() < until:
            run = api("inspect", id=run_id)
            if run["state"] not in ("running", "queued", "cancelling"):
                assert paused_after is None, run
                return run
            if paused_after is not None and any(c["lens"] == "challenge" for c in calls()[paused_after:]):
                return run
            time.sleep(.05)
        raise TimeoutError(run)

    process, url = None, None
    try:
        start()
        cli("codex-hook", data=dict(hook_event_name="SessionStart", source="startup",
                                    session_id=str(uuid.uuid4()), cwd=str(home)))
        skill = cli("workflow", "trail-research")
        assert skill == Path("skills/trail-research/SKILL.md").read_text()
        request = json.loads(skill.split("```json\n")[1].split("\n```")[0])
        scope = request["input"]
        for profile, provider_name, other, limit in [
                ("Work", "codex", "claude", 9), ("Other", "claude", "codex", 9),
                ("Deep", "codex", "claude", 12), ("Small", "claude", "claude", 4), ("Tiny", "codex", "codex", 3)]:
            lead = dict(provider=provider_name, model="sample", effort="high")
            roles = dict(reviewer=lead)
            if limit >= 9:
                roles.update(planner=lead, researcher=lead, critic=dict(lead, provider=other))
            profile_data = dict(allowed=["codex", "claude"], roles=roles, calls=limit, parallel=2, seconds=1200)
            revision = api("list")["config"].get("revision")
            result = api("configure", name=profile, profile=profile_data, revision=revision)
            assert "config" in result, result

        assert "error" in api("preview", **dict(request, profile="Tiny"))
        for change in [dict(objective=" "), dict(web="true"), dict(seconds=1201),
                       dict(mode="by"), dict(mode="by", deadline=int(time.time()) - 1),
                       dict(lead="unknown"), dict(seconds=29)]:
            assert "error" in api("preview", **dict(request, input=dict(scope, **change))), change
        assert not calls()
        print("PASS Research skill, input validation and profile limits")
        for name, strategy, web in [("Work", "fresh", True), ("Other", "fresh", False),
                                    ("Work", "resumed", False), ("Other", "resumed", True)]:
            options = dict(scope, web=web, lead=strategy)
            if not web:
                options["context"] = "offline-only table"
            before = len(calls())
            run = wait(launch(dict(request, profile=name, input=options)))
            assert run["state"] in ("complete", "incomplete") and "report" in run, run
            assert run["notebook"]["root"] == run["id"]
            report = run["report"]
            assert "Keep the tile cache" in report["summary"] and report["stop"], report
            assert report["rounds"] == 2 and not report["gaps"], report
            assert "compression" in str(report["objections"]), report
            trace = api("trails_inspect", id=run["id"], junction=True)
            assert trace["run"]["kind"] == "research" and trace["run"]["target"] == scope["objective"]
            assert json.loads(api("trails_evidence", id=run["id"], key="report")["text"]) == report
            assert any(node["title"] == "Independent challenge" for node in trace["events"])
            assert "tile measurement" in str(report["findings"]), report
            assert len(report["findings"]) == 2 and report["findings"][0]["id"] == "F1"
            assert report["recommendations"][0]["evidence"] == ["F1"] and report["changes"]
            assert run["progress"]["findings"] == 2 and run["progress"]["remainingCalls"] == 1
            plan = api("research_save", id=run["id"])
            file = Path(plan["path"])
            assert "Independent challenge" in file.read_text() and "F1" in file.read_text()
            assert api("research_save", id=run["id"]) == plan
            file.write_text("User edit")
            assert "error" in api("research_save", id=run["id"]) and file.read_text() == "User edit"
            entries = calls()[before:]
            assert len(entries) <= 9 and [e["lens"] for e in entries][-2:] == ["challenge", "synthesis"]
            assert sum(e["lens"] == "investigate" for e in entries) == 3, entries
            assert all(e["web"] == (web and e["lens"] == "investigate") for e in entries)
            assert entries[-2]["provider"] != entries[-1]["provider"]
            leads = [e for e in entries if e["lens"] in ("plan", "synthesis")]
            assert len(leads) >= 3 and leads[1]["seen"], entries
            if strategy == "fresh":
                assert all(e["ephemeral"] and not e["resumed"] for e in leads)
            else:
                assert not leads[0]["resumed"] and all(e["resumed"] for e in leads[1:])
                assert len({e["session"] for e in leads}) == 1
                assert leads[0]["session"] not in json.dumps(run)
            print("PASS", name, strategy, "web" if web else "offline", "and independent objections")

        (home / "recheck").touch()
        more = wait(launch(dict(request, profile="Deep")))
        assert more["state"] == "complete" and more["report"]["challengeCheck"]["status"] == "investigated", more
        assert [step["lens"] for step in more["steps"][-4:]] == ["challenge", "investigate", "challenge", "synthesis"]
        assert more["steps"][-3]["task"] == "Verify the cache on the oldest supported phone"
        limited = wait(launch(dict(request, profile="Small")))
        assert len(limited["steps"]) == 4 and limited["state"] == "incomplete"
        assert limited["report"]["challengeCheck"]["status"] == "deferred" and limited["report"]["gaps"]
        (home / "recheck").unlink()
        print("PASS one targeted check plus independent reassessment or disclosed deferral under tight limits")

        grant = dict(id=run["id"], intervalHours=24, count=7)
        assert "error" in api("research_schedule", **dict(grant, count=8))
        assert "Approve" in cli("workflow","research_schedule","-",data=grant,deny=True)
        schedule = api("research_schedule", **grant)["schedule"]
        assert schedule["remaining"] == 7 and schedule["status"] == "active"
        assert api("research_schedule", **grant)["schedule"] == schedule
        def due(topic=run["id"]):
            with sqlite3.connect(state / "workflows.sqlite3") as conn:
                conn.execute("UPDATE research_schedules SET due=1 WHERE topic=?", [topic])
            process.kill()
            process.wait(timeout=10)
            start()
        due()
        for _ in range(100):
            schedule = api("inspect", id=run["id"])["schedule"]
            if schedule["latest"] != run["id"]:
                break
            time.sleep(.1)
        assert schedule["remaining"] == 6 and schedule["next"] > time.time(), schedule
        child = wait(schedule["latest"])
        assert child["state"] == "complete" and child["scheduledFrom"] == run["id"], child
        assert child["notebook"]["root"] == run["id"] and child["notebook"]["priorRuns"] == 1
        assert child["notebook"]["history"][0]["objections"]
        assert child["research"]["lead"] == "fresh" and child["priorResearch"]["entries"] == []
        assert api("research_unschedule", id=child["id"])["schedule"]["status"] == "stopped"
        assert "error" in api("research_schedule", **grant)
        assert api("research_schedule", **dict(grant,id=child["id"]))["schedule"]["remaining"] == 7
        before = len(calls())
        (state / "workflows.disabled").touch()
        due()
        for _ in range(100):
            if api("inspect",id=run["id"])["schedule"]["status"] == "paused":
                break
            time.sleep(.1)
        assert api("inspect",id=child["id"])["schedule"]["status"] == "paused" and len(calls()) == before
        (state / "workflows.disabled").unlink()
        print("PASS bounded daily grants, restart, notebook lineage, fresh evidence, revocation and disabled host")

        repo = home / "source"
        repo.mkdir()
        def git(*args):
            subprocess.run(["git", "-c", "user.email=test@example.invalid", "-c", "user.name=Test", *args],
                           cwd=repo, env=env, check=True, capture_output=True)
        git("init")
        (repo / "data.txt").write_text("PINNED_TEXT")
        git("add", "data.txt")
        git("commit", "-m", "initial")
        local = dict(repo=str(repo), paths=["data.txt"], experiments=True)
        local_request = dict(request, input=dict(scope, local=local, web=False))
        assert "error" in api("preview", **dict(request, input=dict(scope, local=local)))
        old_pin = api("preview", **local_request)
        (repo / "data.txt").write_text("PINNED_TEXT_V2")
        git("commit", "-am", "update")
        assert "error" in api("start", **dict(old_pin, key=str(uuid.uuid4())))
        (repo / "data.txt").write_text("UNCOMMITTED")
        (home / "expect-file").touch()
        (home / "compute").write_text("return [ctx.input.text.length, typeof process, typeof fetch]")
        local_run = wait(launch(local_request))
        actions = local_run["steps"][0]["output"]["observations"]["results"]
        assert actions[1]["output"] == [14, "undefined", "undefined"], actions
        assert local_run["state"] == "complete" and "UNCOMMITTED" not in str(local_run)
        assert "error" in api("research_schedule", **dict(grant,id=local_run["id"]))
        (home / "expect-file").unlink()
        (repo / "data.txt").write_text("CURRENT_TEXT")
        git("commit", "-am", "move HEAD")
        same = dict(local_request["input"],continue_from=local_run["id"])
        assert "error" in api("preview",**dict(request,owner=local_run["owner"],input=same))
        fresh = dict(same,refresh_revision=True)
        (home / "recheck").touch()
        moved = wait(launch(dict(request,input=fresh,profile="Deep")))
        (home / "recheck").unlink()
        assert moved["steps"][-4]["output"]["observations"]["results"][0]["output"]["occurrences"] == 1, moved
        assert moved["report"]["challengeCheck"]["status"] == "investigated"
        assert moved["previousCommit"] == local_run["local"]["commit"] != moved["local"]["commit"]
        assert moved["notebook"]["root"] == local_run["id"] and moved["priorResearch"]["entries"] == []
        assert "CURRENT_TEXT" in str(moved["steps"]) and "PINNED_TEXT" not in str(moved["steps"])
        print("PASS explicit refreshed revision retains historical leads and excludes obsolete observations")
        pure = dict(request, input=dict(scope, web=False, local=dict(experiments=True)))
        (home / "compute").write_text("return ctx.agent('reviewer', 'bad', {})")
        blocked = wait(launch(pure))
        assert blocked["state"] == "incomplete", blocked
        (home / "compute").unlink()
        print("PASS pinned repository approval, isolated computation and denied nested dispatch")

        for timing in [dict(mode="for"), dict(mode="by", deadline=int(time.time()) + 300)]:
            short = dict(request, profile="Small", input=dict(scope, web=False, **timing))
            run = wait(launch(short))
            assert len(run["steps"]) == 4 and run["report"]["summary"], run
        print("PASS minimum budget reserves challenge and synthesis")

        (home / "slow").touch()
        started = time.monotonic()
        partial = wait(launch(dict(request, input=dict(scope, seconds=30))))
        assert time.monotonic() - started < 30 and partial["state"] == "incomplete"
        assert any("allocation expired" in gap for gap in partial["report"]["gaps"])
        assert partial["report"]["objections"] and "Keep the tile cache" in partial["report"]["summary"]
        (home / "slow").unlink()
        print("PASS a slow parallel worker cannot consume the synthesis and challenge reserve")

        definition = api("list")["definitions"]["research"]
        assert definition["source"] == Path("workflows/research.js").read_text()

        def save(name, program, create=True):
            revision = api("list")["config"].get("revision")
            answer = api("save", name=name, revision=revision, create=create, **program)
            assert "config" in answer, answer
            return dict(request, program=name)

        copy = save("FieldNotes", definition)
        assert "error" in api("preview", **dict(copy, profile="Tiny"))
        assert "error" in api("preview", **dict(copy, input=dict(scope, local=local)))
        assert "error" in api("preview", **dict(copy, input=dict(scope, seconds=1201)))

        def comparable_run(options):
            before = len(calls())
            result = wait(launch(options))
            assert result["state"] == "complete", result
            keys = ("role", "lens", "task", "route", "batch", "reserved", "dependsOn",
                    "keepLead", "state", "output")
            steps = [{k: step[k] for k in keys} for step in result["steps"]]
            jobs = sorted(comparable(calls()[before:]), key=lambda entry: entry["digest"])
            return comparable([result["research"], steps, result["report"], jobs])

        edition = api("list")["definitions"]["engineering"]
        assert edition["source"] == Path("workflows/engineering.js").read_text()
        original = dict(request, program="engineering")
        clone = save("Bulletin", edition)
        built = comparable_run(original)
        assert built == comparable_run(clone)
        assert [s["lens"] for s in built[1]] == ["investigate", "investigate", "challenge", "synthesis"]
        assert built[1][-1]["output"]["edition"]["theme"] == "Tile research"
        assert "Tile research" in built[2]["summary"]
        (home / "drop-links").touch()
        for program in [original, clone]:
            stopped = wait(launch(program))
            assert stopped["state"] == "incomplete" and len(stopped["steps"]) == 2
            assert stopped["report"]["stop"] == "No verified sources"
        (home / "drop-links").unlink()
        # Reuse the typed editor for a narrower publication with a different search.
        digest = save("TileDigest", dict(edition, source="""
            ctx.agents("investigate", ["Find tile storage studies"]);
            const [out] = ctx.agents("synthesis", ["Edit a digest"],
              {record:ctx.evidence("facts")}, {format:"edition"});
            return {summary:out?.edition.theme || "No draft"};
        """, manifest=dict(edition["manifest"],minimum=["investigate","synthesis"])))
        edited = wait(launch(digest))
        assert edited["state"] == "complete" and edited["report"]["summary"] == "Tile research"
        assert [s["lens"] for s in edited["steps"]] == ["investigate","synthesis"]
        print("PASS Engineering and renamed copy, missing sources and a two-call digest")

        standard, renamed = comparable_run(request), comparable_run(copy)
        if standard != renamed:
            import difflib
            def lines(value):
                return json.dumps(value, sort_keys=True, indent=2).splitlines()
            raise AssertionError("\n".join(difflib.unified_diff(lines(standard), lines(renamed))))
        print("PASS renamed Library copy preserves approvals, limits, prompts, workers, evidence and report")

        (home / "drop-links").touch()
        unverified = wait(launch(request))
        assert unverified["state"] == "incomplete" and "unverified" in str(unverified["report"]["gaps"]).lower()
        other = wait(launch(copy))
        assert other["state"] == "incomplete"
        assert comparable(other["report"]) == comparable(unverified["report"])
        (home / "drop-links").unlink()
        print("PASS unobserved web evidence remains a coverage gap")

        (home / "lost-session").touch()
        before = len(calls())
        fallback = wait(launch(dict(request, input=dict(scope, lead="resumed"))))
        entries = calls()[before:]
        assert fallback["state"] == "incomplete" and "Keep the tile cache" in fallback["report"]["summary"]
        assert len([e for e in entries if e["resumed"]]) == 1, entries
        assert entries[-1]["lens"] == "synthesis" and entries[-1]["ephemeral"] and entries[-1]["seen"]
        assert fallback["steps"][-1]["output"]["continuity"] == "fallback"
        (home / "lost-session").unlink()
        print("PASS lost Lead session uses saved evidence at synthesis without retrying the failed plan")

        (home / "pause").touch()
        for target in [request, copy, original, clone]:
            before = len(calls())
            cancelled = launch(target)
            wait(cancelled, paused_after=before)
            api("cancel", id=cancelled)
            assert wait(cancelled)["state"] == "cancelled"
        for profile, lead in (("Work","fresh"), ("Other","fresh"), ("Work","resumed"), ("Other","resumed")):
            (home / "pause").touch()
            matched = dict(request, profile=profile, input=dict(scope, lead=lead))
            before = len(calls())
            old = launch(matched)
            wait(old, paused_after=before)
            process.kill()
            process.wait(timeout=10)
            before = len(calls())
            (home / "pause").unlink()
            start()
            stopped = wait(old)
            assert stopped["state"] == "interrupted" and "tile measurement" in str(stopped["steps"])
            assert len(calls()) == before and not (home / "late").exists()
            continuation = dict(matched["input"], continue_from=old)
            for change in (dict(web=False), dict(objective="other"), dict(context="changed")):
                assert "error" in api("preview", **dict(matched, owner=stopped["owner"],
                                                        input=dict(continuation, **change)))
            result = wait(launch(dict(matched, input=dict(continuation, follow_up="Challenge the cache decision"))))
            assert not calls()[before]["resumed"] and calls()[before]["seen"] and result["report"]["summary"], result
        print("PASS cancellation, retained evidence and explicit continuation after restart")
        stale = api("preview", **copy)
        edited = definition["source"].replace('if (!answers.some(Boolean))',
                    'if (rounds === 1) return "One sample"; if (!answers.some(Boolean))')
        save("FieldNotes", dict(definition, source=edited), create=False)
        assert "error" in api("start", **dict(stale, key=str(uuid.uuid4())))
        focused = wait(launch(copy))
        assert focused["state"] == "complete" and focused["report"]["stop"] == "One sample", focused
        assert [s["lens"] for s in focused["steps"]] == [
            "plan", "investigate", "investigate", "challenge", "synthesis"]
        print("PASS edited loop strategy changes behavior and invalidates old approval")

        watched = api("research_schedule", **dict(grant, id=focused["id"]))
        assert watched["schedule"]["status"] == "active", watched
        save("FieldNotes", definition, create=False)
        before = len(calls())
        due(focused["id"])
        for _ in range(100):
            watched = api("inspect", id=focused["id"])["schedule"]
            if watched["status"] == "paused":
                break
            time.sleep(.1)
        assert watched["status"] == "paused" and watched["remaining"] == 7, watched
        assert len(calls()) == before
        print("PASS changed Library definition pauses an approved refresh before any dispatch")

        def compose(source, minimum):
            return dict(definition, source=source, manifest=dict(definition["manifest"], minimum=minimum))

        panel = save("Panel", compose("""
            const reserve = ["challenge", "challenge"];
            if (!ctx.budget("investigate", {reserve}).width) throw Error("No room");
            ctx.agents("investigate", ["Check public measurements"], {hidden:"offline-only"}, {reserve});
            const panel = ctx.agents("challenge", ["Check bias", "Check applicability"],
                                     {record:ctx.evidence("facts")});
            ctx.artifact("sources",ctx.evidence("citations"));
            return {summary:panel.map(x=>x.summary).join(" / "), stop:"Panel complete"};
        """, ["investigate", "challenge"]))
        result = wait(launch(dict(panel, profile="Tiny")))
        assert result["state"] == "complete" and result["artifacts"]["sources"][0]["id"] == "F1", result
        assert [s["lens"] for s in result["steps"]] == ["investigate", "challenge", "challenge"]
        assert result["steps"][1]["batch"] == result["steps"][2]["batch"]

        count = save("Measure", compose("""
            const local = ctx.evidence("scope").local;
            ctx.agents("plan", ["Choose a file"], {local});
            const observations = ctx.observe([{action:"measure", path:local.files[0], query:"CURRENT", start:1}]);
            const matches = observations.results[0].output.occurrences;
            if (matches) ctx.agents("investigate", ["Interpret the count"], {observations});
            return {summary:"Matches = "+matches};
        """, ["plan", "investigate"]))
        result = wait(launch(dict(count, input=local_request["input"])))
        assert result["state"] == "complete" and result["report"]["summary"] == "Matches = 1", result
        print("PASS parallel panel and conditional local measurement composed from public methods")

        before = len(calls())
        for code in [
                'ctx.agents("investigate", ["A","B"], {}, {reserve:["challenge","synthesis"]})',
                'ctx.agents("investigate", ["A","B","C"])',
                'ctx.agents("plan", ["A"], {}, {keepLead:true})',
                'ctx.agents("investigate", ["A"], {}, {format:"edition"})',
                'ctx.agents("synthesis", ["A"], {}, {format:"invalid"})',
                'ctx.agents("synthesis", ["A","B"], {}, {format:"edition"})',
                'ctx.agents("investigate", ["A"], {}, {route:"unapproved"})',
                'ctx.observe([{action:"read",path:"data.txt",query:"",start:1}])',
                'exchange(JSON.stringify({jobs:[{role:"reviewer",task:"A",data:{}}]}))',
                'return {summary:"Forged",findings:[{claim:"Invented",id:"F1"}]}']:
            invalid = dict(request, program="adhoc", profile="Tiny", **compose(code, ["investigate"]))
            rejected = wait(launch(invalid))
            assert rejected["state"] == "failed" and not rejected["steps"], rejected
            assert len(calls()) == before
        print("PASS failed closed on unauthorized workers, overspending, observations and forged evidence")
    finally:
        if process and process.poll() is None:
            process.terminate()
            process.wait(timeout=10)


if __name__ == "__main__":
    executable = Path(sys.argv[0]).name
    if executable in ("codex", "claude"):
        provider(executable)
    else:
        with tempfile.TemporaryDirectory(prefix="research-") as tmp:
            exercise(Path(sys.argv[1]).resolve(), Path(tmp).resolve())
