"""Exercise native Epic source refresh, graph parity and cache handoffs offline."""
from contextlib import contextmanager
from http.client import HTTPConnection
import json
import os
from pathlib import Path
import runpy
import subprocess
import sys
import time

root = Path(os.environ["COLLIE_SERVER_STATE"])
assert root == Path.home() and not any(root.iterdir())
sys.path.insert(0, "../scripts/reference")
import hq_epic
from hq_epic_sources import Cache, PullEvidence

fixture = runpy.run_path("../scripts/test-epic-cache.py")
issues = {
    "EPIC-1": {"summary": "Tracker title"},
    "EPIC-2": {"summary": "Reopened", "parent": "EPIC-1", "links": [
        {"type": {"name": "Blocks"}, "outwardIssue": {"key": "EPIC-3"}}]},
    "EPIC-3": {"summary": "Dependent", "parent": "EPIC-1"},
    "EPIC-4": {"summary": "Tracker only", "parent": "EPIC-1", "links": [
        {"type": {"name": "Blocks"}, "inwardIssue": {"key": "OTHER-9", "fields": {
            "summary": "Already shipped", "status": {"name": "Done", "statusCategory": {"key": "done"}}}}}]},
}
acli, tools = fixture["fake_acli"](root, issues)
acli.write_text(acli.read_text().replace("args = sys.argv[1:]", """args = sys.argv[1:]
if args == ["jira", "auth", "status"]:
    print("Site: fixture.atlassian.net")
    sys.exit(0)"""))
gh = tools / "gh"
gh.write_text(r"""#!/usr/bin/env python3
import json, os, re, sys
from pathlib import Path
query = sys.argv[-1]
assert "query CollieEpicPulls" in query and os.getenv("GH_PROMPT_DISABLED") == "1"
root = Path.home()
with (root / "github-calls").open("a") as handle:
    print("called", file=handle)
if (root / "failed").exists():
    sys.exit("Private provider details")
data = {"exact": {}}
for alias, key in re.findall(r'(s[0-9]+): search\(query:"repo:[^ ]+ is:pr in:title ([A-Z0-9-]+)', query):
    data[alias] = {"nodes": []}
    if key == "EPIC-5":
        data[alias]["nodes"] = [dict(number=12, state="OPEN", title="EPIC-50 unrelated"),
                                 dict(number=11, state="OPEN", title="EPIC-5: Replace", reviewDecision="APPROVED")]
for alias, number in re.findall(r"(p[0-9]+): pullRequest\(number:(\d+)\)", query):
    data["exact"][alias] = dict(number=int(number), state="MERGED", title="Shipped")
print(json.dumps({"data": data}))
""")
gh.chmod(0o700)
config = root / ".config/collie/epic.json"
config.parent.mkdir(parents=True)
config.write_text(json.dumps({"jira": "acli"}))
record = root / ".agent-teams/runs/epic-EPIC-1/epic.json"
record.parent.mkdir(parents=True)
data = {"repo": "sample/app", "stories": {
    "EPIC-2": {"pr": {"number": 10}, "label": "human-gate"},
    "EPIC-3": {}, "EPIC-5": {}, "EPIC-7": {"stackedOn": {"EPIC-3": "sha"}},
    "EPIC-11": {"state": "built", "blockedBy": ["EPIC-2", "EPIC-3", "EPIC-4", "OTHER-9"]},
    "EPIC-13": {"blockedBy": ["EPIC-14"]}, "EPIC-14": {"blockedBy": ["EPIC-13"]},
    "EPIC-15": {"needsHuman": {"why": "Check the release"}, "state": "needs-human"},
}}
record.write_text(json.dumps(data))
env = dict(os.environ, PATH=f"{tools}:/usr/bin:/bin")

@contextmanager
def serve():
    child = subprocess.Popen([sys.argv[1], "serve", "--port", "0"],
                             env=env, stdout=subprocess.PIPE, text=True)
    try:
        address = child.stdout.readline().split()[-1]
        auth = "Bearer " + (root / "token").read_text().strip()
        def get(path="/detail?key=EPIC-1", etag=None):
            client = HTTPConnection(address, timeout=4)
            try:
                headers = {"Authorization": auth}
                if etag:
                    headers["If-None-Match"] = etag
                client.request("GET", "/v1/epics" + path, headers=headers)
                response = client.getresponse()
                if etag:
                    assert response.status == 304, response.status
                    return
                payload = json.loads(response.read())
                assert response.status == 200, payload
                return payload, response.getheader("ETag")
            finally:
                client.close()
        yield get
    finally:
        child.terminate()
        child.wait(timeout=8)

def settle(get):
    deadline = time.monotonic() + 8
    while True:
        result, tag = get()
        if not result["sources_pending"]:
            return result, tag
        assert time.monotonic() < deadline, result
        time.sleep(.04)

def cached(name):
    path = root / f"epic-{name}.json"
    assert path.stat().st_mode & 0o777 == 0o600
    return json.loads(path.read_text())[0]["evidence"]

with serve() as get:
    get("")
    model, tag = settle(get)
    assert not model["issues"], model
    assert model["tracker_origin"] == "https://fixture.atlassian.net"
    assert model["title"] == get("")[0]["entries"][0]["title"] == "Tracker title"
    assert model["stories"]["EPIC-2"]["status"] == "you"
    assert model["stories"]["EPIC-3"]["words"] == "Waits on EPIC-2 (needs you)"
    assert model["stories"]["EPIC-5"]["pr"]["number"] == 11
    assert model["stories"]["EPIC-4"]["words"] == "Dependencies landed"
    assert tag
    get(etag=tag)
    tracker = cached("jira")
    pulls = {key: value["pull"] for key, value in cached("github").items()}
    expected = hq_epic.derive(data, data["repo"], {}, pulls, {}, tracker["stories"], tracker["outside"])
    for key, value in expected.items():
        assert value == model[key], (key, value, model[key])
    assert fixture["views"](tools) == ["EPIC-2", "EPIC-3", "EPIC-4"]
    assert cached("titles")["EPIC-1"] == "Tracker title"

# Read and rewrite the actual Rust cache with the rollback implementation.
path = root / "epic-github.json"
cache = Cache("GitHub", None, 90, path)
saved = cache.peek(("EPIC-1", "sample/app"))
assert isinstance(saved["EPIC-2"], PullEvidence) and saved["EPIC-2"].requested == 10
cache.save()
assert cached("github")["EPIC-2"]["pull"]["number"] == 10
calls = (root / "github-calls").read_bytes()
with serve() as get:
    restored, _ = get()
    assert restored == model and (root / "github-calls").read_bytes() == calls
    (tools / "changed").write_text("EPIC-3")
    (root / "failed").touch()
    data["stories"]["EPIC-2"]["pr"]["number"] = 21
    record.write_text(json.dumps(data))
    pending, _ = get("/detail?key=EPIC-1&force=1")
    assert pending["sources_pending"] and pending["stories"]["EPIC-2"]["pr"] is None
    failed, _ = settle(get)
    assert failed["stories"]["EPIC-2"]["pr"] is None and failed["issues"]
    assert "Private provider" not in str(failed)
    assert failed["stories"]["EPIC-5"]["pr"]["number"] == 11
    assert fixture["views"](tools) == ["EPIC-2", "EPIC-3", "EPIC-3", "EPIC-4"]
    (root / "failed").unlink()
    get("/detail?key=EPIC-1&force=1")
    fresh, _ = settle(get)
    assert fresh["stories"]["EPIC-2"]["pr"]["number"] == 21
print("PASS native Epic graph, Jira link reuse, exact PR switching and cross-version restart")
