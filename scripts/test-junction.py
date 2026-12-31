"""Exercise large execution families against a disposable native Trails index."""
import json
import os
import sqlite3
import subprocess
import sys
import tempfile
import time
from contextlib import closing
from pathlib import Path


def populate(db):
    now = int(time.time())
    parent = "epic-large"

    def run(key, kind, title, state, owner=None, **fields):
        body = dict(id=key, kind=kind, target=title, state=state, parent=owner,
                    updated=now, created=now-86400, program=kind, repo="demo",
                    head="main", stage="Delivery", revision=1, **fields)
        db.execute("INSERT INTO trail_runs(id,state,revision,version,legacy,body,active) "
                   "VALUES(?,?,1,1,0,?,'{}')", (key, state, json.dumps(body)))

    def node(owner, key, kind, title, state, **extra):
        db.execute("INSERT INTO trail_nodes(run,key,body) VALUES(?,?,?)",
                   (owner, key, json.dumps(dict(kind=kind, title=title, state=state, **extra))))

    # Preserve completed work and one replaced attempt.
    node(parent, "start", "stage", "Delivery", "running")
    titles = ["Restore offline drafts", "Index attachments", "Verify shared links",
              "Confirm archive policy"]
    active = {}
    for i in range(36):
        item = "feature-scale-" + str(i)
        key = f"APP-{i+1}"
        title = titles[i-24] if 24 <= i < 28 else "Update workspace settings"
        status = "complete" if i < 24 else "running" if i < 27 else "waiting" if i == 27 else "ready"
        if i == 24:
            run("feature-prior", "feature", title, "failed", parent)
            node(parent, "prior", "story", key + " · Attempt 1", "failed",
                 child="feature-prior", parent="start")
        if i < 28:
            run(item, "feature", title, status, parent, story=key)
        active[key] = {"key": key}
        node(parent, key, "story", key + " " + title, status, story=key, batch=1+i//3,
             child=item if i < 28 else None, parent="start")
        if 24 <= i < 27:
            review = f"assessment-scale-{i}"
            run(review, "review", "Implementation review", "running", item, ownerControlled=True)
            node(item, "build", "stage", "Build", "complete")
            node(item, "review", "stage", "Review", "running", child=review)
            for role in ["Coverage", "Design"]:
                node(review, role, "call", role, "running", batch=1)
        if i == 27:
            node(item, "gate", "decision", "Approve archive policy", "waiting")
    run(parent, "epic", "Offline workspace migration", "running")
    db.execute("UPDATE trail_runs SET active=? WHERE id=?", (json.dumps({"stories": active}), parent))
    # Returning to another family must target the exact changed attempt.
    run("epic-return", "epic", "Review the next rollout", "waiting")
    run("feature-return", "feature", "Verify the rollout", "complete",
        "epic-return", story="APP-72", outcome={"gaps": 1})
    node("epic-return", "slot", "story", "APP-72 Verify the rollout", "running",
         story="APP-72", child="feature-return", attempt=2)
    node("feature-return", "report", "step", "Report", "complete", evidence=True)
    db.execute("UPDATE trail_runs SET active=? WHERE id=?",
               (json.dumps({"stories": {"APP-72": {"key": "slot"}}}), "epic-return"))
    for i in range(80):
        entry = dict(kind="checkpoint", title=f"Dispatch wave {i}", state="running",
                     started=now-(80-i)*1800, revision=i)
        db.execute("INSERT INTO trail_history(run,key,body) VALUES(?,?,?)",
                   (parent, f"checkpoint-{i}-state", json.dumps(entry)))


server, client, artifacts = (Path(arg).resolve() for arg in sys.argv[1:4])
artifacts.mkdir(exist_ok=True, parents=True)
with tempfile.TemporaryDirectory(prefix="junction-") as temp:
    state = Path(temp) / "hq"
    env = dict(HOME=temp, PATH="/usr/bin:/bin", COLLIE_SERVER_STATE=str(state))
    process = subprocess.Popen([server, "serve", "--port", "0"], cwd=temp, env=env,
                               stdout=subprocess.PIPE, text=True)
    try:
        url = "http://" + process.stdout.readline().split()[-1]
        for _ in range(200):
            if (state / "workflows.sqlite3").exists():
                with closing(sqlite3.connect(state / "workflows.sqlite3")) as db, db:
                    if db.execute("SELECT 1 FROM sqlite_master WHERE name='trail_history'").fetchone():
                        populate(db)
                        break
            time.sleep(.05)
        else:
            raise TimeoutError("Missing execution history")
        host = (state / "reference-host").read_text().strip()
        ref = f"collie://{host}/trail/epic-large/step/history-checkpoint-15-state"
        result = json.loads(subprocess.check_output([server, "inspect", ref], env=env))
        assert result["data"]["step"]["title"] == "Dispatch wave 15"
        ui = dict(env, COLLIE_SERVER_URL=url, COLLIE_SERVER_TOKEN_FILE=str(state / "token"),
                  COLLIE_DEMO="1", COLLIE_FLOCK_PROOF=json.dumps(dict(junction=True)))
        subprocess.run([client, "--proof", artifacts], cwd=temp, env=ui, check=True, timeout=90)
        print("PASS large family, decision owner, checkpoint links and pagination")
    finally:
        process.terminate()
        process.wait(timeout=8)
