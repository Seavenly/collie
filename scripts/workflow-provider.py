#!/usr/bin/python3
"""Fake executables installed only under test-workflows.py's temporary HOME."""
from pathlib import Path
import json
import os
import time
import sys

exe = Path(sys.argv[0]).name
home = Path.home()
if exe == "gh":
    url = sys.argv[-1]
    if url=="user":
        print('{"id":7}')
    elif "/reviews?" in url:
        print('[]' if "/pulls/1/" in url else json.dumps([{"user":{"id":7},"commit_id":"c"*40,"state":"APPROVED"}]))
    elif "/contents/" in url:
        print("Do not grant anonymous access")
    elif "compare/" in url:
        print(json.dumps({"status":"ahead","files": [{"filename":"auth.rs", "patch":"@@ -1 +1 @@\n-false\n+true"}]}))
    elif "/comments" in url:
        print("[]")
    elif "/check-runs" in url:
        ci = [] if (home/"ci-missing").exists() else [{"name":"unit","conclusion":"success"}]
        print(json.dumps({"total_count":len(ci),"check_runs":ci}))
    else:
        assert "/pulls/" in url
        print(json.dumps({"state":"open", "base":{"sha":"a"*40,"repo":{"full_name":"other/name" if url.endswith("/99") else "/".join(url.split("/")[1:3])}}, "head":{"sha":"b"*40}, "changed_files":1}))
else:
    if "--model" not in sys.argv:
        # This fixture has no subscription meter.
        sys.exit(1)
    assert Path.cwd().parent == home / "hq"
    assert not any(k in os.environ for k in ("REX_SESSION", "REX_BLOCK", "COLLIE_SERVER_STATE"))
    model = sys.argv[sys.argv.index("--model") + 1]
    if exe == "claude":
        effort = sys.argv[sys.argv.index("--effort") + 1]
        assert sys.argv[sys.argv.index("--tools") + 1] == ""
        assert "--strict-mcp-config" in sys.argv
    else:
        settings = [arg for arg in sys.argv if arg.startswith("model_reasoning_effort=")]
        assert len(settings) == 1 and "features.shell_tool=false" in sys.argv
        effort = json.loads(settings[0].split("=", 1)[1])
    assert effort in ("low", "medium", "high", "xhigh", "max")

    mode = (home/"mode").read_text() if (home/"mode").exists() else ""
    if mode:
        assert exe == "codex"
    assert sys.argv[sys.argv.index("--model")+1] == "sample"
    prompt = json.load(sys.stdin)
    if "input" in prompt["evidence"]:
        assert prompt["evidence"]["input"]=={"topic":"sample"}
    else:
        assert prompt["evidence"]["head"] == "b"*40
    job = prompt["job"]
    # Log only the fields needed to check the route. Never log input or evidence.
    call = dict(provider=exe, model=model, effort=effort, role=job["role"], scratch=Path.cwd().name)
    with (home / "calls").open("a") as log:
        log.write(json.dumps(call) + "\n")
    if mode == "blocked":
        time.sleep(12)
        (home / "late-worker").touch()
    if mode=="one" and job.get("lens")!="security":
        mode=""
    out = {"summary": "Fixture", "findings": [], "gaps": [], "escalate": False, "verdicts": []}
    if job["role"] == "auditor":
        out["verdicts"] = [dict(action="strike", id=f["id"], evidence="Missing proof")
                           for f in job["data"]["findings"]]
    else:
        out["findings"] = [dict(id="x", path="auth.rs", line=1, tier="important",
                                body="Check permission", evidence="Unconditional grant")]
    if job["task"].startswith("Identify affected"):
        out["findings"].append(dict(out["findings"][0],id="y",body="Clean"))
    if job["task"].startswith("Check this area") and job["data"]["body"]=="Clean":
        out["findings"]=[]
    if (home/"drop-candidate").exists() and job["role"]=="verifier":
        out["findings"]=[]
    usage={"input_tokens":22,"output_tokens":4}
    if exe == "claude":
        assert "--tools" in sys.argv and "--no-session-persistence" in sys.argv
        print(json.dumps({"structured_output":out,"usage":usage}))
    else:
        assert "--json" in sys.argv
        print(json.dumps({"type":"turn.completed","usage":usage}))
        assert "--ephemeral" in sys.argv and "read-only" in sys.argv
        if mode == "rejected":
            sys.exit(2)
        Path("result.json").write_text("{}" if mode else json.dumps(out))
