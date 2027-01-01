"""Drive the installed server, VM and adapters with disposable state only."""
import json
import os
import sqlite3
import uuid
from pathlib import Path
import subprocess
import sys
import tempfile
import time
import urllib.request

server = Path(sys.argv[1]).resolve()


def start():
    global process, url
    process = subprocess.Popen([server, "serve", "--port", "0"], env=env,
                               stdout=subprocess.PIPE, text=True)
    url = "http://" + process.stdout.readline().split()[-1] + "/v1/workflows"
    for _ in range(100):
        if (state / "workflows.sqlite3").exists():
            with sqlite3.connect(state / "workflows.sqlite3") as c:
                if c.execute("PRAGMA user_version").fetchone()[0] >= 1:
                    break
        time.sleep(.02)
    else:
        raise RuntimeError("Workflow database did not initialize")


def cli(action, **data):
    cmd = [server, "workflow", action, json.dumps(data)]
    return json.loads(subprocess.check_output(cmd, env=env, timeout=15))


def api(action, **data):
    headers = {"Authorization": "Bearer " + (state / "token").read_text().strip()}
    body = json.dumps(dict(action=action, **data)).encode()
    with urllib.request.urlopen(urllib.request.Request(url, body, headers), timeout=8) as r:
        return json.load(r)


def launch(key, **options):
    plan = api("preview", **options)
    assert "receipt" in plan, plan
    args = dict(key=key, receipt=plan["receipt"], **options)
    run = api("start", **args)
    assert "id" in run, run
    assert run["id"] == cli("start", **args)["id"]
    assert "error" in api("start", **dict(args, focus="altered"))
    assert "error" in api("start", **dict(args, key=key+"-duplicate"))
    return run["id"]


def running(key):
    for _ in range(100):
        run = api("inspect", id=key)
        if any(step["state"]=="running" for step in run["steps"]):
            return
        time.sleep(.04)
    raise AssertionError(run)


def invocations():
    log = home / "calls"
    return [json.loads(line) for line in log.read_text().splitlines()] if log.exists() else []


def verify_calls(run, offset):
    calls = invocations()[offset:]
    actual = [(c["role"], c["provider"], c["model"], c["effort"]) for c in calls]
    expected = [(s["role"], s["route"]["provider"], s["route"]["model"], s["route"]["effort"])
                for s in run["steps"] if s.get("started") and not s.get("reused")]
    assert sorted(actual) == sorted(expected), (actual, expected)
    assert len(set(c["scratch"] for c in calls)) == len(calls)
    assert all(not (state / c["scratch"]).exists() for c in calls)


def exhaust(provider):
    now = int(time.time())
    windows = [dict(used=100, resets_at=now + 3600, label="Session", account_wide=True)]
    with sqlite3.connect(state / "workflows.sqlite3") as db:
        db.execute("INSERT OR REPLACE INTO workflow_quota VALUES(?,?,?)",
                   (provider, now, json.dumps(windows)))


def check_quota_refresh(primary, fallback):
    offset = len(invocations())
    exhaust(primary)
    pending = cli("propose", target="sample/project#7", profile="Adaptive", program="quick")["proposal"]
    before = api("proposal", id=pending)
    assert before["planned"] == {fallback: 2}
    # Age the observation while the provider's reset time is still in the future.
    with sqlite3.connect(state / "workflows.sqlite3") as db:
        db.execute("UPDATE workflow_quota SET checked=checked-301 WHERE provider=?", (primary,))
    assert "error" in api("start", **dict(before, key="stale-quota-" + primary))
    after = api("reroute", id=pending, receipt=before["receipt"], profile="Adaptive")
    assert after["planned"] == {primary: 2}
    assert after["receipt"] != before["receipt"]
    assert all(after[k] == before[k] for k in ("pin", "owner", "expires"))
    assert len(invocations()) == offset
    started = api("start", **dict(after, key="refreshed-" + primary))
    run = cli("wait", id=started["id"])
    assert run["state"] == "complete" and len(run["steps"]) == 2
    assert all(step["route"]["provider"] == primary for step in run["steps"])
    verify_calls(run, offset)


with tempfile.TemporaryDirectory() as tmp:
    home = Path(tmp)
    state = home / "hq"
    env = dict(HOME=tmp, COLLIE_SERVER_STATE=str(state), PATH=tmp + ":/usr/bin:/bin")
    for name in ["codex", "gh", "claude"]:
        file = home / name
        file.write_text('#!/bin/sh\necho "$@" >> "$HOME/unexpected"\nexit 1\n')
        file.chmod(0o700)
    start()
    try:
        if len(sys.argv)>3:
            ui=dict(env,COLLIE_SERVER_URL=url.split("/v1/")[0],COLLIE_SERVER_TOKEN_FILE=str(state/"token"),
                    COLLIE_DEMO="1",COLLIE_WORKFLOW_LIVE_PROOF="1")
            subprocess.run([sys.argv[3],"--proof","artifacts/workflows"],env=ui,check=True,timeout=60)
            print("Connected workflow dialog passed")
        captures = [api("list"),api("preview")]
        assert api("preview")["receipt"] != captures[1]["receipt"]
        assert "error" in api("preview", evaluate=7)
        assert "error" in api("preview", retry_of={})
        for target in ["fixture", "clean", "repaired"]:
            key = launch(target, target=target, profile="Practice" if target=="fixture" else "Practice-High")
            result = cli("wait", id=key)
            assert result["state"] == "complete", result
            assert api("inspect",id=key,since=result["revision"]) == {"unchanged":True,"id":key}
            assert [s["role"] for s in result["steps"]] == ["reviewer", "auditor"]
            assert bool(result["report"]["findings"]) == (target == "fixture")
            if target == "fixture":
                captures.append(result)
            print(target, result["report"]["posture"])
        key = launch("stop")
        running(key)
        captures.append(api("inspect",id=key))
        assert captures[-1]["observed_at"] >= captures[-1]["started"]
        api("cancel", id=key)
        assert cli("wait", id=key)["state"] == "cancelled"
        key = launch("interrupt")
        running(key)
        process.kill()
        process.wait()
        with sqlite3.connect(state/"workflows.sqlite3") as conn:
            conn.execute("INSERT INTO runs VALUES('broken','broken','broken','running',0,'{')")
        start()
        interrupted = cli("wait", id=key)
        assert interrupted["state"] == "interrupted"
        assert any(s["state"]=="interrupted" and s["finished"]==interrupted["finished"]
                   for s in interrupted["steps"]), interrupted
        with sqlite3.connect(state/"workflows.sqlite3") as conn:
            assert conn.execute("SELECT state FROM runs WHERE id='broken'").fetchone()==("invalid",)
        assert not (home / "unexpected").exists()
        captures.append(api("inspect",id=key))
        if len(sys.argv)>2:
            route=dict(provider="codex",model="example",effort="high")
            roles={role:route for role in ("reviewer","auditor","critic","explainer","verifier")}
            captures.append(dict(edit=dict(action="configure",name="Work",profile=dict(allowed=["codex"],roles=roles,calls=12,parallel=3,seconds=1200))))
            Path(sys.argv[2]).write_text(json.dumps(captures))
        print("Stop, restart, idempotence and offline checks passed")
        for name in ["gh", "claude", "codex"]:
            (home / name).write_text((Path(__file__).parent / "workflow-provider.py").read_text())
        revision = None

        def configure(name, provider, mixed=False, project=None):
            global revision
            roles = {role: dict(provider="claude" if mixed and role == "auditor" else provider,
                                model="sample", effort="high")
                     for role in ("reviewer", "auditor", "critic", "verifier", "explainer")}
            profile = dict(roles=roles, calls=12, seconds=45, parallel=3,
                           allowed=["codex","claude"] if mixed else [provider])
            if mixed:
                profile["provider_calls"]={"claude":1,"codex":10}
            result = api("configure", name=name, revision=revision, project=project, profile=profile)
            revision = result["config"]["revision"]
            assert "error" in api("configure",name=name,profile=profile)

        configure("Work","codex",project="sample/work")
        configure("Personal","claude")
        configure("Mixed","codex",True)
        config=api("list")["config"]
        launch_catalog=api("list")
        work=config["profiles"]["Work"]
        assert "error" in api("configure",name="Invalid",profile=dict(work,extends="Work",roles=[]),revision=revision)
        assert "error" in api("configure",name="Work",create=True,profile=work,revision=revision)
        child=dict(work,extends="Work",roles={"auditor":dict(work["roles"]["auditor"],effort="low")})
        revision=api("configure",name="Derived",revision=revision,profile=child)["config"]["revision"]
        inherited=api("preview",target="sample/work#7",profile="Derived")
        assert inherited["routes"]["reviewer"]["effort"]=="high" and inherited["routes"]["auditor"]["effort"]=="low"
        assert "error" in api("configure",name="Work",revision=revision,profile=dict(work,extends="Derived"))
        assert "error" in api("preview",target="sample/work#99")
        assert "error" in api("preview",target="sample/work#1",delta=True)
        assert api("preview",target="sample/work#2",delta=True)["pin"]["comparison"]=="c"*40
        print("Inheritance, duplicate names, canonical repo and delta scope passed")
        (home/"codex").rename(home/"codex.blocked")
        assert "error" in api("preview",profile="Work",target="sample/project#7")
        (home/"codex.blocked").rename(home/"codex")
        assert not (home/"calls").exists()
        assert "error" in api("preview",profile="Mixed",target="Sample/Work#3")
        (home/"ci-missing").touch()
        run=cli("wait",id=launch("missing-ci",target="sample/work#7"))
        assert run["state"]=="incomplete" and "CI incomplete" in run["snapshot"]["gaps"]
        (home/"ci-missing").unlink()
        for profile in ["Work","Personal","Mixed"]:
            offset = len(invocations())
            key=launch(profile,profile=profile,target="sample/project#7",program="full")
            report=cli("wait",id=key)
            assert report["state"]=="complete",report
            verify_calls(report, offset)
            if profile=="Mixed":
                assert report["planned"]=={"claude":1,"codex":10}
            assert len(report["steps"])==11
            assert all(s["usage"]=={"input":22,"output":4} for s in report["steps"])
            print(profile,report["report"]["audited"]["posture"])
        cursor=api("events")["cursor"]
        (home/"ci-missing").touch()
        baseline=dict(target="sample/project#7",program="full",evaluate=report["id"],profile="Work")
        assert "error" in api("preview",**dict(baseline,focus="changed"))
        frozen=cli("wait",id=launch("frozen",**baseline))
        assert frozen["snapshot"]==report["snapshot"] and frozen["state"]=="complete",frozen
        repeated=cli("wait",id=launch("frozen-retry",retry_of=frozen["id"],**baseline))
        assert repeated["snapshot"]==frozen["snapshot"] and repeated["state"]=="complete"
        (home/"ci-missing").unlink()
        comparison=cli("compare",id=report["id"],other=frozen["id"])
        assert comparison["left"]["input"]==242 and comparison["comparison"][0]["status"]=="Identical"
        assert api("events",after=cursor)["events"][0]["id"]==frozen["id"]
        search=api("search",query="work",filter="complete")
        assert [r["id"] for r in search["matches"][:2]]==[repeated["id"],frozen["id"]]
        assert search["totals"]
        alternate=dict(work,allowed=["claude","codex"],fallback="Personal",phases={"2":{"auditor":{"effort":"low"}}})
        revision=api("configure",name="Adaptive",profile=alternate,revision=revision)["config"]["revision"]
        offset = len(invocations())
        phase=cli("wait",id=launch("phase",target="sample/project#7",profile="Adaptive"))
        verify_calls(phase, offset)
        assert phase["steps"][1]["route"]["effort"]=="low"
        exhaust("codex")
        fallback=api("preview",target="sample/project#7",profile="Adaptive")
        assert fallback["planned"]=={"claude":2} and fallback["switched"]["reviewer"]["from"]=="codex",fallback
        assert "error" in api("preview",target="sample/work#7",profile="Adaptive")
        assert api("preview",target="sample/project#7",profile="Work")["planned"]=={"codex":2}
        offset = len(invocations())
        switched=cli("wait",id=launch("fallback",target="sample/project#7",profile="Adaptive"))
        verify_calls(switched, offset)
        assert switched["steps"][0]["route"]["provider"]=="claude"
        with sqlite3.connect(state/"workflows.sqlite3") as conn:
            conn.execute("DELETE FROM workflow_quota")
        assert "error" in api("start",**dict(fallback,key="expired-quota"))
        print("Frozen evidence, comparisons, history, events, phase overrides and explicit fallback passed")
        (home/"drop-candidate").touch()
        dropped=cli("wait",id=launch("dropped",profile="Work",target="sample/work#7",program="full"))
        assert dropped["state"]=="incomplete" and "auth.rs:1" in str(dropped["snapshot"]["gaps"])
        (home/"drop-candidate").unlink()
        for mode in ("malformed","rejected"):
            (home/"mode").write_text(mode)
            key=launch(mode,target="sample/work#7")
            report=cli("wait",id=key)
            assert report["state"]=="failed" and len(report["steps"])==1,report
        captures.append(report)
        (home/"mode").unlink()
        (home/"mode").write_text("one")
        key=launch("partial",target="sample/work#7",program="full")
        partial=cli("wait",id=key)
        assert partial["state"]=="incomplete",partial
        captures.append(partial)
        if len(sys.argv)>2:
            Path(sys.argv[2]).write_text(json.dumps(captures))
        (home/"mode").unlink()
        offset = len(invocations())
        retry=launch("reuse",target="sample/work#7",program="full",reuse=True,retry_of=key)
        complete=cli("wait",id=retry)
        assert complete["state"]=="complete" and sum(s["reused"] for s in complete["steps"])==5,complete
        verify_calls(complete, offset)
        (home / "mode").write_text("blocked")
        revision = api("configure", name="Short", revision=revision,
                       profile=dict(work, seconds=3))["config"]["revision"]
        for action in ("timeout", "cancel"):
            offset = len(invocations())
            blocked_id = launch("blocked-" + action, target="sample/project#7",
                         profile="Short" if action == "timeout" else "Work")
            for _ in range(100):
                if len(invocations()) > offset:
                    break
                time.sleep(.025)
            assert len(invocations()) == offset + 1
            if action == "cancel":
                assert api("inspect", id=blocked_id)["state"] == "running"
                api("cancel", id=blocked_id)
            stopped = cli("wait", id=blocked_id)
            assert stopped["state"] == ("cancelled" if action == "cancel" else "failed")
            if action == "timeout":
                assert "deadline" in stopped["error"]
            verify_calls(stopped, offset)
        (home / "mode").unlink()
        print("Provider arguments, scratch cleanup, blocked worker deadline and cancel passed")
        (state/"workflows.disabled").touch()
        assert "error" in api("preview")
        assert api("inspect",id=key)["state"]=="incomplete"
        (state/"workflows.disabled").unlink()
        if api("list")["dynamic"]:
            from trail_portability import verify
            revision = verify(api, launch, cli, revision)
            invalid=dict(source="return (",roles=["reviewer"])
            assert "JavaScript syntax" in api("save",name="invalid",revision=revision,**invalid)["error"]
            assert "JavaScript syntax" in api("preview",program="adhoc",profile="Work",target="input",input="check",**invalid)["error"]
            assert "invalid" not in api("list")["config"]["programs"]
            for key, source, reason in [
                ("missing-result", "const value = 1;", "Return a JSON value"),
                ("async-result", "return Promise.resolve(123);", "Promises are unsupported"),
                ("program-error", "throw new Error('Choose an area');", "Choose an area"),
            ]:
                run_id = launch(key, program="adhoc", target="input", input="test",
                                profile="Work", roles=["reviewer"], source=source)
                failed = cli("wait", id=run_id)
                assert failed["state"] == "failed" and reason in failed["error"], failed
                assert not failed["steps"]
            for name,source,expected in [
                ("branch","const result=ctx.agent('reviewer','Discover'); return ctx.parallel(result.findings.map(f=>({role:'reviewer',task:f.body})));","complete"),
                ("bad","return ctx.agent('auditor','Undeclared');","failed"),
                ("allocate","return 'a'.repeat(80000000);","failed"),
                ("fanout","return ctx.parallel(Array(34).fill({role:'reviewer',task:'overflow'}));","failed"),
                ("forged","return exchange(JSON.stringify({jobs:[{role:'root',task:'test'}]}));","failed"),
                ("override","return ctx.parallel([{role:'reviewer',task:'test',provider:'claude'}]);","failed"),
                ("mixedMessage","return exchange(JSON.stringify({phase:'x',done:true}));","failed"),
                ("emptyTask","return ctx.agent('reviewer',' ');","failed"),
                ("deep","let a=1; for(let i=0;i<64;i++) a=[a]; ctx.artifact('nested',a); return 1;","failed"),
                ("loop","while(true){}","failed"),
                ("noFiles","return require('fs').readdirSync('/');","failed")]:
                response=api("save",name=name,source=source,revision=revision,roles=["reviewer"])
                revision=response["config"]["revision"]
                key=launch(name,target="sample/work#7",program=name)
                report=cli("wait",id=key)
                assert report["state"]==expected,report
                if name=="branch":
                    assert len(report["steps"])==2
            capped=launch("limited",target="input",profile="Mixed",program="adhoc",roles=["auditor"],
                          input="no calls", source="return ctx.parallel(Array(2).fill({role:'auditor',task:'Audit'}));")
            rejected=cli("wait",id=capped)
            assert rejected["state"]=="failed" and not rejected["steps"] and "claude call allowance" in rejected["error"]
            example=(Path(__file__).resolve().parents[1]/"workflows/investigate.js").read_text()
            proposal=dict(source=example,roles=["reviewer","verifier"])
            key=launch("proposed",target="sample/project#7",profile="Work",program="adhoc",**proposal)
            first=cli("wait",id=key)
            assert len(first["steps"])==4 and first["report"]["areas"]==2 and len(first["report"]["verified"])==1
            response=api("save",name="investigation",revision=revision,**proposal)
            revision=response["config"]["revision"]
            key=launch("saved",target="sample/project#7",profile="Personal",program="investigation")
            second=cli("wait",id=key)
            assert second["definition"]==first["definition"] and second["routes"]!=first["routes"] and second["report"]==first["report"]
            key=launch("supplied",target="input",program="adhoc",roles=["reviewer"],source="return ctx.agent('reviewer','Summarize');",profile="Work",input={"topic":"sample"})
            assert cli("wait",id=key)["state"]=="complete"
            v2=api("save",name="investigation",revision=revision,roles=["reviewer"],source="return 2;")
            revision=v2["config"]["revision"]
            versions=cli("history",name="investigation")["versions"]
            captures.extend([first,dict(edit=dict(action="save",existing=True,name="investigation",**proposal),versions=versions,config=v2["config"]),api("preview",target="sample/project#7",profile="Mixed",program="full")])
            captures.extend([comparison,fallback,dict(search=search,config=v2["config"]),dict(library=api("list")),second,repeated])
            captures.extend([dict(launch="sample/work#7",catalog=launch_catalog),
                             dict(launch="input",catalog=response)])
            if len(sys.argv)>2:
                Path(sys.argv[2]).write_text(json.dumps(captures))
            assert [v["version"] for v in versions]==[2,1] and versions[1]["source"]==example
            assert "error" in api("save",name="investigation",revision=revision,create=True,**proposal)
            source="ctx.artifact('scope',ctx.input.data);return ctx.decision('verification') ? ctx.agent('verifier','Verify') : false;"
            response=api("save",name="gate",roles=["verifier"],source=source,revision=revision,decisions=True)
            revision=response["config"]["revision"]
            opts=dict(program="gate",target="sample/work#7",input="fixture")
            assert "error" in api("preview",**opts)
            for provider,profile in [("claude","Work"),("codex","Personal")]:
                env.update(REX_SESSION="session:"+str(uuid.uuid4()),REX_BLOCK="block:"+str(uuid.uuid4()))
                event=dict(hook_event_name="SessionStart",source="startup",cwd=tmp,session_id=str(uuid.uuid4()))
                subprocess.run([server,provider+"-hook"],env=env,input=json.dumps(event),text=True,check=True,stdout=subprocess.PIPE)
                data=dict(program="adhoc",target="input",input={"topic":"sample"},profile=profile,
                          roles=["reviewer"],source="ctx.artifact('topic',ctx.input.data);return ctx.agent('reviewer','Summarize');")
                plan=cli("propose",**data)
                assert plan["state"]=="awaiting approval" and "receipt" not in plan
                assert cli("proposal",id=plan["proposal"])["state"]=="awaiting approval"
                preview=api("proposal",id=plan["proposal"])
                assert preview["owner"] and preview["source"]==data["source"]
                refused=subprocess.run([server,"workflow","start",json.dumps(dict(preview,key="cli-"+provider))],env=env,capture_output=True,text=True)
                assert refused.returncode and "Approve a proposed workflow in Collie" in refused.stderr
                # An explicit profile change re-seals only this proposal. Another client
                # can neither start the old receipt nor change what the agent wrote.
                alternate="Personal" if profile=="Work" else "Work"
                change=dict(id=plan["proposal"],receipt=preview["receipt"],profile=alternate)
                moved=api("reroute",**change,source="return 'unapproved'",input="replacement")
                assert moved["expires"]==preview["expires"]==plan["expires"]
                assert moved["profile"]==alternate and moved["receipt"]!=preview["receipt"]
                assert all(moved[k]==preview[k] for k in ("source","owner","input","pin","target","roles"))
                assert "error" in api("start",**dict(preview,key="wrong-route-"+provider))
                assert "error" in api("reroute",**change)
                preview=api("reroute",id=plan["proposal"],receipt=moved["receipt"],profile=profile)
                assert preview["receipt"] != change["receipt"]
                assert "error" in api("start",**dict(preview,receipt=change["receipt"],key="stale-"+provider))
                started=api("start",**dict(preview,key="attached-"+provider))
                assert "error" in api("start",**dict(preview,key="duplicate-"+provider))
                assert cli("proposal",id=plan["proposal"])["id"]==started["id"]
                result=cli("wait",id=started["id"])
                assert result["state"]=="complete" and result["owner"]==preview["owner"]
                assert result["artifacts"]["topic"]==data["input"]
                assert "error" in api("dismiss",id=plan["proposal"])
                pending=cli("propose",**data)["proposal"]
                with sqlite3.connect(state/"workflows.sqlite3") as store:
                    store.execute("UPDATE workflow_proposals SET expires=0 WHERE id IN (?,?)",
                                  (pending,plan["proposal"]))
                abandoned=cli("propose",**data)["proposal"]
                assert cli("proposal",id=plan["proposal"])["id"]==result["id"]
                assert "error" in api("proposal",id=pending)
                assert "error" not in api("dismiss",id=abandoned)
                assert "error" in api("proposal",id=abandoned)
            env.update(REX_SESSION="session:"+str(uuid.uuid4()),REX_BLOCK="block:"+str(uuid.uuid4()))
            event=dict(hook_event_name="SessionStart",source="startup",cwd=tmp,session_id=str(uuid.uuid4()))
            subprocess.run([server,"codex-hook"],env=env,input=json.dumps(event),text=True,check=True,stdout=subprocess.PIPE)
            with sqlite3.connect(state/"attention.sqlite3") as db:
                owner=db.execute("SELECT id FROM agent_sessions WHERE block=?",(env["REX_BLOCK"],)).fetchone()[0]
                for choice in ("A","B","cancel"):
                    id=launch("gate"+choice,owner=owner,**opts)
                    for _ in range(100):
                        found=db.execute("SELECT id FROM questions WHERE agent=? AND event_key=?",(owner,f"workflow:{id}:verification")).fetchone()
                        if found:
                            break
                        time.sleep(.05)
                    assert found,api("inspect",id=id)
                    if choice=="cancel":
                        sibling=launch("parallel-sibling",owner=owner,target="fixture")
                        assert cli("wait",id=sibling)["state"]=="complete"
                        assert api("inspect",id=id)["state"]=="running"
                        api("cancel",id=id)
                        assert cli("wait",id=id)["state"]=="cancelled"
                    else:
                        headers={"Authorization":"Bearer "+(state/"token").read_text().strip(),"Content-Type":"application/json"}
                        req=urllib.request.Request(url.replace("workflows","attention?scope=live"),headers=headers)
                        with urllib.request.urlopen(req,timeout=5) as r:
                            agent=next(a for a in json.load(r)["agents"] if a["id"]==owner)
                            assert agent["workflow"]["count"]==1
                        text="A - Run verification" if choice=="A" else "B - Skip verification"
                        payload=json.dumps(dict(agent=owner,revision=1,action="send",text=text)).encode()
                        request=urllib.request.Request(url.replace("workflows",f"questions/{found[0]}/respond"),payload,headers)
                        with urllib.request.urlopen(request,timeout=5) as r:
                            assert r.status==200
                        run=cli("wait",id=id)
                        assert run["state"]=="complete" and len(run["steps"])==int(choice=="A"),run
                        assert run["artifacts"]["scope"]=="fixture"
                    assert db.execute("SELECT resolved FROM questions WHERE id=?",found).fetchone()[0]
            # A profile change must never silently upgrade a pending program.
            pending=cli("propose",program="investigation",target="input",input="sample",profile="Work")["proposal"]
            original=api("proposal",id=pending)
            changed=api("save",name="investigation",revision=revision,roles=["reviewer"],source="return 3;")
            revision=changed["config"]["revision"]
            assert "error" in api("start",**dict(original,key="superseded"))
            refused=api("reroute",id=pending,receipt=original["receipt"],profile="Personal")
            assert "Program changed" in refused["error"]
            unchanged=api("proposal",id=pending)
            assert unchanged["source"]==original["source"]=="return 2;"
            assert unchanged["receipt"]==original["receipt"]
            assert "error" not in api("dismiss",id=pending)
            check_quota_refresh("codex", "claude")
            reverse = dict(config["profiles"]["Personal"], allowed=["codex", "claude"], fallback="Work")
            revision = api("configure", name="Adaptive", profile=reverse, revision=revision)["config"]["revision"]
            check_quota_refresh("claude", "codex")
            print("Pending approvals refreshed after quota expiry in both directions")
            event["session_id"]=str(uuid.uuid4())
            subprocess.run([server,"codex-hook"],env=env,input=json.dumps(event),text=True,check=True,stdout=subprocess.PIPE)
            assert "error" in api("preview",target="fixture",owner=owner)
            response=api("delete",name="gate",revision=revision)
            assert "gate" not in response["config"]["programs"]
        assert not (home / "late-worker").exists()
        print("Profile, mixed providers, full, validation and program checks passed")
    finally:
        process.terminate()
        process.wait(timeout=10)
