"""Drive the real server with isolated local Rex and Codex commands and a legacy database."""
from concurrent.futures import ThreadPoolExecutor
from datetime import date, timedelta
import fcntl
import gzip
from http.client import HTTPConnection
import json
import os
from pathlib import Path
import runpy
import sqlite3
import subprocess
import sys
import time

root = Path(os.environ["COLLIE_SERVER_STATE"])
assert root == Path.home() and not any(root.iterdir()), "Use cargo test with a disposable home"
sys.path.insert(0, "../scripts")
fixture = runpy.run_path("../scripts/test-engineering.py")
eng = fixture["eng"]
host = fixture["host"]
article, edition = fixture["article"], fixture["edition"]
bin_dir = root / "bin"
bin_dir.mkdir()
config = root / ".config/collie/engineering.json"
config.parent.mkdir(parents=True)
config.write_text(json.dumps(dict(model="fixture", interests="compiler tools", collie_checkout=str(root))))
for name in ("src/client.rs", "android/AndroidManifest.xml", "scripts/bootstrap.sh"):
    path = root / name
    path.parent.mkdir()
    path.touch()
path.write_text("revision=" + "b"*40 + "\n")
rex = bin_dir / "rex"
# Rex consumes the JSON request before responding. Exiting early races
# the server's stdin write and makes the version look unavailable.
rex.write_text('#!/bin/sh\ncat >/dev/null\necho \'{"rex_version":"1.0.1"}\'\n')
rex.chmod(0o700)
codex = bin_dir / "codex"
codex.write_text(f"#!{sys.executable}\n" + """
import json,sys,time
from pathlib import Path
home = Path.home()
sys.stderr = (home / "fixture-errors").open("a")
args = sys.argv
job = json.load(sys.stdin)["job"]
lens = job["lens"]
prompt = json.dumps(job)
assert str(home) not in prompt
assert args[args.index("--model")+1] == "fixture"
assert args[args.index("--sandbox")+1] == "read-only"
assert {"features.shell_tool=false","--ephemeral","--ignore-user-config","--ignore-rules"} <= set(args)
assert ('web_search="live"' in args) == (lens == "investigate")
schema = json.loads(Path(args[args.index("--output-schema")+1]).read_text())
with (home/"calls").open("a") as f:
    print(lens,file=f)
deadline = time.monotonic()+6
while (home/"hold").exists() and time.monotonic()<deadline:
    time.sleep(.01)
output,hits = json.loads((home/"output").read_text())
response = dict(summary="Evidence",tasks=[],gaps=[],findings=[])
if lens == "investigate":
    assert set(job) == {"task","lens"} and "model-20" not in prompt and "b"*40 not in prompt
    if "compiler tools" in prompt:
        (home/"industry").write_text(job["task"])
    if "superlogical.com/rex/changelog" in prompt:
        assert "github.com/anomalyco/rune" in prompt
        (home/"dependencies").touch()
    response["findings"] = [dict(claim="New report",source=h["url"],origin=h["url"],evidence="Dated") for h in hits]
    print(json.dumps(dict(type="item.started",item=dict(type="web_search",results=output["stories"]))))
    print(json.dumps(dict(type="item.completed",item=dict(type="web_search",results=hits))))
elif lens == "challenge":
    assert job["data"]["record"]["entries"]
    if job["data"].get("allowCheck"):
        response["tasks"] = ["Check the original release date"]
else:
    assert lens == "synthesis" and job["format"] == "edition"
    assert job["data"]["version"] == "1.0.1" and job["data"]["pin"] == "b"*40
    assert [e["lens"] for e in job["data"]["record"]["entries"]] == ["investigate","investigate","challenge","investigate","challenge"]
    (home/"prompt").write_text(json.dumps(job["data"],ensure_ascii=False,separators=(",",":")))
    assert schema["properties"]["stories"]["items"]["additionalProperties"] is False
    assert {"lesson", "kind", "start_seconds", "end_seconds"} <= set(schema["properties"]["stories"]["items"]["required"])
    assert "idea" not in schema["properties"]["stories"]["items"]["required"]
    assert {"recommendations","pick_event","pick_reason"} <= set(schema["required"])
    response = dict(pick_event="",pick_reason="",recommendations=[]) | output
    for story in response["stories"]:
        story.pop("idea",None)
        story.setdefault("lesson",story["event"])
        story.setdefault("kind","news")
        story.setdefault("start_seconds",0)
        story.setdefault("end_seconds",0)
Path("result.json").write_text(json.dumps(response,ensure_ascii=False))
""")
codex.chmod(0o700)
env = dict(os.environ, PATH=str(bin_dir) + os.pathsep + os.environ["PATH"])
with host["open_db"](root):
    pass
db = sqlite3.connect(root / "attention.sqlite3")
db.row_factory = sqlite3.Row
now = int(time.time())
for n in range(20, 28):
    assert not eng.publish(db, *edition(article(n)), now)
db.execute("UPDATE engineering_stories SET saved=1, rating=1")
db.commit()


def propose(output, urls=None):
    if urls is None:
        urls = [story["url"] for story in output["stories"]]
    (root / "output").write_text(json.dumps([output, [dict(url=url) for url in urls]]))


def request(action="read", *, status=200, auth=True, encoding="identity", **body):
    client = HTTPConnection(address, timeout=6)
    try:
        client.request("POST", "/v1/today/engineering", json.dumps(dict(action=action, **body)),
                       {"Authorization": "Bearer " + (token if auth else "bad"),
                        "Content-Type": "application/json", "Accept-Encoding": encoding})
        response = client.getresponse()
        payload = response.read()
        assert response.status == status, (response.status, payload)
        if status == 404:
            return
        if encoding == "gzip":
            assert response.getheader("Content-Encoding") == "gzip"
            payload = gzip.decompress(payload)
        else:
            assert response.getheader("Content-Encoding") is None
        assert len(payload) < 128*1024
        return json.loads(payload)
    finally:
        client.close()


def workflow(action, **fields):
    client = HTTPConnection(address, timeout=6)
    try:
        client.request("POST", "/v1/workflows", json.dumps(dict(action=action, **fields)),
                       {"Authorization": "Bearer " + token, "Content-Type": "application/json"})
        response = client.getresponse()
        result = json.loads(response.read())
        assert response.status == 200 and "error" not in result, result
        return result
    finally:
        client.close()


def wait(predicate):
    deadline = time.monotonic()+8
    while not predicate():
        if (root / "fixture-errors").exists():
            error = (root / "fixture-errors").read_text()
            assert not error, error
        assert time.monotonic() < deadline, request()
        time.sleep(.02)


def settled():
    # Check the first completed snapshot. A second read can hide a late link.
    page = None

    def done():
        nonlocal page
        page = request()
        return not page["running"]

    wait(done)
    assert page["trail"] == page["run"]
    if not page["message"]:
        assert page.get("edition_trail") == page["run"], (page["edition"], page.get("edition_trail"))
    assert {k: v for k, v in page.items() if k not in ("trail", "edition_trail")} == eng.page(db, {}, int(time.time()))
    return page


def generate():
    last = request()["run"]
    assert request("generate", run=last)["running"]
    return settled()


lease = (root / "workflows.lock").open("a")
fcntl.flock(lease, fcntl.LOCK_EX)
child = subprocess.Popen([sys.argv[1], "serve", "--port", "0"],
                         env=env, stdout=subprocess.PIPE, text=True)
try:
    address = child.stdout.readline().strip().split()[-1]
    token = (root / "token").read_text().strip()
    request(status=404, auth=False)
    assert request() == eng.page(db, {}, now)
    # Existing editions remain readable while a previous scheduler owns the lease.
    request("generate", run="", status=503)
    assert not request()["run"]
    lease.close()
    for invalid in (True, -1, "0", 2**63):
        request(cursor=invalid, status=409)
    request("rating", story=1, value=True, status=409)
    request("saved", story=1, value=0, view="bad", status=409)
    assert request(view="saved") == eng.page(db, dict(view="saved"), now)
    older = request(view="saved")["older"]
    for story in (1, 2):
        current = request("saved", view="saved", cursor=older, value=0, story=story)
        assert current == eng.page(db, dict(view="saved", cursor=older), now)
    assert len(current["stories"]) == 6
    result, _ = fixture["featured"]()
    result["recommendations"][0]["area"] = "Collie"
    result["stories"].reverse()
    result["stories"].append(article(3))
    propose(result, [article(1)["url"], article(2)["url"]])
    gate = root / "hold"
    gate.touch()
    with ThreadPoolExecutor(max_workers=4) as pool:
        runs = list(pool.map(lambda _: request("generate", run=""), range(4)))
    assert len({run["run"] for run in runs}) == 1
    run = runs[0]["run"]
    assert all(page["trail"] == run for page in runs)
    assert request(run=run, checking=True)["stories"] == []
    assert len(request(view="saved")["stories"]) == 6
    wait(lambda: (root / "calls").exists())
    active = workflow("trails_list", filter="active")["runs"]
    assert len(active) == 1 and active[0]["id"] == run and active[0]["kind"] == "research", active
    assert active[0]["program"] == "engineering" and "Engineering brief" in active[0]["target"]
    assert request()["trail"] == run
    live = workflow("inspect", id=run)
    assert live["state"] == "running" and live["steps"][0]["state"] == "running"
    assert "model-20" not in json.dumps(live)
    gate.unlink()
    page = settled()
    assert not page["message"] and page["collie_checkout"] == str(root), page
    assert [s["event"] for s in page["stories"]] == ["model-1","model-2"]
    assert page["edition_trail"] == run
    first_edition = page["edition"]
    recorded = workflow("trails_inspect", id=run, junction=True)["run"]
    assert recorded["state"] == "complete" and recorded["engineeringEdition"] == first_edition, recorded
    finished = workflow("inspect", id=run)
    assert len(finished["steps"]) == 6 and finished["report"]["findings"]
    assert all("context" not in finished[key] for key in ["research","input"])
    assert "model-20" not in json.dumps(finished)
    first, second = page["stories"]
    assert (root/"dependencies").exists()
    first_prompt = (root / "prompt").read_text() + (root / "industry").read_text()
    assert eng.SEARCHES[0] in first_prompt and eng.SEARCHES[1] in first_prompt
    assert str(date.today() - timedelta(days=6)) in first_prompt
    assert "Lead the summary" in first_prompt and "The Peterman Post" in first_prompt
    assert second["summary"].startswith("12:34-15:04 · ") and second["duration"] == "28 min"
    assert first["related_url"] == second["url"] and first["pick"] == result["pick_reason"]
    request("idea_saved", value=1, story=second["id"], status=409)
    assert request("idea_saved", value=1, story=first["id"], view="ideas")["stories"][0]["idea_saved"]
    assert request("rating", value=-1, story=first["id"])["stories"][0]["rating"] == -1
    assert request("generate", run="")["run"] == run and (root / "calls").read_text().splitlines() == [
        "investigate","investigate","challenge","investigate","challenge","synthesis"]
    empty = generate()
    assert "No new" in empty["message"]
    assert empty["trail"] != run and empty["edition_trail"] == run
    prompt = (root / "prompt").read_text() + (root / "industry").read_text()
    assert eng.SEARCHES[0] not in prompt and eng.SEARCHES[2] in prompt
    assert "agree-on-checkpoints" in prompt and second["summary"] in prompt
    assert "model-1" in prompt and '"AI models":7' in prompt
    paper = dict(article(10), url="https://arxiv.org/abs/2611.12345v1")
    pdf = dict(article(11), url="https://arxiv.org/pdf/2611.12345v1.pdf")
    propose(edition(paper)[0], [pdf["url"]])
    assert "Could not verify" in generate()["message"]
    propose(edition(paper, pdf, dict(article(12),published=str(date.today()-timedelta(days=45))))[0])
    assert [s["event"] for s in generate()["stories"]] == ["model-10"]
    for event in ("rex-mac-1.0.1", "rex-mac-1.0.2"):
        entry = dict(article(), title=event, event=event, url="https://www.superlogical.com/rex/changelog?platform=mac")
        propose(edition(entry)[0])
        assert generate()["stories"][0]["event"] == event
    assert db.execute("SELECT count(*) FROM brief_events WHERE publication='engineering'").fetchone()[0] == 6
    assert db.execute("SELECT count(*) FROM brief_events WHERE level='warning'").fetchone()[0] == 1
    # Fill fields retained by the structured editor beyond the gzip threshold.
    items = [dict(article(n), title="𠮷"*136+str(n), author="𠮷"*100,
                  detail="𠮷"*700, summary="𠮷"*450) for n in range(40,46)]
    propose(edition(*items)[0])
    large = generate()
    assert len(large["stories"]) == 6 and large == request(encoding="gzip") == request(encoding="gzip;q=0")
    for candidates, expected in fixture["editorial_cases"]():
        propose(edition(*candidates)[0])
        stories = generate()["stories"]
        assert [s["event"] for s in stories] == [f"model-{n}" for n in expected], stories
        assert all("lesson" not in s for s in stories)
        if 80 in expected:
            assert stories[-1]["summary"].startswith("59:59-1:01:40 · ")
    assert request(cursor=first_edition)["edition_trail"] == run
    before = request()
    gate.touch()
    cancel = request("generate", run=before["run"])["trail"]
    wait(lambda: any(step["state"] == "running" for step in workflow("inspect", id=cancel)["steps"]))
    workflow("cancel", id=cancel)
    stopped = settled()
    gate.unlink()
    assert "cancelled" in stopped["message"] and stopped["edition"] == before["edition"]
    assert stopped["edition_trail"] == before["edition_trail"] and stopped["trail"] == cancel
    assert workflow("trails_inspect", id=cancel)["run"]["state"] == "cancelled"
    assert not workflow("trails_list", filter="active")["runs"]
    print("PASS visible shared Engineering Trail, private editor context, historical links and cancellation")
    print("PASS native Engineering Brief generation, evidence, edition history, preferences and compression")
finally:
    child.terminate()
    child.wait(timeout=8)
    db.close()
