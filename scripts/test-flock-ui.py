"""Drive Trails in the desktop client against an isolated Git repository and real HQ."""
import json
import os
from pathlib import Path
import runpy
import shutil
import sqlite3
from contextlib import closing
import subprocess
import sys
import tempfile
import time
import urllib.request

def wait_for_schema(state):
    # The server creates the database before committing the Trails migration.
    db = state / "workflows.sqlite3"
    for _ in range(100):
        if db.exists():
            with closing(sqlite3.connect(f"{db.as_uri()}?mode=ro", uri=True)) as connection:
                if connection.execute("SELECT 1 FROM sqlite_master WHERE type='table' AND name='trail_runs'").fetchone():
                    return
        time.sleep(.05)
    raise TimeoutError("Workflow schema was not ready")


server, client, artifacts = (Path(arg).resolve() for arg in sys.argv[1:4])
adapters = runpy.run_path(str(Path(__file__).with_name("test-flock-feature.py")))["ADAPTER"]
artifacts.mkdir(parents=True, exist_ok=True)
with tempfile.TemporaryDirectory(prefix="flock-ui-") as temp:
    root = Path(temp)
    state, repo, remote = root / "hq", root / "demo", root / "origin.git"
    repo.mkdir()
    env = dict(HOME=temp, PATH=temp + ":/usr/bin:/bin", COLLIE_SERVER_STATE=str(state),
               GIT_AUTHOR_NAME="Fixture", GIT_AUTHOR_EMAIL="test@example.invalid",
               GIT_COMMITTER_NAME="Fixture", GIT_COMMITTER_EMAIL="test@example.invalid")
    for cmd in ("codex", "claude", "tuicr-reviews"):
        path = root / cmd
        path.write_text(adapters)
        path.chmod(0o700)
    # Route structured Research jobs to the same offline provider used by
    # the server integration tests. Leave Feature and Epic adapters intact.
    shutil.copyfile(Path(__file__).with_name("test-research.py"), root / "research.py")
    (root / "delay-compression").touch()
    (root / "codex").write_text("""#!/usr/bin/python3
import runpy, sys
from pathlib import Path
if "--output-schema" in sys.argv:
    runpy.run_path(str(Path.home() / "research.py"))["provider"]("codex")
    sys.exit()
""" + adapters)
    (root / "mode").write_text("ok")
    def git(*args):
        subprocess.run(["git", *args], cwd=repo, env=env, check=True, capture_output=True)
    git("init", "-b", "main")
    git("init", "--bare", "-b", "main", str(remote))
    (repo / "answer.txt").write_text("1\n")
    (repo / "test_answer.py").write_text("from pathlib import Path\nassert Path('answer.txt').read_text().strip() == '1'\n")
    git("add", ".")
    git("commit", "-m", "Initial answer")
    git("remote", "add", "origin", str(remote))
    git("push", "-u", "origin", "main")
    process = subprocess.Popen([server, "serve", "--port", "0"], stdout=-1, text=True, env=env)
    try:
        url = "http://" + process.stdout.readline().split()[-1]
        wait_for_schema(state)
        def api(action, *, host=None, **kwargs):
            endpoint, directory = host or (url, state)
            req = urllib.request.Request(endpoint + "/v1/workflows", data=json.dumps(dict(action=action, **kwargs)).encode(),
                                         headers={"Authorization": "Bearer " + (directory / "token").read_text().strip()})
            with urllib.request.urlopen(req, timeout=8) as response:
                result = json.load(response)
                assert "error" not in result, result
                return result
        route = dict(provider="codex", model="fixture-codex", effort="high")
        profile = dict(roles=dict(reviewer=route, auditor=route), allowed=["codex"],
                       calls=12, feature_calls=24, epic_calls=80, parallel=2, seconds=60)
        api("configure", name="Work", profile=profile, default=True)
        proof = dict(repo=str(repo), goal="Return 42", acceptance=["Return 42"], constraints=["Keep the public API"],
                     context=["answer.txt"], gated=True, profile="Work",
                     gate=dict(suiteCmd="python3 test_answer.py", focusedTestCmd="python3 {files}"))
        epic = dict(epic="DEMO-10", repo=str(repo), dry_run=True, profile="Work", stories=[
            dict(key="DEMO-11", label="agent-auto", summary="Update the answer"),
            dict(key="DEMO-12", label="human-gate", summary="Check the deployed value", blockedBy=["DEMO-11"])])
        ui = dict(env, COLLIE_SERVER_URL=url, COLLIE_SERVER_TOKEN_FILE=str(state / "token"), COLLIE_DEMO="1",
                  COLLIE_FLOCK_PROOF=json.dumps([dict(proof, researchFixture=True), dict(epic, concurrency=1, stories=[
                      dict(key="DEMO-1", label="agent-auto", summary="Independent change"), *epic["stories"]])]))
        subprocess.run([client, "--proof", artifacts], cwd=root, env=ui, timeout=100, check=True)
        rows = api("feature_list")["runs"]
        assert len(rows) == 1 and rows[0]["state"] == "complete", rows
        assert not api("epic_list")["runs"]
        assert (repo / "answer.txt").read_text() == "1\n"
        assert (Path(rows[0]["worktree"]) / "answer.txt").read_text() == "42\n"
        print("PASS native Feature approval, independent review registration, reopen and Epic dry run")
        for tool in ("codex", "claude", "acli", "gh", "tuicr-reviews"):
            shutil.copyfile(Path(__file__).with_name("test-flock-epic.py"), root / tool)
            (root / tool).chmod(0o700)
        epic["stories"].append(dict(key="DEMO-13", label="human-only",
                                    summary="Verify the release notes with the support team"))
        epic.update(dry_run=False, verify=["test -f answer.txt"])
        ui.update(COLLIE_FLOCK_PROOF=json.dumps(dict(wave=epic)))
        subprocess.run([client, "--proof", artifacts], cwd=root, env=ui, timeout=120, check=True)
        epics = api("epic_list")["runs"]
        assert len(epics) == 1, epics
        children = api("feature_list", parent=epics[0]["id"])["runs"]
        assert len(children) == 1 and children[0]["state"] == "complete", children
        assert not (repo / "DEMO-11.txt").exists()
        assert (Path(children[0]["worktree"]) / "DEMO-11.txt").read_text() == "DEMO-11"
        parent = epics[0]["id"]
        feature = children[0]["id"]
        trail = api("trails_inspect", id=feature, junction=True)
        assert trail["run"]["epicSource"] == parent
        stages = [n for n in trail["events"] if n.get("child")]
        assert len(stages) == 2, stages
        for slot in stages:
            assessment = api("trails_inspect", id=slot["child"], junction=True)
            assert assessment["run"]["parent"] == feature
            assert assessment["run"]["epicSource"] == parent
            assert assessment["run"]["state"] == "complete", assessment
            assert any(n["kind"] == "call" for n in assessment["events"])
        req = urllib.request.Request(url + "/v1/epics/detail?key=DEMO-10&source=" + parent,
                                     headers={"Authorization": "Bearer " + (state / "token").read_text().strip()})
        with urllib.request.urlopen(req, timeout=8) as response:
            exact = json.load(response)
            assert exact["flock"] == parent
            assert exact["stories"]["DEMO-11"]["trails"] == [feature]
        print("PASS exact Epic, Feature and nested assessment associations")
        print("PASS native Epic wave approval, Feature child and dependency hold")
        secondary = root / "secondary"
        other = subprocess.Popen([server, "serve", "--port", "0"], cwd=root, stdout=-1, text=True,
                                 env=dict(env, COLLIE_SERVER_STATE=str(secondary)))
        try:
            second_url = "http://" + other.stdout.readline().split()[-1]
            wait_for_schema(secondary)
            revision = None
            for i in range(12):
                result = api("configure", revision=revision, host=(second_url, secondary),
                    name=f"Engineering-Production-Verification-{i:02}", profile=profile)
                revision = result["config"]["revision"]
            if result["dynamic"]:
                api("save", host=(second_url, secondary), name="Temporary", roles=["reviewer"],
                    source="return 1;", revision=revision)
            two_hosts = dict(ui, COLLIE_FLOCK_PROOF=json.dumps(dict(secondary=second_url)))
            subprocess.run([client, "--proof", artifacts], cwd=root, env=two_hosts, timeout=60, check=True)
            print("PASS explicit local and remote trail creation at 125%")
            # Populate just the read model of this disposable, otherwise empty host.
            with closing(sqlite3.connect(secondary / "workflows.sqlite3")) as db, db:
                for i in range(140):
                    run = dict(id=f"history-{i}", kind="script", state="complete", stage="done",
                               program="checks", repo="demo", head="main",
                               updated=int(time.time()) - (140 - i) * 60, target=f"Check workspace {i}")
                    db.execute("INSERT INTO trail_runs(id,state,revision,version,legacy,body,active) "
                               "VALUES(?,'complete',1,1,0,?,'[]')", (run["id"], json.dumps(run)))
                    node = dict(kind="step", title=f"Verify change {i}", state="complete")
                    db.execute("INSERT INTO trail_nodes(run,key,body) VALUES('history-139',?,?)",
                               (f"step-{i}", json.dumps(node)))
            # Reuse an ID on a different stream to exercise a reassigned host.
            with closing(sqlite3.connect(state / "workflows.sqlite3")) as db, db:
                replacement = dict(run, target="Replacement workspace 139")
                db.execute("INSERT INTO trail_runs(id,state,revision,version,legacy,body,active) "
                           "VALUES(?,'complete',1,1,0,?,'[]')", (replacement["id"], json.dumps(replacement)))
                db.execute("INSERT INTO trail_nodes(run,key,body) VALUES('history-139','step-139',?)",
                           (json.dumps(dict(node, title="Replacement step")),))
            host = (secondary / "reference-host").read_text()
            reference = f"collie://{host}/trail/history-139"
            def inspect(url):
                return json.loads(subprocess.check_output([server, "inspect", url],
                    env=dict(env, COLLIE_SERVER_STATE=str(secondary))))
            assert inspect(reference)["data"]["run"]["target"] == "Check workspace 139"
            assert inspect(reference + "/step/step-1")["data"]["step"]["title"] == "Verify change 1"
            pages = dict(ui, COLLIE_SERVER_URL=second_url, COLLIE_SERVER_TOKEN_FILE=str(secondary / "token"),
                         COLLIE_FLOCK_PROOF=json.dumps(dict(pages=True, replacement=url)))
            subprocess.run([client, "--proof", artifacts], cwd=root, env=pages, timeout=60, check=True)
            print("PASS three pages of run and step history")
        finally:
            other.terminate()
            other.wait(timeout=8)
    finally:
        process.terminate()
        process.wait(timeout=8)

# Use a separate host so the synthetic GitHub and reviewer tools cannot see
# the feature checkout, and no action can reach an authenticated account.
with tempfile.TemporaryDirectory(prefix="flock-review-ui-") as temp:
    root = Path(temp)
    state = root / "state"
    env = dict(HOME=temp, PATH=f"{root}:/usr/bin:/bin", COLLIE_SERVER_STATE=str(state), GIT_CONFIG_NOSYSTEM="1")
    fixture = Path(__file__).with_name("test-flock-review.py")
    runpy.run_path(str(fixture))["snapshot"](root, env)
    subprocess.run(["git", "-C", str(root / "repo"), "remote", "add", "origin",
                    "https://github.com/demo/engine.git"], env=env, check=True)
    for tool in ("git", "gh", "codex", "claude"):
        shutil.copyfile(fixture, root / tool)
        (root / tool).chmod(0o700)
    process = subprocess.Popen([server, "serve", "--port", "0"], cwd=root, stdout=-1, text=True, env=env)
    try:
        url = "http://" + process.stdout.readline().split()[-1]
        wait_for_schema(state)
        roles = {role: dict(provider="claude" if role == "auditor" else "codex", model="fixture", effort="high")
                 for role in ("reviewer", "critic", "auditor", "verifier", "explainer")}
        api("configure", name="Work", project="demo/engine", profile=dict(roles=roles, allowed=["claude", "codex"], calls=16, seconds=90, parallel=4))
        ui = dict(env, COLLIE_SERVER_URL=url, COLLIE_SERVER_TOKEN_FILE=str(state / "token"), COLLIE_DEMO="1",
                  COLLIE_FLOCK_PROOF=json.dumps(dict(review="#7", checkout=str(root / "repo"))))
        subprocess.run([client, "--proof", artifacts], cwd=root, env=ui, timeout=120, check=True)
        assert (root / "pending").exists()
        deliveries = (root / "deliveries").read_text().splitlines()
        assert len(deliveries) == 1 and "Reviewer-only evidence" not in deliveries[0]
        payload = json.loads(deliveries[0])
        assert "event" not in payload
        assert len(payload["comments"]) == 1
        comment = payload["comments"][0]["body"]
        assert comment.endswith("Check the anonymous case. Signed-out visitors can open a protected page.")
        assert comment.count("Signed-out visitors") == 1
        print("PASS native Full review, contested finding resolution and pending draft confirmation")
    finally:
        process.terminate()
        process.wait(timeout=8)
