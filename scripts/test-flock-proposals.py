"""Exercise managed skill discovery and proposals on an isolated tracked task."""
from pathlib import Path
import json
import shutil
import sqlite3
import runpy
import subprocess
import sys
import tempfile
import time
import urllib.request
import uuid

source = Path(sys.argv[1]).resolve()
with tempfile.TemporaryDirectory(prefix="flock-proposals-") as tmp:
    home = Path(tmp).resolve()
    tmp = str(home)
    server = Path(shutil.copy(source, home / "collie-server"))
    hq = home / "collie"
    hq.symlink_to(server)
    state = home / "state"
    repo = home / "repo"
    repo.mkdir()
    env = dict(HOME=tmp, PATH=f"{tmp}:/usr/bin:/bin", COLLIE_SERVER_STATE=str(state),
               REX_SESSION="session:" + str(uuid.uuid4()), REX_BLOCK="block:" + str(uuid.uuid4()),
               GIT_CONFIG_NOSYSTEM="1", GIT_ALLOW_PROTOCOL="file")
    def git(*args):
        subprocess.run(["git", *args], cwd=repo, env=env, check=True, capture_output=True)
    git("init", "-b", "main")
    git("config", "user.name", "Trial")
    git("config", "user.email", "trial@example.invalid")
    (repo / "README").write_text("Trails trial\n")
    git("add", ".")
    git("commit", "-m", "Initial")
    git("init", "--bare", "-b", "main", str(home / "remote"))
    git("remote", "add", "origin", str(home / "remote"))
    git("push", "-u", "origin", "main")
    for tool in ("codex", "claude", "tuicr-reviews", "gh", "acli"):
        shutil.copyfile(Path(__file__).with_name("test-flock-epic.py"), home / tool)
        (home / tool).chmod(0o700)
    def cli(*args, data=None, deny=False):
        run = subprocess.run([hq, *args], input=json.dumps(data), env=env, text=True, cwd=repo,
                             capture_output=True, timeout=20)
        assert (run.returncode != 0) == deny, (run.stdout, run.stderr)
        return run.stderr if deny else run.stdout
    for name in ("collie", "workflow", "trail-feature", "trail-review", "trail-epic", "trail-research"):
        cmd = ["skill"] if name == "collie" else ["workflow", "skill" if name == "workflow" else name]
        assert cli(*cmd) == Path("skills", name, "SKILL.md").read_text()
    process = subprocess.Popen([server, "serve", "--port", "0"], cwd=repo, env=env,
                               stdout=-1, text=True)
    try:
        url = "http://" + process.stdout.readline().split()[-1]
        for _ in range(100):
            if (state / "workflows.sqlite3").is_file():
                break
            time.sleep(.05)
        def api(action, **data):
            request = urllib.request.Request(url + "/v1/workflows", json.dumps(dict(action=action, **data)).encode(),
                        {"Authorization": "Bearer " + (state / "token").read_text().strip()})
            with urllib.request.urlopen(request, timeout=10) as response:
                return json.load(response)
        for kind in ("review", "feature", "epic"):
            cli("workflow", "flock-" + kind, deny=True)
        hook = dict(hook_event_name="SessionStart", source="startup", cwd=str(repo), session_id=str(uuid.uuid4()))
        cli("codex-hook", data=hook)
        route = dict(provider="codex", model="fixture", effort="high")
        assert "config" in api("configure", name="Work", profile=dict(
            roles=dict(reviewer=route, auditor=route), allowed=["codex"], calls=12,
            feature_calls=24, epic_calls=80, parallel=2, seconds=30))
        # Current Rex shells can export only the block. Keep resolution in
        # the CLI process isolated from the server and from the real Rex host.
        session = env.pop("REX_SESSION")
        tools = home / "cli-tools"
        tools.mkdir()
        resolver = tools / "rex"
        resolver.write_text("""#!/usr/bin/env python3
import json, os, sys
assert sys.argv[-2:] == ["target.resolve", "-"]
block = os.environ["REX_BLOCK"]
assert json.load(sys.stdin)["queries"] == [block]
print(json.dumps({"results":[{"query": block, "status":"resolved",
    "target":{"kind":"session", "session_id":os.environ["FIXTURE_SESSION"]}}]}))
""")
        resolver.chmod(0o700)
        env.update(PATH=str(tools) + ":" + env["PATH"], FIXTURE_SESSION=session)
        for name, request in [
            ("feature", dict(goal="Return 42", gated=True, acceptance=["Return 42"])),
            ("epic", dict(epic="ABC-1", stories=[dict(key="ABC-2", label="agent-auto", summary="Test")]))]:
            request.update(repo=str(repo), profile="Work", verify=["test -e README"])
            response = json.loads(cli("workflow", name + "_preview", "-", data=request))
            assert response["state"] == "awaiting approval" and "receipt" not in response, response
            proposal = response["proposal"]
            entry = api("flock_plan", id=proposal)
            assert entry["invitation"] == proposal and entry["owner"] and response["run"] == entry["id"]
            assert any(row["id"] == proposal for row in api("list")["proposals"])
            assert "Approve Trails" in cli("workflow", name + "_start", "-", data=entry, deny=True)
            assert "Approve Trails" in cli("workflow", "flock_dismiss", "-", data=dict(id=proposal), deny=True)
            assert not api("flock_dismiss", id=proposal)["proposals"]
            assert "error" in api("flock_plan", id=proposal)
            assert "error" in api(name + "_start", receipt=entry["receipt"], key=str(uuid.uuid4()))
            assert not api(name + "_list")["runs"]
        env["REX_SESSION"] = session
        print("PASS feature and epic proposals resolve the tracked task from REX_BLOCK alone")
        assert "Approve Trails" in cli("workflow", "review_post", "-", data={}, deny=True)
        assert not (home / "calls").exists()
        print("PASS embedded skills, owner-bound proposals, dismissal revokes both receipts and CLI cannot approve")
        def configure(name, provider, **extra):
            route = dict(provider=provider, model="fixture-" + provider, effort="high")
            profile = dict(roles=dict(reviewer=route, auditor=route), allowed=["codex", "claude"],
                           calls=12, feature_calls=24, epic_calls=80, parallel=2, seconds=30)
            profile.update(extra)
            result = api("configure", name=name, revision=api("list")["config"]["revision"], profile=profile)
            assert "config" in result, result
        configure("Alternate", "claude")
        configure("Primary", "codex", fallback="Alternate")
        configure("Tiny", "codex", epic_calls=1)
        assert "error" in api("epic_preview", **dict(request, profile="Tiny"))
        assert "error" in api("feature_preview", **dict(request, parent="epic-invalid"))
        adapter = runpy.run_path(str(Path(__file__).with_name("test-flock-feature.py")))["ADAPTER"]
        for name in ("claude", "codex", "tuicr-reviews"):
            (home / name).write_text(adapter)
        (home / "mode").write_text("ok")
        (repo / "answer.txt").write_text("1\n")
        (repo / "test_answer.py").write_text("from pathlib import Path\nassert Path('answer.txt').read_text().strip() == '1'\n")
        git("add", ".")
        git("commit", "-m", "Baseline")
        params = dict(repo=str(repo), profile="Primary", goal="Return 42", acceptance=["Return 42"],
                      gate=dict(suiteCmd="python3 test_answer.py", focusedTestCmd="python3 {files}"), gated=True)
        def propose(**changes):
            proposal = json.loads(cli("workflow", "feature_preview", "-", data=dict(params, **changes)))
            return api("flock_plan", id=proposal["proposal"])
        stale = propose()
        git("commit", "--allow-empty", "-m", "Move main")
        assert "base changed" in api("feature_start", receipt=stale["receipt"])["error"]
        assert not api("list")["proposals"], "Rejected plan still invites approval"
        git("reset", "--soft", "HEAD^")
        assert "error" in api("feature_start", receipt=stale["receipt"])
        other = propose(goal="Unrelated feature")
        old = propose()
        replacement = propose(gate=dict(params["gate"], timeoutSec=60))
        assert {p["id"] for p in api("list")["proposals"]} == {other["invitation"], replacement["invitation"]}
        assert "error" in api("feature_start", receipt=old["receipt"])
        assert "error" in api("flock_plan", id=old["invitation"])
        api("flock_dismiss", id=other["invitation"])
        git("commit", "--allow-empty", "-m", "Move again")
        assert "base changed" in api("flock_plan", id=replacement["invitation"])["error"]
        assert not api("list")["proposals"]
        print("PASS stale approvals revoked, matching features replaced and unrelated plans retained")
        def quota(stale):
            with sqlite3.connect(state / "workflows.sqlite3") as db:
                at = int(time.time())
                db.execute("INSERT OR REPLACE INTO workflow_quota VALUES(?,?,?)",
                           ["codex", at - (305 if stale else 0),
                            json.dumps([dict(used=100, resets_at=at+7200, account_wide=True)])])
        quota(False)
        (home / "claude").rename(home / "paused")
        assert "unavailable" in api("feature_preview", **params)["error"]
        (home / "paused").rename(home / "claude")
        preview = api("feature_preview", **params)
        assert preview["execution"]["roles"]["builder"]["provider"] == "claude"
        quota(True)
        assert "error" in api("feature_start", receipt=preview["receipt"])
        quota(False)
        check = 'if [ ! -f "$HOME/allow-baseline" ]; then echo "Test timed out in 30000ms."; exit 1; fi; python3 test_answer.py'
        proposal = json.loads(cli("workflow", "feature_preview", "-", data=dict(params, gate=dict(params["gate"], suiteCmd=check))))
        with_invitation = api("flock_plan", id=proposal["proposal"])
        run = api("feature_start", receipt=with_invitation["receipt"])
        assert run["id"] == proposal["run"] and not api("list")["proposals"]
        def settled(expected):
            deadline = time.monotonic() + 120
            while time.monotonic() < deadline:
                result = api("feature_inspect", id=run["id"])
                if result.get("state") not in ("queued","running"):
                    assert result.get("state") == expected, (result.get("state"), result.get("error"))
                    return result
                time.sleep(.2)
            raise TimeoutError((expected, result.get("stage")))
        failed = settled("failed")
        assert failed["baselineFailure"] == "Baseline test timed out (30s)"
        def failures():
            req = urllib.request.Request(url + "/v1/attention?scope=live", headers={
                "Authorization": "Bearer " + (state / "token").read_text().strip()})
            with urllib.request.urlopen(req, timeout=10) as response:
                return [a["feature_failure"] for a in json.load(response)["agents"] if "feature_failure" in a]
        notices = failures()
        assert notices == [dict(id=run["id"], revision=failed["revision"], title=failed["baselineFailure"])], notices
        assert "error" in api("feature_resume", id=run["id"])
        assert "error" in api("feature_resume", id=run["id"], revision=failed["revision"]-1)
        git("commit", "--allow-empty", "-m", "Move main after approval")
        (home / "allow-baseline").touch()
        retry = api("feature_resume", id=run["id"], revision=failed["revision"])
        assert retry.get("id") == run["id"], retry.get("error")
        paused = settled("waiting")
        assert paused["head"] == failed["baseSha"] and paused["gate"] == failed["gate"]
        assert not failures()
        print("PASS failed baseline in Chat, revision guard, retry on the original approved base")
        quota(True)
        resumed = api("feature_decide", id=run["id"], decision="approve", revision=paused["revision"])
        assert resumed.get("id") == run["id"], resumed.get("error")
        result = settled("complete")
        assert result["usage"]["calls"] >= 6
        assert all(row["provider"] == "claude" for row in result["usage"]["items"])
        assert all(line.startswith("claude ") for line in (home / "calls").read_text().splitlines())
        print("PASS missing executable, insufficient parent budget, pinned fallback across quota expiry and exact proposal-to-run link")
        config = home / ".config/collie"
        config.mkdir(parents=True, exist_ok=True)
        (config / "epic.json").write_text('{"jira":"acli"}')
        (home / "jira.json").write_text(json.dumps({"J-2": dict(key="J-2", fields=dict(summary="Return 42"))}))
        first = propose(story="J-2")
        unattended = propose(story="J-2", goal="Reworded goal")
        assert [p["id"] for p in api("list")["proposals"]] == [unattended["invitation"]]
        assert "error" in api("feature_start", receipt=first["receipt"])
        print("PASS reworded story supersedes previous proposal")
        git("commit", "--allow-empty", "-m", "Move before opening plan")
        for _ in range(80):
            if not api("list")["proposals"]:
                break
            time.sleep(.5)
        else:
            raise AssertionError("Unopened stale invitation survived the background check")
        assert "error" in api("feature_start", receipt=unattended["receipt"])
        print("PASS unopened stale invitation retired automatically")
    finally:
        process.terminate()
        process.wait(timeout=10)
