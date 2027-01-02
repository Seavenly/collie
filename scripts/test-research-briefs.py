"""Share an approved run's observed sources with real, isolated brief producers."""
import hashlib
import json
from pathlib import Path
import sqlite3
import subprocess
import sys
import tempfile
import time
from urllib.error import HTTPError
from urllib.request import Request, urlopen
import uuid


def scenario(server, home):
    notes = home / "notes"
    (notes / "wiki").mkdir(parents=True)
    (notes / "wiki/inbox.md").write_text("## Open\n")
    (notes / "SKILL.md").touch()
    scope = hashlib.sha256(bytes(notes)).hexdigest()
    cfg = home / ".config/collie/today.json"
    cfg.parent.mkdir(parents=True)
    cfg.write_text(json.dumps(dict(notes_root=str(notes), brief_provider="codex",
                                   brief_skill="SKILL.md", brief_automatic=False)))
    for executable, script in {
        "rex": """
request = json.load(sys.stdin)
if sys.argv[-2] == "session.create":
    args = request["initial_windows"][0]["layout"]["block"]["options"]["command"]
    ticket = next(arg.split("=")[1] for arg in args if arg.startswith("--prompt-ticket="))
    prompt = home / "launch-prompts" / ticket
    (home / "standup").write_text(prompt.read_text())
    prompt.unlink()
    print(json.dumps(dict(session_id="session:"+str(uuid.uuid4()),
                          initial_windows=[dict(block_ids=["block:"+str(uuid.uuid4())])])))
else:
    print('{"rex_version":"1.0.1"}')
""",
        "codex": """
assert '--ephemeral' in sys.argv and '--model' not in sys.argv
job = json.load(sys.stdin)["job"]
out = dict(summary="Reviewed",findings=[],tasks=[],gaps=[])
if job["lens"] == "investigate":
    assert 'web_search="live"' in sys.argv
    with (home / "engineering").open("a") as f:
        print(job["task"],file=f)
    link = "https://example.org/approved/new"
    out["findings"] = [dict(source=link, origin=link, claim="Observed", evidence="One region")]
    # A cited Trail URL alone cannot substitute for a completed search.
    hits = [dict(url=link)] if (home/"fresh").exists() else []
    print(json.dumps(dict(type="item.completed",item=dict(type="web_search",results=hits))))
else:
    assert 'web_search="disabled"' in sys.argv
    if job["lens"] == "synthesis":
        (home/"editor").write_text(json.dumps(job["data"]["leads"]))
        out = dict(theme="No changes",intro="",pick_event="",pick_reason="",stories=[],recommendations=[])
Path("result.json").write_text(json.dumps(out))
""",
    }.items():
        path = home / executable
        path.write_text(f"#!{sys.executable}\nimport sys,json,uuid\nfrom pathlib import Path\nhome=Path.home()\n" + script)
        path.chmod(0o700)
    env = dict(PATH=f"{home}:/usr/bin:/bin", HOME=str(home), COLLIE_SERVER_STATE=str(home))
    child = subprocess.Popen([server, "serve", "--port", "0"], cwd=home, env=env,
                             stdout=subprocess.PIPE, text=True)
    try:
        base = "http://" + child.stdout.readline().split()[-1]
        headers = {"Authorization": "Bearer " + (home / "token").read_text().strip(),
                   "Content-Type": "application/json"}

        def post(path, expected=200, **fields):
            request = Request(base + "/v1/today/" + path, json.dumps(fields).encode(), headers)
            try:
                with urlopen(request, timeout=10) as reply:
                    assert reply.status == expected
                    return json.load(reply)
            except HTTPError as exc:
                assert exc.code == expected, (exc.code, exc.read())
                return json.load(exc)

        fresh, stale, local, newest = [str(uuid.uuid4()) for _ in range(4)]
        now = int(time.time())
        link = "https://example.org/approved"
        # Use the persisted record boundary. The separate Research integration
        # test exercises the creation and validation of this evidence.
        deadline = time.monotonic() + 10
        with sqlite3.connect(home / "workflows.sqlite3") as db:
            while not db.execute("PRAGMA table_info(runs)").fetchall():
                assert time.monotonic() < deadline
                time.sleep(.05)
            for key in [fresh, stale, local, newest]:
                finished = now if key == newest else now - (86400 if key == stale else 10)
                source = link + "/new" if key == newest else link
                hit = dict(source=source, claim="Delay fell", evidence="0.5 seconds less")
                output = dict(sources=[source, "https://example.org/account?key=private"],
                              findings=[hit, dict(source="https://example.org/uncorroborated")])
                step = dict(state="complete", lens="investigate", finished=finished, output=output)
                critic = dict(state="complete", lens="challenge", finished=finished,
                              output=dict(summary="Single region measurement"))
                finding = dict(id="F1", support=[hit], citationStatus="observed")
                rec = dict(text="Retest the cross-region case", evidence=["F1"])
                run = dict(id=key, program="research", state="complete", finished=finished,
                           steps=[step, critic], notebook=dict(root=fresh if key == newest else key),
                           report=dict(summary="confidential draft", findings=[finding], recommendations=[rec]),
                           research=dict(web=key != local, context="hidden context"))
                db.execute("INSERT INTO runs VALUES(?,?,?,?,?,?)",
                           (key, key, key, "complete", now, json.dumps(run)))
        for bad in (stale, local, "invalid", str(uuid.uuid4())):
            post("brief", 409, scope=scope, research_run=bad)
            post("engineering", 409, action="generate", run="", research_run=bad)
            post("brief", 409, scope=scope, research_notebook=bad)
        post("brief", 409, scope=scope, research_conclusions=True)
        post("brief", 409, scope=scope, research_run=fresh, research_notebook=fresh)
        post("engineering", 409, action="generate", run="", research_run=fresh, research_conclusions="true")
        assert not (home / "standup").exists() and not (home / "engineering").exists()
        assert post("engineering", action="read")["run"] == ""
        assert post("brief", scope=scope, research_run=fresh)["target"]
        post("brief", 409, scope=scope, research_run=fresh)
        assert post("engineering", action="generate", run="", research_notebook=fresh,
                    research_conclusions=True)["running"]
        post("engineering", 409, action="generate", run="", research_run=fresh)
        deadline = time.monotonic() + 10
        while (page := post("engineering", action="read"))["running"]:
            assert time.monotonic() < deadline
            time.sleep(.05)
        assert "No verifiable search results" in page["message"] and not page["stories"], page
        for name in ("standup", "engineering"):
            prompt = (home / name).read_text()
            assert link in prompt
            for item in (link + "/new", "Retest the cross-region case", "Single region measurement"):
                assert (item in prompt) == (name == "engineering" and item == link + "/new"), item
            assert all(s not in prompt for s in ("hidden context", "confidential draft", "key=private",
                                                 "uncorroborated", fresh))
        with sqlite3.connect(home / "attention.sqlite3") as db:
            for table in ("brief_runs", "engineering_runs"):
                assert db.execute(f"SELECT count(*) FROM {table}").fetchone() == (1,)
        assert not (home / "editor").exists()
        (home / "fresh").touch()
        assert post("engineering", action="generate", run=page["run"], research_notebook=fresh,
                    research_conclusions=True)["running"]
        deadline = time.monotonic() + 10
        while (page := post("engineering", action="read"))["running"]:
            assert time.monotonic() < deadline
            time.sleep(.05)
        assert "No new" in page["message"], page
        editorial = (home / "editor").read_text()
        for text in ("Retest the cross-region case", "Single region measurement"):
            assert text in editorial and text not in (home / "engineering").read_text()
        assert "hidden context" not in editorial and "confidential draft" not in editorial
        with sqlite3.connect(home / "workflows.sqlite3") as db:
            runs = db.execute("SELECT body FROM runs WHERE json_extract(body,'$.program')='engineering'").fetchall()
            assert len(runs) == 2
            assert all(text not in str(runs) for text in ("hidden context", "confidential draft",
                                                          "Retest the cross-region case", "Single region measurement"))
        print("PASS opt-in brief sources, stale and local rejection, privacy, single claims and independent publication evidence")
    finally:
        child.terminate()
        child.wait(timeout=10)


with tempfile.TemporaryDirectory(prefix="research-briefs-") as directory:
    scenario(Path(sys.argv[1]).resolve(), Path(directory).resolve())
