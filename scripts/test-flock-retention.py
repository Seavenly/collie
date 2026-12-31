"""Exercise a real approval across server upgrades. Run prepare, check and finish
with the same private disposable directory. The server exits between phases.
"""
import importlib.util
import json
from pathlib import Path
import shutil
import sys
import time
import uuid

spec = importlib.util.spec_from_file_location("feature", Path(__file__).with_name("test-flock-feature.py"))
f = importlib.util.module_from_spec(spec)
spec.loader.exec_module(f)
server, directory, phase = sys.argv[1:]
home = f.home = Path(directory).resolve()
assert home.is_dir() and home.stat().st_mode & 0o077 == 0
assert phase in ("prepare", "check", "finish")
record = home / "checkpoint.json"
if phase == "prepare":
    assert not list(home.iterdir())
else:
    saved = json.loads(record.read_text())
    assert saved["home"] == str(home)
f.SERVER = home / "collie-server"
shutil.copy(Path(server).resolve(), f.SERVER)
f.state = home / "state"
f.repo = home / "trial"
f.env = dict(HOME=str(home), PATH=f"{home}:/usr/bin:/bin", COLLIE_SERVER_STATE=str(f.state))
f.gate = dict(suiteCmd="python3 test_answer.py", focusedTestCmd="python3 {files}", timeoutSec=10)
if phase == "prepare":
    f.repo.mkdir()
    for name in ("claude", "codex", "tuicr-reviews"):
        tool = home / name
        tool.write_text(f.ADAPTER)
        tool.chmod(0o700)
    f.git("init", "-q", "-b", "main")
    f.git("config", "user.name", "Test")
    f.git("config", "user.email", "test@example.invalid")
    (f.repo / "answer.txt").write_text("1\n")
    (f.repo / "test_answer.py").write_text("from pathlib import Path\nassert Path('answer.txt').read_text().strip() == '1'\n")
    f.git("add", ".")
    f.git("commit", "-q", "-m", "Initial")
f.start()
try:
    if phase == "prepare":
        def route(name):
            return dict(provider=name, model="fixture-" + name, effort="high")
        config = f.api("configure", name="Work", profile=dict(
            roles=dict(reviewer=route("claude"), auditor=route("codex")),
            allowed=["codex", "claude"], calls=24, parallel=2, seconds=30))
        assert "error" not in config, config
        start = f.api("events")
        feature = f.launch(gated=True)
        waiting = f.wait(feature, "waiting")
        other = f.launch(goal="Clarify the expected answer", grill=True, gated=True)
        interview = f.wait(other, "waiting")
        assert interview["stage"] == "interview"
        unused = f.preview()
        epic = f.api("epic_preview", repo=str(f.repo), profile="Work", epic="DEMO-10", verify=["python3 test_answer.py"],
                     stories=[dict(key="DEMO-11", label="agent-auto", summary="Return 42")])
        assert "receipt" in epic, epic
        saved = dict(home=str(home), created=time.time(), id=feature, revision=waiting["revision"],
                     usage=waiting["usage"], stage=waiting["stage"], plan=waiting["plan"],
                     interview={key: interview[key] for key in ("id", "stage", "revision", "usage", "question")},
                     feature=unused["receipt"], epic=epic["receipt"], expires=max(unused["expires"], epic["expires"]),
                     stream=start["stream"], cursor=start["cursor"])
        record.write_text(json.dumps(saved))
    waiting = f.wait(saved["id"], "waiting")
    for key in ("revision", "usage", "stage", "plan"):
        assert waiting[key] == saved[key], (key, waiting[key], saved[key])
    assert not any(item["active"] for item in waiting["usage"]["items"])
    events = f.api("events", stream=saved["stream"], after=saved["cursor"])
    expected = [(saved["id"], saved["revision"])]
    # Older checkpoints contain just the plan. They should also survive an upgrade.
    interview = saved.get("interview")
    if interview:
        paused = f.wait(interview["id"], "waiting")
        assert all(paused[key] == value for key, value in interview.items())
        expected.append((interview["id"], interview["revision"]))
    assert [(item["id"], item["revision"]) for item in events["events"]] == expected, events
    catalog = f.api("list")["features"]
    assert {row["id"]: row["stage"] for row in catalog} == {
        run["id"]: run["stage"] for run in (saved, interview) if run
    }
    history = f.api("search", flock=True, filter="waiting")["matches"]
    assert {row["id"] for row in history} == {key for key, _ in expected}
    if time.time() > saved["expires"]:
        for kind in ("feature", "epic"):
            rejected = f.api(kind + "_start", receipt=saved[kind], key=str(uuid.uuid4()))
            assert rejected.get("error") and "id" not in rejected, rejected
        assert not f.api("epic_list")["runs"]
        assert len(f.api("feature_list")["runs"]) == len(expected)
    if phase == "finish":
        assert time.time() > saved["expires"]
        if interview:
            stale = dict(id=interview["id"], revision=interview["revision"])
            cancelled = f.api("feature_cancel", **stale)
            assert cancelled["state"] == "cancelled"
            assert f.api("feature_decide", **stale, decision="approve").get("error")
        request = dict(id=saved["id"], revision=saved["revision"], decision="approve")
        approval = f.api("feature_decide", **request)
        assert not approval.get("error"), approval
        result = f.wait(saved["id"])
        duplicate = f.api("feature_decide", **request)
        assert duplicate.get("error") and "id" not in duplicate, duplicate
        assert (Path(result["worktree"]) / "answer.txt").read_text().strip() == "42"
        assert (f.repo / "answer.txt").read_text().strip() == "1"
        latest = f.api("events", stream=saved["stream"], after=events["cursor"])["events"]
        states = [(saved["id"], "complete")]
        if interview:
            states.insert(0, (interview["id"], "cancelled"))
        assert [(row["id"], row["state"]) for row in latest] == states, latest
    print("PASS", phase, "after", round(time.time() - saved["created"]), "seconds",
          "expired previews checked" if time.time() > saved["expires"] else "approvals pending")
finally:
    f.process.terminate()
    f.process.wait(timeout=10)
