#!/usr/bin/env python3
"""Drive Trails Epic against disposable Git repositories, adapters and HQ."""
import json
import os
from pathlib import Path
import shutil
import sqlite3
import subprocess
import sys
import tempfile
import time
import urllib.request


def fake_tool(home, tool, args):
    def arg(flag):
        return args[args.index(flag) + 1]

    def load(name, default):
        path = home / name
        return json.loads(path.read_text()) if path.exists() else default

    def save(name, item):
        (home / name).write_text(json.dumps(item))

    if tool == "tuicr-reviews":
        if args[0] == "list":
            print(json.dumps([json.loads(p.read_text()) for p in home.glob("review-*.json")]))
        elif args[0] == "add":
            row = {key: arg("--" + key) for key in ("repo", "worktree", "branch", "base", "slug", "summary")}
            row.update(kind="legacy", lifecycle="open", health="current")
            save("review-" + row["slug"] + ".json", row)
        elif args[0] == "rm":
            for file in home.glob("review-*.json"):
                if json.loads(file.read_text())["worktree"] == arg("--worktree"):
                    file.unlink()
        else:
            raise AssertionError(args)
        return
    if tool == "acli":
        if args == ["jira", "auth", "status"]:
            print("Site: demo.atlassian.net")
            return
        if (home / "offline").exists():
            sys.exit(1)
        issues = load("jira.json", {})
        if args[2] == "search":
            print(json.dumps([v for k, v in issues.items() if k != "J-1"]))
        elif args[2] == "view":
            print(json.dumps(issues[args[3]]))
        elif args[2] == "transition":
            issue = issues[arg("--key")]
            status = arg("--status")
            issue["fields"]["status"] = dict(name=status, statusCategory=dict(key="done" if status == "Done" else "indeterminate"))
            save("jira.json", issues)
            print("{}")
        elif args[2] == "comment":
            key = arg("--key")
            comments = load(key + ".json", [])
            if args[3] == "create":
                comments.append(arg("--body"))
                save(key + ".json", comments)
                if (home / "lost-reply").exists():
                    sys.exit(1)
            print(json.dumps(comments))
        else:
            raise AssertionError(args)
        return
    if tool == "gh":
        assert args[:2] in (["pr", "list"], ["pr", "create"]), args
        key = arg("--head")
        issues = load("pulls.json", {})
        if args[1] == "create":
            assert "--draft" in args and key not in issues
            revision = subprocess.check_output(["git", "ls-remote", "origin", "refs/heads/" + key], text=True).split()[0]
            issues[key] = dict(number=1, state="OPEN", isDraft=True, headRefOid=revision, headRefName=key,
                               baseRefName=arg("--base"), isCrossRepository=False)
            save("pulls.json", issues)
        print(json.dumps([issues[key]] if key in issues else []))
        return
    if "--model" not in args:
        sys.exit(1)
    prompt = json.load(sys.stdin)
    role, task = prompt["role"], prompt["task"]
    if role == "researcher":
        story = json.loads(task.split("Evidence: ", 1)[1])["story"]
    else:
        story = json.loads(task.rsplit("Feature brief: ", 1)[1])["story"]
    with (home / "calls").open("a") as log:
        print(story, tool, role, file=log)
    if role == "planner" and story=="J-4" and (home / "fail-planner").exists():
        sys.exit(1)
    if role == "researcher" and story.startswith("P-") and (home / "slow-research").exists():
        time.sleep(1.5)
    if role == "researcher" and story.startswith("Q-") and (home / "fail-research").exists():
        sys.exit(1)
    if role == "researcher" and (home / "hold-research").exists():
        time.sleep(60)
    if role == "reviewer" and (home / "hold-review").exists():
        time.sleep(60)
    if story == "R-2" and role == "reviewer":
        for _ in range(350):
            if (home / "release-review").exists():
                break
            time.sleep(.1)
    if role == "researcher":
        result = dict(goal="Implement " + story, acceptance=["[test]" if story == "B-4" else "[diff] Add example"], constraints=[],
                      areas=[story], satisfied=[], contradictions=["question"] if story == "B-3" else [],
                      liveOnMerge=False, why="Example only", exclusions=[])
    elif role == "planner":
        result = dict(slices=[dict(title="Support " + story, behavior="Example", verificationMode="verify")])
    elif role == "builder":
        assert not Path(".git").exists()
        Path(story + ".txt").write_text(story)
        result = dict(completed="Implemented", testPaths=[])
    elif role == "reviewer":
        result = dict(coverage=[dict(criterion="A1", status="covered", evidence=story + ".txt")], gaps=[])
    elif role == "explainer":
        result = dict(reportContent="Example summary")
    else:
        assert role in ("critic", "auditor"), role
        result = dict(findings=[])
    usage = dict(input_tokens=4, output_tokens=3)
    if tool == "codex":
        Path(arg("-o")).write_text(json.dumps(result))
        print(json.dumps(dict(type="turn.completed", usage=usage)))
    else:
        print(json.dumps(dict(result=json.dumps(result), usage=usage)))


def story(key, *blocked_by, label="agent-auto", **extra):
    return dict(key=key, summary="Test " + key, blockedBy=list(blocked_by), label=label, **extra)


def run(server, home):
    # Each worker launches the server executable as its process supervisor.
    # Pin the same binary across all launches and crash-recovery restarts.
    server = Path(shutil.copy(server, home / "collie-server"))
    state = home / "hq"
    repo = home / "repo"
    remote = home / "remote.git"
    repo.mkdir()
    config = home / ".config/collie"
    config.mkdir(parents=True)
    (config / "epic.json").write_text('{"jira":"acli"}')
    for tool in ("codex", "claude", "acli", "gh", "tuicr-reviews"):
        shutil.copyfile(__file__, home / tool)
        (home / tool).chmod(0o700)
    env = dict(HOME=str(home), PATH=f"{home}:/usr/bin:/bin", COLLIE_SERVER_STATE=str(state),
               GIT_AUTHOR_NAME="Example", GIT_AUTHOR_EMAIL="example@example.org",
               GIT_COMMITTER_NAME="Example", GIT_COMMITTER_EMAIL="example@example.org",
               GIT_CONFIG_NOSYSTEM="1", GIT_ALLOW_PROTOCOL="file")

    def git(*args):
        return subprocess.check_output(["git", *args], env=env, cwd=repo, text=True,
                                       stderr=subprocess.STDOUT, timeout=10).strip()

    git("init", "--bare", "-b", "main", str(remote))
    git("init", "-b", "main")
    (repo / "README").write_text("sample\n")
    git("add", "README")
    git("commit", "-m", "Initial")
    git("remote", "add", "origin", str(remote))
    git("push", "-u", "origin", "main")
    initial = git("rev-parse", "HEAD")
    (repo / "local").write_text("must remain")
    process = None
    url = None

    def start():
        nonlocal process, url
        process = subprocess.Popen([server, "serve", "--port", "0"], env=env, cwd=home,
                                   stdout=subprocess.PIPE, text=True)
        url = "http://" + process.stdout.readline().split()[-1] + "/v1/workflows"
        for _ in range(200):
            if (state / "workflows.sqlite3").exists():
                with sqlite3.connect(state / "workflows.sqlite3") as db:
                    if db.execute("SELECT 1 FROM sqlite_master WHERE name='flock_epics'").fetchone():
                        time.sleep(.1)
                        return
            time.sleep(.02)
        raise AssertionError("Missing controller")

    def api(action, *, error=None, **params):
        data = json.dumps(dict(params, action=action)).encode()
        req = urllib.request.Request(url, data=data, headers={"Authorization": "Bearer " + (state / "token").read_text().strip()})
        with urllib.request.urlopen(req, timeout=45) as r:
            result = json.load(r)
        if error:
            assert error.lower() in str(result.get("error", "")).lower(), result
        else:
            assert "id" in result or "error" not in result, (action, result)
        return result

    def wait(run_id, want="waiting"):
        for _ in range(600):
            r = api("epic_inspect", id=run_id)
            if r["state"] != "running":
                assert r["state"] == want, (want, r.get("state"), r.get("stage"), r.get("error"))
                return r
            time.sleep(.12)
        raise AssertionError(r["summary"])

    def begin(epic, rows=None, **options):
        plan = api("epic_preview", repo=str(repo), profile="Work", epic=epic, stories=rows,
                   verify=['if test -f "$HOME/advance"; then sh "$HOME/advance" || exit 1; fi; '
                           'test -f README && test ! -f F-2.txt && test ! -f "$HOME/fail-verification"'], **options)
        result = api("epic_start", receipt=plan["receipt"])
        assert result["id"] == api("epic_start", receipt=plan["receipt"])["id"]
        return result["id"]

    def deliver(run_id, operation, **args):
        plan = api("epic_" + operation, id=run_id, **args)
        result = api("epic_" + operation, id=run_id, receipt=plan["receipt"])
        assert result["state"] == "running", result
        return wait(run_id)

    def approve(row):
        path = home / ("review-" + row["reviewSlug"] + ".json")
        data = json.loads(path.read_text())
        data["lifecycle"] = "approved"
        path.write_text(json.dumps(data))

    try:
        start()
        route = dict(provider="codex", model="fixture", effort="high")
        profile = dict(roles=dict(reviewer=route, auditor=dict(route, provider="claude")),
                       allowed=["codex", "claude"], calls=12, feature_calls=24, epic_calls=120, parallel=3, seconds=45)
        configured = api("configure", name="Work", profile=profile)
        assert configured["reviewEstimates"]["quick"]["calls"] == 10
        assert configured["reviewEstimates"]["full"]["calls"] == 16
        demo = [story("A-2"), story("A-3", "A-2"), story("A-4", "A-2"), story("A-5", "A-3", "A-4"),
                story("A-6", label="human-only"), story("A-7", "A-6", label="human-gate")]
        common = dict(repo=str(repo), epic="A-1", dry_run=True)
        api("epic_preview", **common, stories=[story("A-2", "A-3"), story("A-3", "A-2")], error="cycle")
        dry = api("epic_preview", **common, stories=demo)
        assert dry["ready"] == ["A-2"] and dry["state"] == "dry-run" and "receipt" not in dry
        assert dry["stories"]["A-3"]["status"] == "blocked" and dry["stories"]["A-3"]["why"]
        assert len(dry["edges"]) == 5
        assert api("epic_preview", **common, stories=demo, profile="Work")["execution"]["epic_calls"] == 120
        assert api("epic_list")["runs"] == [] and not (home / "calls").exists()
        assert git("status", "--porcelain") == "?? local"
        external = begin("H-1", [story("H-2", label="human-gate", jiraStatus="Done"),
                                 story("H-3", "H-2")])
        waiting = wait(external)
        assert not waiting["ready"] and waiting["stories"]["H-2"]["jiraDone"]
        api("epic_resume", id=external, story="H-2", revision=waiting["revision"], error="blocked build")
        api("epic_done", id=external, story="H-2", revision=waiting["revision"])
        assert wait(external)["wave"] == ["H-3"]
        api("epic_finish", id=external)
        print("Dry-run graph, cycle rejection and explicit human confirmation of Jira Done passed")

        run_id = begin("A-1", demo, stack=True, concurrency=2, only=["A-2", "A-3", "A-4", "A-5"])
        run = wait(run_id)
        assert run["wave"] == ["A-2"] and run["stage"] == "wave", run
        assert api("epic_inspect", epic="A-1", repo=str(repo / ".")).get("id") == run_id
        other = home / "another-checkout"
        git("init", "-q", str(other))
        api("epic_inspect", epic="A-1", repo=str(other), error="another repository")
        assert api("epic_inspect", epic="A-1")["revision"] == run["revision"]
        print("Reopening by key checks the requested checkout before offering delivery")
        api("epic_decide", id=run_id, decision="approve", revision=0, error="changed")
        for expected in (["A-3", "A-4"], ["A-5"], []):
            api("epic_decide", id=run_id, decision="approve", revision=run["revision"])
            run = wait(run_id)
            assert run["wave"] == expected, run
        assert len(run["stories"]["A-5"]["stackedOn"]) == 2
        assert run["stories"]["A-5"]["localReviewId"].startswith("local:")
        assert all(run["stories"][key]["state"] == "built" for key in ("A-2", "A-3", "A-4", "A-5"))
        assert len(api("feature_list", parent=run_id)["runs"]) == 4
        assert run["usage"]["calls"] == 28, run["usage"]
        assert len(git("ls-remote", "--heads", "origin").splitlines()) == 1
        snapshot = api("epic_preview", **common)
        assert snapshot["id"] == run_id and snapshot["stories"]["A-2"]["state"] == "built"
        assert "receipt" not in snapshot and snapshot["state"] == "dry-run"
        assert api("epic_inspect", id=run_id)["revision"] == run["revision"]
        api("epic_integrate", id=run_id, error="main")
        api("epic_done", id=run_id, story="A-6")
        assert wait(run_id)["stories"]["A-6"]["state"] == "done"
        assert api("epic_preview", repo=str(repo), epic="A-1")["existing"]
        print("Diamond, wave approval, mixed routes, cumulative calls, local-only stacked children and human gate passed")

        approve(run["stories"]["A-2"])
        run = deliver(run_id, "pr", story="A-2")
        assert run["stories"]["A-2"]["pr"]["isDraft"]
        pulls = json.loads((home / "pulls.json").read_text())
        for pr in pulls.values():
            pr["state"] = "MERGED"
        (home / "pulls.json").write_text(json.dumps(pulls))
        api("epic_resume", id=run_id)
        run = wait(run_id)
        assert run["stories"]["A-2"]["state"] == "done"
        assert git("rev-parse", "HEAD") == initial
        print("Explicit draft PR and squash-merge reconciliation passed")

        paused = home / "hold-research"
        paused.touch()
        key = begin("B-1", [story("B-4"), story("B-2"), story("B-3")], unattended=True)
        for _ in range(100):
            if "B-2 codex researcher" in (home / "calls").read_text():
                break
            time.sleep(.1)
        else:
            raise AssertionError("No researcher")
        api("epic_resume", id=key, error="active controller")
        process.kill()
        process.wait(timeout=10)
        paused.unlink()
        start()
        wait(key, "interrupted")
        api("epic_resume", id=key)
        run = wait(key)
        assert run["stories"]["B-2"]["agentApproved"] and run["stories"]["B-3"]["state"] == "needs-human", run
        assert len(api("feature_list", parent=key)["runs"]) == 1
        assert run["stories"]["B-4"]["state"] == "needs-human" and "launch failed" in run["stories"]["B-4"]["needsHuman"]
        assert "candidate-" not in git("worktree", "list", "--porcelain")
        print("Controller lease, interrupted research, unattended deferral and one launch passed")

        hold_review = home / "hold-review"
        hold_review.touch()
        key = begin("D-1", [story("D-2")], unattended=True)
        for _ in range(300):
            if "D-2 codex reviewer" in (home / "calls").read_text():
                break
            time.sleep(.1)
        else:
            raise AssertionError("No active Feature child")
        process.kill()
        process.wait(timeout=10)
        hold_review.unlink()
        start()
        wait(key, "interrupted")
        api("epic_resume", id=key)
        run = wait(key)
        child = run["stories"]["D-2"]
        assert child["state"] == "needs-human" and not child["agentApproved"], child
        assert child["failureKind"] == "uncertain-assessment", child
        assert (home / "calls").read_text().count("D-2 codex reviewer") == 1
        original_child = child["child"]
        # Resuming Epic alone never authorizes a second ambiguous call.
        api("epic_resume", id=key)
        assert wait(key)["stories"]["D-2"]["state"] == "needs-human"
        assert (home / "calls").read_text().count("D-2 codex reviewer") == 1
        api("feature_review", id=original_child, revision=child["childRevision"])
        for _ in range(200):
            reviewed = api("feature_inspect", id=original_child)
            if reviewed["state"] == "complete":
                break
            time.sleep(.1)
        assert reviewed["agentApproved"], reviewed
        api("epic_resume", id=key)
        run = wait(key)
        child = run["stories"]["D-2"]
        assert child["child"] == original_child
        assert child["agentApproved"] and len(child["runs"]) == 1, child
        assert git("rev-list", "--count", initial + ".." + child["branch"]) == "1"
        assert (home / "calls").read_text().count("D-2 codex builder") == 1
        evidence = home / ".agent-teams/runs" / ("epic-flock-" + key) / "epic.json"
        progress = json.loads(evidence.read_text())["stories"]["D-2"]["flockProgress"]
        assert progress == dict(id=child["child"], slices=1, done=1, finished=True, failing=False)
        # Simulate a pre-existing run after its original terminal has closed.
        with sqlite3.connect(state / "workflows.sqlite3") as conn:
            for table, linked_id in (("flock_epics", key), ("feature_runs", child["child"])):
                conn.execute(f"UPDATE {table} SET body=json_set(body,'$.owner','expired-fixture') WHERE id=?", (linked_id,))
        assert api("epic_inspect", id=key)["ownerExpired"]
        api("epic_resume", id=key, reauthorize=True, revision=0, error="changed")
        api("epic_resume", id=key, reauthorize=True, revision=run["revision"])
        run = wait(key)
        assert run["owner"] is None and run["priorOwners"][-1]["owner"] == "expired-fixture"
        renewed = api("feature_inspect", id=child["child"])
        assert renewed["owner"] is None and renewed["priorOwners"][-1]["owner"] == "expired-fixture"
        print("Parent and child reauthorization after a terminal ends passed")
        print("Crash after commit restored the same Feature and did not duplicate work")

        key = begin("C-1", [story("C-2", label="human-gate"), story("C-3", "C-2")], branch="epic/demo")
        run = wait(key)
        assert run["stage"] == "setup"
        run = deliver(key, "integrate")
        assert run["tip"] == initial
        api("epic_resume", id=key)
        run = wait(key)
        api("epic_decide", id=key, revision=run["revision"], decision="approve")
        run = wait(key)
        assert run["stories"]["C-2"]["state"] == "built", run
        api("epic_integrate", id=key, error="approved")
        approve(run["stories"]["C-2"])
        stale = api("epic_integrate", id=key)
        moved = git("commit-tree", initial + "^{tree}", "-p", initial, "-m", "Concurrent branch update")
        git("push", "origin", moved + ":refs/heads/epic/demo")
        api("epic_integrate", id=key, receipt=stale["receipt"], error="moved")
        assert git("ls-remote", "--heads", "origin", "epic/demo").split()[0] == moved
        fail = home / "fail-verification"
        fail.touch()
        retry = api("epic_integrate", id=key)
        api("epic_integrate", id=key, receipt=retry["receipt"])
        failed = wait(key, "failed")
        assert not failed.get("delivery") and failed["deliveryError"]
        assert git("ls-remote", "--heads", "origin", "epic/demo").split()[0] == moved
        fail.unlink()
        # The destination can also change after approval, during the gate.
        # No stale write, permanent reservation or implicit reapproval.
        advance = home / "advance"
        concurrent = git("commit-tree", moved + "^{tree}", "-p", moved, "-m", "Move during gate")
        advance.write_text(f'git -C "$HOME/repo" push origin {concurrent}:refs/heads/epic/demo\n')
        retry = api("epic_integrate", id=key)
        api("epic_integrate", id=key, receipt=retry["receipt"])
        failed = wait(key, "failed")
        advance.unlink()
        assert git("ls-remote", "--heads", "origin", "epic/demo").split()[0] == concurrent
        assert not failed.get("delivery") and failed["deliveryError"], failed["error"]
        # Once an external write has started, retain its evidence for an
        # explicit operator decision even if the process returned failure.
        rejection = remote / "hooks/pre-receive"
        rejection.write_text("#!/bin/sh\nexit 1\n")
        rejection.chmod(0o700)
        retry = api("epic_integrate", id=key)
        api("epic_integrate", id=key, receipt=retry["receipt"])
        rejected = wait(key, "failed")
        rejection.unlink()
        assert rejected["delivery"]["attempted"] and rejected["delivery"]["verified"]
        api("epic_resume", id=key, abandon_delivery=True, revision=0, error="changed")
        api("epic_done", id=key, story="C-2", error="outstanding delivery")
        for extra in [{}, {"story":"C-4"}, {"story":"C-4", "retry_delivery":True}]:
            api("epic_resume", id=key, revision=rejected["revision"], error="outstanding delivery", **extra)
        assert git("ls-remote", "--heads", "origin", "epic/demo").split()[0] == concurrent
        stopped = api("epic_resume", id=key, abandon_delivery=True, revision=rejected["revision"])
        assert not stopped["delivery"] and stopped["decisions"][-1]["abandonedDelivery"] == rejected["delivery"]
        assert git("ls-remote", "--heads", "origin", "epic/demo").split()[0] == concurrent
        print("Moved tip during verification and withdrawal of ambiguous delivery passed")
        # Terminate HQ after the bare origin observes the push and before
        # the controller receives its result. The next run must reconcile
        # the already-verified candidate without a second external update.
        hook = remote / "hooks/post-receive"
        hook.write_text("""#!/bin/sh
cat >> "$HOME/pushed"
for tick in $(seq 1 200); do
    test -e "$HOME/release-push" && exit 0
    sleep .1
done
exit 1
""")
        hook.chmod(0o700)
        approval = api("epic_integrate", id=key)
        api("epic_integrate", id=key, receipt=approval["receipt"])
        for _ in range(200):
            if (home / "pushed").exists() and (home / "pushed").stat().st_size:
                break
            time.sleep(.1)
        else:
            raise AssertionError("No remote update")
        process.kill()
        process.wait(timeout=10)
        (home / "release-push").touch()
        start()
        interrupted = wait(key, "interrupted")
        claimed = interrupted["delivery"]["verified"]
        api("epic_resume", id=key, retry_delivery=True, revision=interrupted["revision"])
        run = wait(key)
        assert run["tip"] == claimed
        assert len((home / "pushed").read_text().splitlines()) == 1
        hook.unlink()
        print("Recovery after a lost push response did not repeat the remote update")
        assert run["stories"]["C-2"]["state"] == "integrated" and not run["ready"]
        assert git("ls-remote", "--heads", "origin", "epic/demo").split()[0] == run["tip"]
        api("epic_done", id=key, story="C-2")
        run = wait(key)
        assert run["wave"] == ["C-3"]
        api("epic_decide", id=key, revision=run["revision"], decision="reject")
        run = wait(key)
        ignored = Path(run["stories"]["C-2"]["worktree"]) / "private.env"
        (repo / ".git/info/exclude").write_text("private.env\n")
        ignored.write_text("must remain")
        api("epic_cleanup", id=key, keys=["C-2"], error="ignored")
        assert ignored.exists()
        ignored.unlink()
        run = deliver(key, "cleanup", keys=["C-2"])
        assert not Path(run["stories"]["C-2"]["worktree"]).exists()
        (repo / "README").write_text("updated\n")
        git("commit", "-am", "Target drift")
        git("push", "origin", "main")
        run = deliver(key, "refresh")
        assert run["refresh"]["localReviewId"].startswith("local:")
        approve(run["refresh"])
        previous = run["refresh"]
        drift = git("commit-tree", run["tip"] + "^{tree}", "-p", run["tip"], "-m", "Drift during review")
        git("push", "origin", drift + ":refs/heads/epic/demo")
        api("epic_integrate", id=key, error="moved")
        run = deliver(key, "refresh")
        assert run["refresh"]["stackBase"] == drift and Path(previous["worktree"]).exists()
        api("epic_integrate", id=key, error="approved")
        approve(run["refresh"])
        run = deliver(key, "integrate")
        assert run["refresh"] is None and run["tip"] == git("ls-remote", "--heads", "origin", "epic/demo").split()[0]
        assert "Follow-up" in api("epic_finish", id=key)["report"]
        print("Named branch, integration approval, human Done, cleanup and refresh passed")

        key = begin("F-1", [story("F-2", areas=["src"]), story("F-3", areas=["src/shared", "test"]),
                            story("F-4", areas=["test"])], max_retries=0, concurrency=2)
        run = wait(key)
        assert run["wave"] == ["F-2", "F-4"] and "F-2" in run["stories"]["F-3"]["deferred"]
        api("epic_decide", id=key, revision=run["revision"], decision="approve")
        run = wait(key)
        stuck = run["stories"]["F-2"]
        assert stuck["state"] == "needs-human" and stuck["continuations"] == 1, stuck
        assert len(stuck["runs"]) == 1 and not stuck["agentApproved"]
        assert run["stories"]["F-4"]["agentApproved"] and run["wave"] == ["F-3"]
        assert (home / "calls").read_text().count("F-3 codex researcher") == 1
        # A Stop confirmation from an earlier wave cannot cancel this one.
        api("epic_cancel", id=key, revision=run["revision"] - 1, error="changed")
        assert wait(key)["revision"] == run["revision"]
        assert api("epic_cancel", id=key)["state"] == "cancelled"
        api("epic_resume", id=key)
        run = wait(key)
        assert run["wave"] == ["F-3"]
        api("epic_decide", id=key, revision=run["revision"], decision="approve",
            edits={"F-3": "Implement approved revision"})
        run = wait(key)
        assert run["stories"]["F-3"]["brief"]["goal"] == "Implement approved revision"
        assert run["stories"]["F-3"]["agentApproved"]
        print("Overlap, bounded continuation, human escalation, independent progress and cancellation passed")
        # A manual Feature review supersedes the Epic's cached evidence,
        # even when every commit and the approval in the registry stayed put.
        reopened = run["stories"]["F-3"]
        approve(reopened)
        preview = api("epic_pr", id=key, story="F-3")
        api("feature_review", id=reopened["child"], text="Re-check every obligation")
        for _ in range(200):
            revised = api("feature_inspect", id=reopened["child"])
            if revised["state"] == "complete":
                break
            time.sleep(.1)
        else:
            raise AssertionError(revised.get("error"))
        api("epic_pr", id=key, receipt=preview["receipt"], error="Feature changed")
        api("epic_resume", id=key)
        refreshed = wait(key)
        assert refreshed["stories"]["F-3"]["childRevision"] == revised["revision"]
        assert not git("ls-remote", "--heads", "origin", reopened["branch"])
        print("Manual child review invalidated a stale delivery preview")

        def issue(key, labels):
            return dict(key=key, fields=dict(summary="Issue " + key, labels=labels, issuetype=dict(name="Story"),
                         status=dict(name="To Do", statusCategory=dict(key="new")), description="Fixture", issuelinks=[]))

        issues = {"J-1": issue("J-1", []), "J-2": issue("J-2", ["agent-auto"])}
        issues["J-1"]["fields"]["description"] = "Constraints: Stay offline"
        issues["J-2"]["fields"]["description"] = (
            "Constraints: Reuse existing settings\nOut of scope: New project\nVerify: exit 77"
        )
        (home / "jira.json").write_text(json.dumps(issues))
        (home / "lost-reply").touch()
        key = begin("J-1", jira_updates=True, unattended=True)
        run = wait(key)
        assert run["outbox"] and run["jiraWarning"]
        child = api("feature_inspect", id=run["stories"]["J-2"]["child"])
        assert child["agentApproved"] and child["brief"]["constraints"] == [
            dict(source="user", text="Stay offline"), dict(source="story", text="Reuse existing settings")]
        assert child["brief"]["exclusions"] == ["New project"]
        assert child["brief"]["suggestedChecks"] == ["exit 77"]
        assert "exit 77" not in str(child["gate"])
        api("epic_finish", id=key, error="queued")
        (home / "lost-reply").unlink()
        (home / "offline").touch()
        api("epic_resume", id=key)
        run = wait(key)
        assert run["jiraReadWarning"] and run["outbox"]
        (home / "offline").unlink()
        api("epic_resume", id=key)
        run = wait(key)
        assert not run["outbox"] and len(json.loads((home / "J-2.json").read_text())) == 1
        assert len(json.loads((home / "J-1.json").read_text())) == 1
        assert (repo / "local").read_text() == "must remain"
        print("Jira intake, transition, lost response and comment reconciliation passed")
        # A label change while the operator considers the research wave
        # invalidates the brief before any reservation or worker launch.
        issues = {"J-1": issue("J-1", []), "J-3": issue("J-3", ["agent-auto"])}
        (home / "jira.json").write_text(json.dumps(issues))
        api("epic_finish", id=key)
        key = begin("J-1")
        run = wait(key)
        assert run["wave"] == ["J-3"]
        issues["J-1"]["fields"]["description"] = "Constraints: Preserve old readers"
        (home / "jira.json").write_text(json.dumps(issues))
        api("epic_decide", id=key, revision=run["revision"], decision="approve")
        run = wait(key)
        assert run["wave"] == ["J-3"] and not run["stories"]["J-3"]["runs"]
        assert run["stories"]["J-3"]["brief"]["constraints"] == [
            dict(source="user", text="Preserve old readers")]
        issues["J-3"]["fields"]["labels"] = ["human-only"]
        (home / "jira.json").write_text(json.dumps(issues))
        api("epic_decide", id=key, revision=run["revision"], decision="approve")
        run = wait(key)
        assert not run["stories"]["J-3"]["runs"] and run["stories"]["J-3"]["state"] == "needs-human"
        print("Changed Jira epic constraints and story labels invalidated the pending wave")

        # New Jira work remains separate until the selected additions have
        # been checked twice, including all labels and blocker edges.
        issues["J-4"] = issue("J-4", ["agent-auto"])
        issues["J-5"] = issue("J-5", ["agent-auto"])
        (home / "jira.json").write_text(json.dumps(issues))
        amend = dict(id=key, revision=run["revision"])
        plan = api("epic_amend", **amend)
        assert {v["story"] for v in plan["items"]} == {"J-4", "J-5"}
        issues["J-4"]["fields"]["summary"] = "Changed scope"
        (home / "jira.json").write_text(json.dumps(issues))
        api("epic_amend", **amend, receipt=plan["receipt"], keys=["J-4"], error="scope changed")
        receipt = api("epic_amend", **amend)["receipt"]
        changed = api("epic_amend", **amend, receipt=receipt, keys=["J-4"])
        assert changed["newStories"] == ["J-5"] and changed["state"] == "waiting"
        assert changed["stories"]["J-4"]["runs"] == [] and changed["usage"] == run["usage"]
        api("epic_amend", **amend, receipt=receipt, keys=["J-5"], error="changed")
        api("epic_resume", id=key, revision=changed["revision"])
        current = wait(key)
        assert current["wave"] == ["J-4"]
        (home / "offline").touch()
        api("epic_decide", id=key, revision=current["revision"], decision="approve")
        held = wait(key)
        assert held["stage"] == "tracker" and held["jiraReadWarning"]
        assert not held["stories"]["J-4"]["runs"] and not held["admitted"]
        (home / "offline").unlink()
        api("epic_resume", id=key, revision=held["revision"])
        ready_again = wait(key)
        assert ready_again["wave"] == ["J-4"]
        (home / "fail-planner").touch()
        api("epic_decide", id=key, revision=ready_again["revision"], decision="approve")
        broken = wait(key)
        assert broken["stories"]["J-4"]["platformFailure"]
        (home / "fail-planner").unlink()
        issues["J-4"]["fields"]["labels"] = ["human-only"]
        (home / "jira.json").write_text(json.dumps(issues))
        api("epic_resume", id=key, revision=broken["revision"], story="J-4")
        withdrawn = wait(key)
        assert withdrawn["stories"]["J-4"]["state"]=="needs-human"
        assert withdrawn["usage"]["calls"] == broken["usage"]["calls"]
        print("Explicit scope, stale receipt, offline hold and fresh approval passed")

        (home / "fail-research").touch()
        scoped = begin("Q-1", [story("Q-2"), story("Q-3"), story("Q-4")], concurrency=3)
        prior = wait(scoped)
        assert all(r["retryResearch"] for r in prior["stories"].values())
        (home / "fail-research").unlink()
        calls = (home / "calls").read_text()
        api("epic_resume", id=scoped, story="Q-4", revision=prior["revision"])
        one = wait(scoped)
        assert one["wave"] == ["Q-4"] and one["stories"]["Q-2"]["retryResearch"]
        assert (home / "calls").read_text()[len(calls):].splitlines() == ["Q-4 codex researcher"]
        api("epic_resume", id=scoped, story="Q-4", revision=prior["revision"], error="changed")
        api("epic_decide", id=scoped, revision=one["revision"], decision="approve")
        built = wait(scoped)
        assert built["stories"]["Q-4"]["state"] == "built"
        assert built["stories"]["Q-3"]["retryResearch"]
        api("epic_resume", id=scoped, revision=built["revision"])
        pair = wait(scoped)
        assert pair["wave"] == ["Q-2", "Q-3"]
        api("epic_decide", id=scoped, revision=pair["revision"], decision="approve",
            keys=["Q-2"], defer_unselected=True, group_approvals=True)
        deferred = wait(scoped)
        assert deferred["groupApprovals"] and deferred["stage"] == "review"
        assert deferred["stories"]["Q-3"]["state"] == "ready" and deferred["deferredPass"] == ["Q-3"]
        api("epic_resume", id=scoped, revision=deferred["revision"])
        assert wait(scoped)["wave"] == ["Q-3"]
        print("Scoped retry, duplicate rejection, deferred choice and later resumption passed")
        api("epic_preview", repo=str(repo), epic="T-1", stories=[story("T-2")],
            profile="Work", codex=True, dry_run=True, error="Codex final reviewer")

        rolling = begin("R-1", [story("R-2"), story("R-3"), story("R-4")], concurrency=2)
        wave = wait(rolling)
        assert wave["wave"] == ["R-2", "R-3"]
        api("epic_decide", id=rolling, decision="approve", revision=wave["revision"])
        refill = wait(rolling)
        assert refill["wave"] == ["R-4"] and refill["stories"]["R-2"]["state"] == "running", refill["summary"]
        assert refill["stories"]["R-3"]["state"] == "built"
        api("epic_decide", id=rolling, decision="approve", revision=wave["revision"], error="changed")
        moved = git("commit-tree", "HEAD^{tree}", "-p", "HEAD", "-m", "Move while waiting")
        git("push", "origin", moved + ":refs/heads/main")
        api("epic_decide", id=rolling, decision="approve", revision=refill["revision"])
        fresh = wait(rolling)
        assert fresh["wave"] == ["R-4"] and fresh["stories"]["R-4"]["brief"]["tip"] == moved
        assert not fresh["stories"]["R-4"]["runs"]
        api("epic_decide", id=rolling, decision="approve", revision=fresh["revision"])
        for _ in range(200):
            if "R-4 codex builder" in (home / "calls").read_text():
                break
            time.sleep(.1)
        else:
            raise AssertionError("Independent build did not start")
        (home / "release-review").touch()
        finished = wait(rolling)
        assert all(row["state"] == "built" and len(row["runs"]) == 1 for row in finished["stories"].values())
        evidence = home / ".agent-teams/runs" / ("epic-flock-" + rolling) / "epic.json"

        def listed_after_month():
            old = time.time() - 30 * 86400
            os.utime(evidence, (old, old))
            request = urllib.request.Request(url.replace("/workflows", "/epics"),
                headers={"Authorization": "Bearer " + (state / "token").read_text().strip()})
            with urllib.request.urlopen(request, timeout=10) as result:
                return any(row["key"] == "R-1" for row in json.load(result)["entries"])

        assert listed_after_month()
        api("epic_finish", id=rolling)
        assert not listed_after_month()
        print("An active month-old epic remains in the workspace until completion")
        print("Attended refill, stale wave withdrawal and single launch passed")

        git("push", "origin", moved + ":refs/heads/epic/conflict")
        key = begin("M-1", [story("M-2")], branch="epic/conflict")
        wave = wait(key)
        api("epic_decide", id=key, decision="approve", revision=wave["revision"])
        row = wait(key)["stories"]["M-2"]
        approve(row)
        git("merge", "--ff-only", moved)
        (repo / "M-2.txt").write_text("Independent change")
        git("add", "M-2.txt")
        git("commit", "-m", "Conflicting addition")
        git("push", "origin", "HEAD:refs/heads/epic/conflict")
        before = git("rev-parse", "HEAD")
        plan = api("epic_integrate", id=key)
        api("epic_integrate", id=key, receipt=plan["receipt"])
        failure = wait(key, "failed")
        repair = failure["deliveryError"]["repair"]
        assert not failure["delivery"] and repair["base"] == before and repair["other"] == row["reviewedHead"]
        assert repair["files"] == "M-2.txt" and repair["worktree"] in failure["error"]
        path = repair["worktree"]
        assert git("-C", path, "status", "--porcelain") == "AA M-2.txt"
        assert git("-C", path, "rev-parse", "MERGE_HEAD") == repair["other"]
        assert git("-C", row["worktree"], "status", "--porcelain") == ""
        assert git("status", "--porcelain") == "?? local"
        assert git("ls-remote", "--heads", "origin", "epic/conflict").split()[0] == before
        (Path(path) / "M-2.txt").write_text("Human repair")
        api("epic_resume", id=key, revision=failure["revision"])
        resumed = wait(key)
        assert any(item.get("conflict", {}).get("repair") == repair for item in resumed["decisions"])
        assert path in api("epic_finish", id=key)["report"]
        assert (Path(path) / "M-2.txt").read_text() == "Human repair"
        print("Integration conflict retained for local repair through resume and close-out")

        # With one worker, only the in-flight call should finish during
        # graceful shutdown. Its validated brief must survive Resume.
        narrow = api("configure", name="Work", profile=dict(profile, parallel=1),
                     revision=configured["config"]["revision"])
        (home / "slow-research").touch()
        paused_id = begin("P-1", [story("P-2"), story("P-3"), story("P-4")], concurrency=3)
        def research_calls():
            return [s for s in (home / "calls").read_text().splitlines() if s.startswith("P-")]
        for _ in range(300):
            if research_calls():
                break
            time.sleep(.02)
        assert len(research_calls()) == 1
        process.terminate()
        process.wait(timeout=12)
        assert len(research_calls()) == 1
        (home / "slow-research").unlink()
        start()
        parked = wait(paused_id, "interrupted")
        assert sum(bool(v.get("brief")) for v in parked["stories"].values()) == 1
        api("epic_resume", id=paused_id, revision=parked["revision"])
        restored = wait(paused_id)
        assert restored["wave"] == ["P-2", "P-3", "P-4"]
        assert len(set(research_calls())) == len(research_calls()) == 3
        api("epic_finish", id=paused_id)
        print("Shutdown stopped queued calls and resumed only missing research")

        limited = dict(profile, epic_calls=30, provider_calls={"claude": 2, "codex": 30})
        updated = api("configure", name="Work", profile=limited, revision=narrow["config"]["revision"])
        rows = [story("L-2"), story("L-3"), story("L-4")]
        preview = api("epic_preview", epic="L-1", repo=str(repo), profile="Work", stories=rows,
                      concurrency=3, verify=["test -f README"])
        assert preview["estimatedCalls"] == 21 and "claude" in preview["budgetWarning"]
        assert preview["waveBudget"]["fit"] == 2
        run_id = api("epic_start", receipt=preview["receipt"])["id"]
        run = wait(run_id)
        budget = run["waveBudget"]
        assert budget["fit"] == 2 and budget["spent"] == {"codex": 3}
        assert budget["minimum"] == {"codex": 15, "claude": 3, "total": 18}
        api("epic_decide", id=run_id, decision="approve", revision=run["revision"], error="Only 2")
        grant = budget["grant"]
        assert grant["limits"] == {"claude": 3}
        api("epic_allowance", id=run_id, revision=run["revision"],
            grant=dict(grant, limits={"claude": 4}), error="changed")
        assert wait(run_id)["usage"]["calls"] == 3
        approved = api("epic_allowance", id=run_id, revision=run["revision"], grant=grant)
        api("epic_allowance", id=run_id, revision=run["revision"], grant=grant, error="changed")
        assert approved["state"] == "waiting" and approved["waveBudget"]["fit"] == 3
        assert approved["execution"]["provider_calls"]["claude"] == 2
        assert approved["allowance"] == {"claude": 3} and approved["usage"]["calls"] == 3
        api("epic_decide", id=run_id, decision="approve", revision=approved["revision"])
        result = wait(run_id)
        assert result["usage"]["calls"] == 21 and all(s["state"] == "built" for s in result["stories"].values())
        assert not result["waveBudget"].get("grant") and not result.get("budgetWarning")
        api("epic_finish", id=run_id)

        another = begin("L-1", rows, concurrency=3, unattended=True)
        paused = wait(another)
        assert paused["stage"] == "wave" and paused["waveBudget"]["fit"] == 2
        assert paused["usage"]["calls"] == 3
        limited["provider_calls"]["claude"] = 4
        api("configure", name="Work", profile=limited, revision=updated["config"]["revision"])
        raised = wait(another)
        assert raised["waveBudget"]["grant"]["profile"]
        api("epic_allowance", id=another, revision=raised["revision"], grant=raised["waveBudget"]["grant"])
        restored = wait(another)
        assert restored["usage"]["calls"] == 3 and restored["execution"]["provider_calls"]["claude"] == 4
        api("epic_finish", id=another)
        print("Wave admission, explicit scoped grants, unattended pause and profile reapproval passed")

        library = api("list")
        exported = library["definitions"]["epic"]
        saved = api("save", name="delivery-copy", revision=library["config"]["revision"], **exported)
        paired = []
        for options in [{}, {"program": "delivery-copy"}]:
            run_id = begin("V-1", [story("V-2")], **options)
            wave = wait(run_id)
            assert wave["wave"] == ["V-2"] and wave["usage"]["calls"] == 1
            api("epic_decide", id=run_id, revision=wave["revision"], decision="approve")
            run = wait(run_id)
            row = run["stories"]["V-2"]
            child = api("feature_inspect", id=row["child"])
            assert child["strategy"] == run["strategy"]["child"] and child["parent"] == run_id
            assert child["program"] == run["program"] and row["state"] == "built"
            assert run["usage"]["calls"] == 7
            paired.append((run["strategy"], run["execution"], run["minimumByProvider"], child["gate"]))
            api("epic_finish", id=run_id)
        assert paired[0] == paired[1]

        hold_review.touch()
        key = begin("VX-1", [story("VX-2")], unattended=True, program="delivery-copy")
        for _ in range(300):
            if "VX-2 codex reviewer" in (home / "calls").read_text():
                break
            time.sleep(.1)
        else:
            raise AssertionError("No active delegated reviewer")
        process.kill()
        process.wait(timeout=10)
        hold_review.unlink()
        start()
        wait(key, "interrupted")
        api("epic_resume", id=key)
        interrupted = wait(key)["stories"]["VX-2"]
        assert interrupted["failureKind"] == "uncertain-assessment" and not interrupted["agentApproved"]
        assert (home / "calls").read_text().count("VX-2 codex reviewer") == 1
        api("epic_finish", id=key)

        if library["dynamic"]:
            rows = [story("W-2"), story("W-3")]
            stale = api("epic_preview", repo=str(repo), profile="Work", epic="W-1", stories=rows,
                        program="delivery-copy", verify=["test -f README"])
            source = """return {steps:[
              {op:'prioritize',order:ctx.input.stories.map(s=>s.key).sort().reverse()},
              {op:'research',width:1,batches:1,prompt:'Locate risky interactions.'}
            ]};"""
            api("save", name="delivery-copy", revision=saved["config"]["revision"], **dict(exported, source=source))
            api("epic_start", receipt=stale["receipt"], error="definition changed")
            run = wait(begin("W-1", rows, program="delivery-copy"), "complete")
            assert run["researched"] == ["W-3"] and run["usage"]["calls"] == 1
            assert not any(row.get("child") for row in run["stories"].values())
            (home / "fail-research").touch()
            key = begin("Q-80", [story("Q-81"), story("W-82")], concurrency=2,
                        program="adhoc", **dict(exported, source=source.replace("width:1", "width:2")))
            paused = wait(key)
            assert paused["stories"]["Q-81"]["retryResearch"] and "Q-81" in paused["report"]
            assert paused["researched"] == ["W-82"]
            (home / "fail-research").unlink()
            api("epic_resume", id=key, revision=paused["revision"])
            resumed = wait(key, "complete")
            assert set(resumed["researched"]) == {"W-82", "Q-81"} and "Q-81" in resumed["report"]
            assert (home / "calls").read_text().count("W-82 codex researcher") == 1
            assert (home / "calls").read_text().count("Q-81 codex researcher") == 2
            api("epic_preview", repo=str(repo), profile="Work", epic="W-1", stories=rows,
                program="adhoc", verify=["test -f README"], error="concurrency",
                **dict(exported, source=source.replace("width:1", "width:7")))
            capped = dict(profile, provider_calls={"codex": 1})
            api("configure", name="Work", profile=capped, revision=api("list")["config"]["revision"])
            key = begin("WA-1", [story("WA-2"), story("WA-3")], concurrency=2,
                        program="adhoc", **dict(exported, source=source.replace("width:1", "width:2")))
            held = wait(key)
            assert held["stage"] == "allowance" and held["researchHeld"]
            assert held["researched"] == ["WA-3"] and "WA-3" in held["report"]
            approved = api("epic_allowance", id=key, revision=held["revision"], grant=held["waveBudget"]["grant"])
            api("epic_resume", id=key, revision=approved["revision"])
            released = wait(key, "complete")
            assert released["researched"] == ["WA-3", "WA-2"] and released["usage"]["calls"] == 2
        print("PASS renamed Epic, pinned child approvals and edited research-only strategy")

    finally:
        if process and process.poll() is None:
            process.terminate()
            process.wait(timeout=10)


if __name__ == "__main__":
    name = Path(sys.argv[0]).name
    if name in ("gh", "codex", "claude", "tuicr-reviews", "acli"):
        fake_tool(Path.home(), name, sys.argv[1:])
    else:
        with tempfile.TemporaryDirectory() as temp:
            run(Path(sys.argv[1]).resolve(), Path(temp))
