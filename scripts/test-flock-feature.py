"""Exercise Trails Feature via authenticated HTTP, real Git and disposable adapters."""
import fcntl
import json
from pathlib import Path
import shutil
import sqlite3
from contextlib import closing
import subprocess
import sys
import tempfile
import time
import urllib.request
import uuid

ADAPTER = r'''#!/usr/bin/python3
import json
from pathlib import Path
import sys
import time

home = Path.home()
args = sys.argv[1:]
name = Path(sys.argv[0]).name
mode = (home / 'mode').read_text()

if name == 'tuicr-reviews':
    path = home / 'reviews'
    rows = json.loads(path.read_text()) if path.exists() else {}
    if args[0] == 'list':
        print(json.dumps(list(rows.values())))
    elif args[0] == 'toggle-approved':
        fields = {k[2:]: v for k, v in zip(args[1::2], args[2::2])}
        assert set(fields) == {'worktree', 'base', 'branch'}
        row, = [r for r in rows.values() if all(r[k] == v for k, v in fields.items())]
        row['approved'] = not row.get('approved')
        row['lifecycle'] = 'approved' if row['approved'] else 'review_ready'
        path.write_text(json.dumps(rows))
    else:
        assert args[0] == 'add'
        fields = {k[2:]: v for k, v in zip(args[1::2], args[2::2])}
        rows[fields['slug']] = dict(fields, kind='legacy', lifecycle='review_ready', health='current')
        path.write_text(json.dumps(rows))
        with (home / "registered").open("a") as f:
            print(fields["slug"], file=f)
        if mode == 'crash-registration':
            (home / 'registration-sent').touch()
            time.sleep(3)
    sys.exit()

if '-o' not in args and '--output-format' not in args:
    sys.exit(1)
request = json.load(sys.stdin)
role = request['role']
prompt = request['task']
correcting = prompt.startswith('Correct the builder handoff')
writable = role == 'builder' and not correcting
with (home / 'calls').open('a') as f:
    print(name, role, file=f)
if name == 'codex':
    assert args[args.index('--sandbox')+1] == ('workspace-write' if writable else 'read-only')
else:
    assert ('Write' in args[args.index('--tools')+1]) == writable
assert args[args.index('--model')+1] == 'fixture-' + name
if role == 'researcher':
    result = dict(questions=['What must remain compatible?'])
elif role == 'planner':
    result = dict(slices=[dict(title='Return 42', behavior='Update the answer', criteria=['A1'], verificationMode='test')])
    if mode == 'multi-stuck':
        result['slices'].append(dict(title='Add documentation', behavior='Write notes', verificationMode='verify'))
elif correcting:
    assert role == 'builder'
    assert ('notes.md' if mode == 'final-handoff' else 'test_answer.py') in prompt
    assert Path('answer.txt').read_text() == '42\n'
    if mode == 'handoff-mutated':
        Path('answer.txt').write_text('changed\n')
    result = dict(completed='Updated',testPaths=[] if mode == 'final-handoff' else ['test_answer.py'])
elif role == 'builder':
    if mode == 'builder-offline':
        sys.exit(1)
    assert not Path('.git').exists()
    if mode == 'blocked':
        (home / 'worker-started').touch()
        time.sleep(45)
        (home / 'worker-leak').touch()
    if mode == 'bad-git':
        Path('.git').mkdir()
    if mode == 'bad-link':
        Path('leak').symlink_to(home / 'mode')
    if 'repair evidence' in prompt or 'Implement feature slice s2 ' in prompt:
        if mode == 'format-repair':
            stem = next(name for name in ('check', 'second', 'third') if not Path(name + '.ts').exists())
            for suffix in ('ts', 'mjs'):
                Path(stem + '.' + suffix).write_text('const value = { answer: 42 };\n')
        Path('notes.md').write_text('Explained the answer.\n')
        result = dict(completed='Documented',testPaths=[])
    else:
        Path('test_answer.py').write_text("from pathlib import Path\nassert Path('answer.txt').read_text().strip() == '42'\n")
        fail = mode in ('stuck', 'multi-stuck') or (mode == 'retry' and 'Attempt 1.' in prompt)
        Path('answer.txt').write_text('41\n' if fail else '42\n')
        result = dict(completed='Updated',testPaths=['test_answer.py'])
        if mode == 'hook-repair' and 'Attempt 1.' not in prompt:
            assert 'answer.txt: fixture lint requires trailing space' in prompt
            assert Path('candidate.txt').read_text() == 'preserve me'
            Path('answer.txt').write_text('42 \n')
        elif mode == 'hook-repair':
            Path('candidate.txt').write_text('preserve me')
        if mode == 'partial-focus':
            Path('tests').mkdir(exist_ok=True)
            Path('tests/test_extra.py').write_text(Path('test_answer.py').read_text())
elif role == 'reviewer':
    assert 'Acceptance' in prompt or 'acceptance' in prompt
    if mode == 'missing-coverage':
        sys.exit(1)
    result = dict(coverage=[dict(criterion='A1',status='covered',evidence='test_answer.py')],gaps=[])
elif role == 'critic':
    if mode == 'interrupt-assessment':
        (home / 'critic-running').touch()
        time.sleep(25)
    result = dict(findings=[])
    if mode in ('repair', 'format-repair'):
        result['findings'].append(dict(title='Explain the answer',severity='important',evidence='No notes'))
elif role == 'auditor':
    assert 'Fresh final review' in prompt
    if mode == 'review-outage':
        sys.exit(1)
    result = dict(findings=[])
    if mode in ('final-repair', 'final-handoff') and not Path('notes.md').exists():
        result['findings'].append(dict(title='Explain the answer',severity='important',evidence='No notes'))
elif role == 'verifier':
    finding = 'final-1' if mode in ('final-repair', 'final-handoff') else 'review-1'
    result = dict(decisions=[dict(id=finding,verdict='fix',reason='Document the answer')],
                  fixSlices=[dict(title='Document',behavior='repair evidence',verificationMode='verify')])
    if mode == 'format-repair':
        for title in ('Second repair', 'Third repair'):
            result['fixSlices'].append(dict(title=title, behavior='repair evidence', verificationMode='verify'))
elif role == 'explainer':
    result = dict(reportContent='Review the answer')
else:
    raise ValueError(role)
reply = json.dumps(result)
if mode == 'final-handoff' and writable and Path('notes.md').exists():
    reply = 'Updated notes.md'
if role == 'builder' and mode.startswith('handoff-'):
    if not correcting or mode == 'handoff-invalid':
        reply = '{}' if mode == 'handoff-missing' else 'Updated answer.txt and test_answer.py'
usage = dict(input_tokens=20,output_tokens=8)
if name == 'codex':
    Path(args[args.index('-o')+1]).write_text(reply)
    print(json.dumps(dict(type='turn.completed',usage=usage)))
else:
    print(json.dumps(dict(result=reply,usage=usage)))
'''


def git(*args, cwd=None):
    return subprocess.check_output(["git", *args], cwd=cwd or repo, env=env, text=True).strip()


def start():
    global process, url
    process = subprocess.Popen([SERVER, "serve", "--port", "0"], cwd=home, env=env,
                               stdout=subprocess.PIPE, text=True)
    url = "http://" + process.stdout.readline().split()[-1] + "/v1/workflows"
    for _ in range(200):
        db = state / "workflows.sqlite3"
        if db.is_file():
            with sqlite3.connect(db) as conn:
                if conn.execute("SELECT 1 FROM sqlite_master WHERE name='feature_runs'").fetchone():
                    return
        time.sleep(.025)
    raise TimeoutError("Trails startup")


def api(action, **data):
    headers = {"Authorization": "Bearer " + (state / "token").read_text().strip()}
    request = urllib.request.Request(url, json.dumps(dict(action=action, **data)).encode(), headers)
    with urllib.request.urlopen(request, timeout=15) as response:
        return json.load(response)


def preview(**changes):
    params = dict(repo=str(repo), goal="Return 42", profile="Work", acceptance=["Return 42"],
                  context=["answer.txt"], constraints=["Keep the public API"], gate=gate)
    params.update(changes)
    return api("feature_preview", **params)


def local_review(result):
    slug = result["localReviewId"]
    assert slug.startswith("local:")
    headers = {"Authorization": "Bearer " + (state / "token").read_text().strip()}

    def row(path="", payload=None):
        endpoint = url.removesuffix("/workflows") + "/review" + path
        body = json.dumps(payload).encode() if payload is not None else None
        with urllib.request.urlopen(urllib.request.Request(endpoint, body, headers), timeout=10) as response:
            rows = json.load(response)["agent_reviews"]
        return next((r for r in rows if r["slug"] == slug), None)

    row("/refresh", {})
    review = until(row)
    assert review["token"] == result["reviewSlug"] and review["kind"] == "legacy"
    assert review["worktree"] == result["worktree"] and review["status"] == "review_ready"
    for operation, status in (("approve", "approved"), ("unapprove", "review_ready")):
        review = row("/agent-review", dict(slug=slug, revision=review["revision"], operation=operation))
        assert review["status"] == status and review["health"] == "current"
    print("PASS native Review feed, human approval and reopening")


def launch(mode="ok", **changes):
    (home / "mode").write_text(mode)
    plan = preview(**changes)
    assert "receipt" in plan, plan
    args = dict(receipt=plan["receipt"], key=str(uuid.uuid4()))
    run = api("feature_start", **args, goal="Changed after approval", gate={"suiteCmd": "false"})
    assert run.get("goal") == plan["goal"] and run.get("gate") == plan["gate"], run
    assert api("feature_start", **args)["id"] == run["id"]
    assert "error" in api("feature_start", receipt=plan["receipt"], key=str(uuid.uuid4()))
    return run["id"]


def until(predicate, timeout=50):
    end = time.monotonic() + timeout
    while time.monotonic() < end:
        value = predicate()
        if value:
            return value
        time.sleep(.06)
    raise TimeoutError(predicate)


def wait(key, state="complete"):
    def poll():
        current = api("feature_inspect", id=key)
        if current.get("state") not in ("running", "queued"):
            assert current.get("state") == state, (current.get("stage"), current.get("error"), current.get("outcome"))
            return current
    return until(poll)


def chat_resume_checks():
    conversation = uuid.uuid4().hex
    with sqlite3.connect(state / "attention.sqlite3") as db:
        db.execute("INSERT INTO agent_sessions(id,provider,agent_id,session,block,cwd,title) VALUES(?,?,?,?,?,?,?)",
                   (conversation, "codex", uuid.uuid4().hex, "session:test", "block:test", str(repo), "Chat"))
    host = (state / "reference-host").read_text().strip()
    def prepare(*names, verb="resume", source=conversation, server=host):
        return api("feature_chat_targets", names=names, verb=verb, host=server, conversation=source)
    def resume(plan):
        return api("feature_chat_resume", receipt=plan["receipt"])

    ids = [wait(launch(gated=True, gate=dict(gate, suiteCmd='test -f "$HOME/pass-baseline"')), "failed")["id"]
           for _ in range(2)]
    def story(key, value):
        with sqlite3.connect(state / "workflows.sqlite3") as db:
            db.execute("UPDATE feature_runs SET body=json_set(body,'$.story',?) WHERE id=?", (value, key))
    story(ids[0], "CHAT-1")
    story(ids[1], "CHAT-1")
    assert "error" in prepare("CHAT-1")
    story(ids[1], "CHAT-2")
    assert "error" in prepare(ids[0], "CHAT-1")
    assert "error" in prepare(ids[0], server="other")
    assert "error" in prepare(ids[0], source="inactive")
    assert "error" in prepare(ids[0], verb="approve")
    for action in ("feature_chat_targets", "feature_chat_resume", "feature_resume"):
        result = subprocess.run([SERVER, "workflow", action, "{}"], env=env, capture_output=True, text=True)
        assert result.returncode and "Approve Trails" in result.stderr
    print("PASS Chat refuses ambiguous stories, duplicate targets, wrong host, inactive conversation and CLI requests")
    expired = prepare(ids[0])
    with sqlite3.connect(state / "workflows.sqlite3") as db:
        db.execute("UPDATE feature_chat_receipts SET expires=0")
    assert "error" in resume(expired)
    stale = prepare(*ids)
    with sqlite3.connect(state / "workflows.sqlite3") as db:
        db.execute("UPDATE feature_runs SET body=json_set(body,'$.revision',revision+1),revision=revision+1 WHERE id=?", (ids[1],))
    assert "error" in resume(stale)
    assert all(api("feature_inspect", id=key)["state"] == "failed" for key in ids)
    print("PASS stale pair and expired authorization start nothing")
    retry = prepare("CHAT-1", verb="retry baseline")
    assert resume(retry)["results"][0]["queued"]
    wait(ids[0], "failed")
    assert "error" in resume(retry)
    print("PASS baseline retry is single-use even after a repeat failure")
    (home / "pass-baseline").touch()
    plan = prepare("CHAT-1", ids[1])
    assert all(row["queued"] for row in resume(plan)["results"])
    for key in ids:
        run = wait(key, "waiting")
        audit = run["chatResumes"][-1]
        assert audit["conversation"] == conversation and audit["action"] == "resume"
        assert audit["revision"] < run["revision"]
        assert "error" in prepare(key)
    assert "error" in resume(plan)
    print("PASS Chat resumes two specific runs and leaves plan approvals pending")


def handoff_checks():
    for profile, mode in [("Work", "handoff-invalid-json"), ("Personal", "handoff-missing")]:
        run = wait(launch(mode, profile=profile, max_retries=0))
        assert run["audit"]["clean"] and len(run["commits"]) == 1
        assert run["runStats"]["builderAttempts"] == run["runStats"]["handoffCorrections"] == 1
        assert [r["label"] for r in run["ledger"] if r["label"] in ("red", "green", "slice")] == ["red", "green", "slice"]
        print("PASS one read-only correction preserves edits and verification", profile)
    repaired = wait(launch("final-handoff", verify=["python3 test_answer.py"]))
    assert repaired["audit"]["clean"] and len(repaired["commits"]) == 2
    assert repaired["runStats"]["handoffCorrections"] == 1
    print("PASS correct a final-review repair handoff without repeating the repair")
    offline = wait(launch("builder-offline"), "failed")
    assert offline["failureKind"] == "provider" and not offline["runStats"].get("handoffCorrections")
    print("PASS provider failures do not trigger handoff correction")
    for mode in ("handoff-invalid", "handoff-mutated"):
        run = wait(launch(mode), "failed")
        assert not run.get("commits") and run["failureKind"] == "provider"
        assert run["runStats"]["builderAttempts"] == run["runStats"]["handoffCorrections"] == 1
        assert git("rev-parse", "HEAD", cwd=run["worktree"]) == run["baseSha"]
        assert "correction" in run["error"].lower(), run["error"]
        print("PASS fail closed after one correction", mode)


def format_recovery_checks():
    # A hook rewrites two files after a review repair passes. Start with an
    # explicit opt-out, then model a saved run from before formatter previews.
    (repo / ".oxfmtrc.json").write_text("{}")
    (repo / "lint-staged.config.mjs").write_text('export default {"*.{ts,mjs}": "oxfmt"}')
    (repo / ".gitignore").write_text("node_modules/\n")
    git("add", ".")
    git("commit", "-qm", "Configure hook")
    formatter = home / "fixture-format"
    formatter.write_text("""#!/bin/sh
set -eu
test -f .oxfmtrc.json
for arg in "$@"; do
  case "$arg" in
    *.ts|*.mjs) printf 'const value = {\\n  answer: 42,\\n};\\n' > "$arg";;
  esac
done
if test -e "$HOME/mismatch"; then printf ' ' >> check.ts; fi
""")
    formatter.chmod(0o700)
    hook = repo / ".git/hooks/pre-commit"
    hook.write_text("""#!/bin/sh
set -eu
for name in check second third; do
  if test -e "$name.ts"; then
    node_modules/.bin/oxfmt "$name.ts" "$name.mjs"
    git add "$name.ts" "$name.mjs"
  fi
done
""")
    hook.chmod(0o700)
    prepare = 'mkdir -p node_modules/.bin && cp "$HOME/fixture-format" node_modules/.bin/oxfmt'
    suite = 'python3 test_answer.py'
    verify = 'test ! -f check.ts || ! grep -q "^  answer" check.ts || test -e "$HOME/allow"'
    run = wait(launch("format-repair", gate=dict(gate, install=prepare, normalizeCmds=[], suiteCmd=suite),
                      verify=[verify]), "failed")
    assert run["stage"] == "review" and run["pendingCommit"] and "Commit differs" in run["error"]
    sha = git("rev-parse", "HEAD", cwd=run["worktree"])
    tree = git("rev-parse", "HEAD^{tree}", cwd=run["worktree"])
    original = run["pendingCommit"]["tree"]
    assert original != tree and not run["agentApproved"]
    print("PASS explicit formatter opt-out leaves changed code pending")
    with sqlite3.connect(state / "workflows.sqlite3") as conn:
        conn.execute("UPDATE feature_runs SET body=json_remove(body,'$.gate.normalizeCmds') WHERE id=?", (run["id"],))
        saved, = conn.execute("SELECT json_extract(body,'$.gate') FROM feature_runs WHERE id=?", (run["id"],)).fetchone()
        (Path(run["runDir"]) / "gate.json").write_text(saved)

    def resume(stopped, expected):
        api("feature_resume", id=stopped["id"], revision=stopped["revision"])
        result = wait(stopped["id"], expected)
        if expected == "failed":
            assert git("rev-parse", "HEAD", cwd=run["worktree"]) == sha
        assert not git("status", "--porcelain", cwd=run["worktree"])
        return result

    (home / "mismatch").touch()
    mismatch = resume(run, "failed")
    assert "Formatter did not reproduce check.ts" in mismatch["error"], mismatch["error"]
    assert mismatch["pendingCommit"] and not mismatch["agentApproved"]
    assert not any(r["tree"] == tree for r in mismatch["ledger"])
    print("PASS even a one-byte mismatch stops before verification")
    (home / "mismatch").unlink()
    failed = resume(mismatch, "failed")
    last = failed["ledger"][-1]
    assert last["head"] == sha and last["tree"] == tree and last["exit"] != 0, failed["error"]
    assert failed["pendingCommit"] and not failed["agentApproved"]
    print("PASS formatter match still requires checks on the landed commit")
    (home / "allow").touch()
    recovered = resume(failed, "complete")
    commit = recovered["commits"][1]
    assert commit["sha"] == sha and commit["originalTree"] == original and commit["tree"] == tree
    assert len(recovered["commits"]) == 4 and recovered["audit"]["clean"]
    verified = [r for r in recovered["ledger"] if r["tree"] == tree and r["command"] == suite and r["label"] == "slice"]
    assert len(verified) == 2 and all(r["exit"] == 0 and "reusedFrom" not in r for r in verified)
    print("PASS legacy Resume rechecks formatted TypeScript and JavaScript without duplicating the commit")

    # Both following commits land in the same execution, without another Resume.
    assert not recovered.get("pendingCommit")
    for previous, current in zip(recovered["commits"][1:], recovered["commits"][2:]):
        assert current["parent"] == previous["sha"] and current["originalTree"] != current["tree"]
        checks = [r for r in recovered["ledger"] if r["head"] == current["sha"]
                  and r["tree"] == current["tree"] and r["label"] == "slice"]
        assert [r["command"] for r in checks] == [suite, verify]
        assert all(r["exit"] == 0 and "reusedFrom" not in r for r in checks)
    print("PASS subsequent formatted commits get fresh checks without stopping again")


def hook_checks():
    hooks = repo / ".git/hooks"
    pre = hooks / "pre-commit"
    msg = hooks / "commit-msg"
    def install(path, body):
        path.write_text("#!/bin/sh\n" + body + "\n")
        path.chmod(0o700)
    lint = """echo attempt >> "$HOME/hook-log"
if ! grep -qx '42 ' answer.txt; then
    echo 'answer.txt: fixture lint requires trailing space' >&2
    exit 1
fi"""
    install(pre, lint)
    result = wait(launch("hook-repair"))
    assert result["runStats"]["builderAttempts"] == 2 and result["runStats"]["retries"] == 1
    assert len(result["commits"]) == 1 and result["audit"]["clean"]
    assert [r["exit"] for r in result["ledger"] if r["label"] == "slice"] == [0, 0]
    assert (home / "hook-log").read_text().splitlines() == ["attempt", "attempt"]
    print("PASS pre-commit rejection returns the exact candidate and diagnostics for verified repair")
    exhausted = wait(launch(max_retries=0))
    assert exhausted["runStats"]["builderAttempts"] == 1 and exhausted["stuck"]["s1"]
    assert not exhausted.get("pendingCommit") and not exhausted.get("commits")
    print("PASS rejected commit respects the approved retry cap")
    install(pre, "echo edited > answer.txt; exit 1")
    edited = wait(launch(), "failed")
    assert edited["pendingCommit"] and edited["runStats"]["builderAttempts"] == 1
    assert (Path(edited["worktree"]) / "answer.txt").read_text().strip() == "edited"
    print("PASS hook edits preserved for inspection")
    install(pre, "echo staged > answer.txt; git add answer.txt; exit 1")
    staged = wait(launch(), "failed")
    assert staged["pendingCommit"] and staged["runStats"]["builderAttempts"] == 1
    assert subprocess.check_output(["git", "show", ":answer.txt"], cwd=staged["worktree"]) == b"staged\n"
    print("PASS hook changes to the index preserved for inspection")
    pre.unlink()
    install(msg, "echo 'husky - pre-commit script failed (code 1)' >&2; exit 1")
    spent = wait(launch("retry"), "failed")
    assert spent["pendingCommit"] and spent["runStats"]["retries"] == 1
    blocked = wait(launch("hook-repair"), "failed")
    assert blocked["pendingCommit"] and blocked["runStats"]["builderAttempts"] == 1
    print("PASS unrelated Git errors cannot masquerade as a pre-commit rejection")
    # Older runs counted an interrupted builder call in the attempt number
    # but did not store a retry counter. No failed gate consumed the budget.
    with sqlite3.connect(state / "workflows.sqlite3") as conn:
        conn.execute("""UPDATE feature_runs SET body=json_set(
            json_remove(body,'$.attempts.s1.retry'),'$.attempts.s1.number',2)
            WHERE id IN (?,?)""", (blocked["id"], spent["id"]))
    msg.unlink()
    install(pre, lint)
    api("feature_resume", id=spent["id"], revision=spent["revision"])
    exhausted = wait(spent["id"])
    assert exhausted["stuck"]["s1"] and exhausted["runStats"]["builderAttempts"] == 2
    print("PASS Resume counts a previous failed check against the legacy retry budget")
    api("feature_resume", id=blocked["id"], revision=blocked["revision"])
    restored = wait(blocked["id"])
    assert len(restored["commits"]) == 1 and restored["runStats"]["builderAttempts"] == 2
    print("PASS Resume revalidates previously pending commits and routes hook failures to repair")

    install(pre, "echo changed > answer.txt; git add answer.txt")
    unexpected = wait(launch(), "failed")
    assert unexpected["pendingCommit"] and not unexpected.get("commits")
    assert "Unexpected commit edit" in unexpected["error"]
    print("PASS successful hook cannot smuggle a code change into the verified tree")

    # Simulate an older review repair that landed, then failed revalidation.
    install(pre, 'if test -f notes.md; then echo "  Explained the answer." > notes.md; git add notes.md; fi')
    check = 'python3 test_answer.py && (! test -f notes.md || ! grep -q "^  " notes.md || test -f "$HOME/allow-format")'
    pending = wait(launch("repair", gate=dict(gate, suiteCmd=check), verify=["python3 test_answer.py"]), "failed")
    assert pending["stage"] == "review" and pending["pendingCommit"]
    landed = git("rev-parse", "HEAD", cwd=pending["worktree"])
    assert pending["ledger"][-1]["exit"] != 0 and pending["ledger"][-1]["head"] == landed
    (home / "allow-format").touch()
    api("feature_resume", id=pending["id"], revision=pending["revision"])
    recovered = wait(pending["id"])
    commit = recovered["commits"][-1]
    assert recovered["audit"]["clean"] and len(recovered["commits"]) == 2
    assert commit["sha"] == landed and commit["originalTree"] == pending["pendingCommit"]["tree"]
    assert commit["tree"] == git("rev-parse", "HEAD^{tree}", cwd=pending["worktree"])
    assert any(r["label"] == "slice" and r["tree"] == commit["tree"] and r["exit"] == 0 for r in recovered["ledger"])
    print("PASS Resume verifies the formatted review repair without another commit")

    pre.unlink()
    (repo / ".oxfmtrc.json").write_text("{}")
    (repo / "lint-staged.config.mjs").write_text('export default {"*.md": "oxfmt"}')
    (repo / ".gitignore").write_text("node_modules/\n")
    git("add", ".")
    git("commit", "-qm", "Configure formatting")
    assert preview(gate=dict(gate, normalizeCmds=[]))["gate"]["normalizeCmds"] == []
    prepare = 'mkdir -p node_modules/.bin && cp "$HOME/fixture-format" node_modules/.bin/oxfmt'
    install(home / "fixture-format", 'if test -f notes.md; then echo "  Explained the answer." > notes.md; fi')
    install(pre, 'if test -f notes.md; then grep -q "^  " notes.md || exit 1; fi')
    formatted = wait(launch("repair", gate=dict(gate, install=prepare), verify=["python3 test_answer.py"]))
    assert formatted["gate"]["normalizeCmds"] and formatted["audit"]["clean"]
    assert any(r["label"] == "normalize" and "notes.md" in r["command"] for r in formatted["ledger"])
    assert "originalTree" not in formatted["commits"][-1]
    print("PASS pinned oxfmt preview formats before verification and respects explicit opt-out")


def restart_checks():
    # A short in-flight check can finish, but no planner should start until relaunch.
    short = 'touch "$HOME/in-baseline"; sleep 1; touch "$HOME/finished-baseline"; python3 test_answer.py'
    key = launch(gated=True, gate=dict(gate, suiteCmd=short))
    until((home / "in-baseline").exists)
    process.terminate()
    process.wait(timeout=12)
    assert (home / "finished-baseline").exists() and not (home / "calls").exists()
    start()
    pending = wait(key, "waiting")
    assert pending["restartCount"] == 1 and len(pending["ledger"]) == 1
    process.terminate()
    process.wait(timeout=12)
    start()
    assert wait(key, "waiting")["revision"] == pending["revision"]
    print("PASS graceful drain lets a short check finish and preserves human approval")

    # The suite is also the baseline. Block only with the builder's edits staged.
    marker = home / "checking-slice"
    check = """if grep -q 42 answer.txt && [ ! -e "$HOME/checking-slice" ]; then
        touch "$HOME/checking-slice"
        sleep 30
        touch "$HOME/stray-check"
    fi
    python3 test_answer.py"""
    for mode in ("terminate", "crash", "edited", "policy"):
        changed = mode in ("edited", "policy")
        marker.unlink(missing_ok=True)
        key = launch(gate=dict(gate, suiteCmd=check, timeoutSec=60))
        until(marker.exists)
        run = api("feature_inspect", id=key)
        assert run["step"] == "Check slice" and run["runStats"]["builderAttempts"] == 1
        if mode == "terminate":
            process.terminate()
        else:
            process.kill()
        process.wait(timeout=12)
        if mode == "policy":
            path = Path(run["runDir"]) / "gate.json"
        elif mode == "edited":
            path = Path(run["worktree"]) / "answer.txt"
        if changed:
            path.write_text("user edit")
        start()
        if changed:
            stopped = wait(key, "interrupted")
            assert path.read_text() == "user edit"
            assert stopped["runStats"]["builderAttempts"] == 1
            print("PASS changed checkpoint pauses for inspection", mode)
        else:
            restored = wait(key)
            assert restored["runStats"]["builderAttempts"] == 1 and len(restored["commits"]) == 1
            assert restored["commits"][0]["tree"] == run["gateTree"]
            print("PASS restart rechecks the saved candidate without invoking a second builder", mode)
    assert not (home / "stray-check").exists()


def reliability_checks():
    # Only the baseline and changed tree should run. Verification still runs at final.
    suite = 'echo suite >> "$HOME/count" && python3 test_answer.py'
    verify = 'echo verify >> "$HOME/verified"'
    static = 'test "$NODE_TEST_CONCURRENCY" = 3 && test "$VITEST_MAX_WORKERS" = 3'
    run = wait(launch(gate=dict(gate, suiteCmd=suite, staticCmds=[static]), verify=[verify]))
    calls = (home / "count").read_text().splitlines()
    assert len(calls) == 2, calls
    assert len((home / "verified").read_text().splitlines()) == 2
    reused = [r for r in run["ledger"] if r.get("reusedFrom") is not None]
    assert [r["command"] for r in reused] == [static, suite]
    for item in reused:
        source = run["ledger"][item["reusedFrom"]]
        assert source["tree"] == item["tree"] and source["head"] != item["head"]
        assert item["label"] == "final" and item["durationMs"] == 0
    print("PASS same-tree suite reuse and fresh external verification")

    transient = ('if grep -q 42 answer.txt && ! test -e "$HOME/once"; then touch "$HOME/once"; '
                 'echo "Error: Test timed out in 30000ms."; exit 1; fi; python3 test_answer.py')
    run = wait(launch(gate=dict(gate, suiteCmd=transient)))
    checks = [r for r in run["ledger"] if r["label"] == "slice"]
    assert [r["exit"] for r in checks] == [1, 0] and checks[0]["tree"] == checks[1]["tree"]
    assert run["ledger"][checks[1]["retryOf"]] == checks[0]
    assert run["attempts"]["s1"]["number"] == 1 and run["agentApproved"]
    print("PASS transient failure retries the check without another builder")

    persistent = 'if grep -q 42 answer.txt && ! test -e "$HOME/recovered"; then echo "Error: Test timed out in 30000ms."; exit 1; fi'
    run = wait(launch(gate=dict(gate, suiteCmd=persistent)), "failed")
    assert len([r for r in run["ledger"] if r["label"] == "slice"]) == 2
    assert run["attempts"]["s1"]["number"] == 1 and not run["agentApproved"]
    assert run["recheck"] == "s1" and not run.get("commits")
    partial = Path(run["partialReportPath"])
    assert "Return 42" in partial.read_text()
    (home / "recovered").touch()
    api("feature_resume", id=run["id"], revision=run["revision"])
    recovered = wait(run["id"])
    assert recovered["attempts"]["s1"]["number"] == 1 and recovered["agentApproved"]
    assert partial.is_file() and not recovered.get("partialReport")
    print("PASS repeated timeouts stop and resume the same candidate")

    external = 'if grep -q 42 answer.txt; then echo "ENOTEMPTY: directory not empty"; exit 1; fi'
    run = wait(launch(verify=[external]), "failed")
    assert run["stage"] == "report" and not run.get("localReviewId") and not run["agentApproved"]
    assert len([r for r in run["ledger"] if r["command"] == external]) == 2
    report = api("trails_evidence", id=run["id"], key="report")["text"]
    assert report == Path(run["partialReportPath"]).read_text()
    assert "ENOTEMPTY" in report and run["commits"][0]["sha"] in report and "Unfinished" in report
    print("PASS failed final verification keeps partial evidence without registration")

    exclusive = 'mkdir "$HOME/slot" || exit 1; sleep 1; rmdir "$HOME/slot"'
    # Force both runs to reach the same checkpoint before releasing the slot.
    with (state / "verification.lock").open("a") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        keys = [launch(gated=True, gate=dict(gate, suiteCmd=exclusive)) for _ in range(2)]
        until(lambda: all(api("feature_inspect", id=k).get("checking") == "baseline" for k in keys))
        assert not (home / "slot").exists()
    for key in keys:
        wait(key, "waiting")
    print("PASS concurrent baselines share the host check slot")


def exercise():
    revision = None
    for name, primary, auditor in [("Work", "codex", "codex"), ("Personal", "claude", "claude"),
                                    ("Mixed", "claude", "codex")]:
        def route(provider):
            return dict(provider=provider, model="fixture-" + provider, effort="high")
        profile = dict(roles=dict(reviewer=route(primary), auditor=route(auditor)),
                       allowed=sorted({primary, auditor}), calls=24,
                       parallel=1 if name == "Mixed" else 2, seconds=30)
        configured = api("configure", name=name, revision=revision, profile=profile)
        revision = configured["config"]["revision"]
    if "--assessment-restart" in sys.argv:
        key = launch("interrupt-assessment")
        until((home / "critic-running").exists)
        def saved():
            with closing(sqlite3.connect(state / "workflows.sqlite3")) as db:
                return db.execute("SELECT child FROM trail_results").fetchone()
        child, = until(saved)
        process.kill()
        process.wait(timeout=12)
        start()
        stopped = wait(key, "interrupted")
        (home / "mode").write_text("ok")
        api("feature_resume", id=key, revision=stopped["revision"])
        recovered = wait(key)
        assert not recovered["agentApproved"] and recovered["coverage"], recovered
        roles = [line.split()[-1] for line in (home / "calls").read_text().splitlines()]
        assert roles.count("critic") == roles.count("reviewer") == 1, roles
        assert api("trails_inspect", id=child, junction=True)["run"]["state"] == "failed"
        api("feature_review", id=key)
        assert wait(key)["agentApproved"]
        print("PASS crash preserves completed sibling and requires fresh review for uncertain worker")
        return
    if "--checks-only" in sys.argv:
        return reliability_checks()
    if "--chat-resume-only" in sys.argv:
        return chat_resume_checks()
    if "--handoff-only" in sys.argv:
        return handoff_checks()
    if "--format-recovery-only" in sys.argv:
        return format_recovery_checks()
    if "--hooks-only" in sys.argv:
        return hook_checks()
    if "--restart-only" in sys.argv:
        return restart_checks()
    assert "error" in preview(gate={})
    assert "error" in preview(gate=dict(gate, normalizeCmds=["format-all"]))
    assert "error" in preview(context=["../mode"])
    assert "error" in preview(max_retries=-1)
    assert preview(profile="Mixed")["minimumByProvider"] == {"claude": 5, "codex": 1}
    stale = preview()
    assert stale["gate"]["suiteCmd"] == gate["suiteCmd"] and not stale["gate"]["verifyCmds"]
    git("commit", "-q", "--allow-empty", "-m", "Advance base")
    assert "error" in api("feature_start", receipt=stale["receipt"])
    original = git("rev-parse", "HEAD")
    (repo / "answer.txt").write_text("local changes\n")
    assert preview()["dirty"]
    failed = wait(launch(gate=dict(suiteCmd="false")), "failed")
    assert "Baseline" in failed["error"] and not (home / "calls").exists()
    assert failed["baselineFailure"] == "Baseline check failed"
    edit = Path(failed["worktree"]) / "answer.txt"
    edit.write_text("user edit")
    assert "error" in api("feature_resume", id=failed["id"], revision=failed["revision"])
    assert edit.read_text() == "user edit"
    changed = wait(launch(gate=dict(gate, install="echo unexpected > answer.txt")), "failed")
    assert "Install changed" in changed["error"] and not (home / "calls").exists()
    timeout = wait(launch(gate=dict(suiteCmd="sleep 3 && touch $HOME/late-task", timeoutSec=1)), "failed")
    assert "timed out" in timeout["error"] and not (home / "calls").exists()
    print("PASS preview, stale base, invalid configuration and red baseline")

    rejected = wait(launch("multi-stuck", gated=True), "failed")
    assert "without approved commands" in rejected["error"], rejected["error"]
    assert "builder" not in (home / "calls").read_text()
    print("PASS a full suite alone does not authorize verification-only work")

    key = launch(gated=True)
    pending = wait(key, "waiting")
    cancelled = api("feature_cancel", id=key, revision=pending["revision"])
    refused = api("feature_review", id=key, revision=cancelled["revision"])
    assert "error" in refused, "Cancelled plan entered review without approval"
    repaired = wait(launch("final-repair", verify=["python3 test_answer.py"]))
    assert repaired["final"]["head"] != repaired["head"] and len(repaired["commits"]) == 2
    assert not repaired["agentApproved"], "Final reviewer approved a different commit"
    assert repaired["summary"].startswith("NEEDS HUMAN")
    api("feature_review", id=repaired["id"], revision=repaired["revision"])
    reviewed = wait(repaired["id"])
    assert reviewed["agentApproved"] and reviewed["final"]["head"] == repaired["head"]
    print("PASS cancelled plan cannot start review and post-audit repairs require fresh review")

    # A completed paid assessment must already have its durable result at
    # the completion write. A restart can occur at any transaction boundary.
    with sqlite3.connect(state / "workflows.sqlite3") as db:
        db.executescript("""
            CREATE TABLE observed_results(seq INTEGER, ready INTEGER);
            CREATE TRIGGER observe_completion AFTER UPDATE OF state ON flock_calls
            WHEN new.state='complete'
            BEGIN
                INSERT INTO observed_results
                SELECT new.seq, (SELECT count(*) FROM trail_results WHERE child=n.run)
                    >= (SELECT count(*) FROM trail_nodes m JOIN flock_calls c ON c.seq=m.call_id
                        WHERE m.run=n.run AND c.state='complete')
                FROM trail_nodes n WHERE n.call_id=new.seq AND n.run!=new.run;
            END;
        """)
    for profile in ("Work", "Personal", "Mixed"):
        gate_plan = profile == "Work"
        key = launch(profile=profile, gated=gate_plan, grill=gate_plan)
        if gate_plan:
            paused = wait(key, "waiting")
            assert paused["stage"] == "interview"
            api("feature_decide", id=key, revision=paused["revision"], decision="approve", text="Keep the interface")
            pending = wait(key, "waiting")
            assert pending["stage"] == "plan" and pending["plan"]["slices"][0]["id"] == "s1"
            api("feature_decide", id=key, revision=pending["revision"], decision="revise", text="Keep implementation simple")
            revised = wait(key, "waiting")
            assert revised["revision"] > pending["revision"]
            assert "error" in api("feature_decide", id=key, revision=pending["revision"], decision="approve")
            api("feature_decide", id=key, revision=revised["revision"], decision="approve")
        result = wait(key)
        assert result["agentApproved"] and result["audit"]["clean"], result
        with sqlite3.connect(state / "workflows.sqlite3") as db:
            observed = db.execute("SELECT * FROM observed_results").fetchall()
            assert len(observed) >= 3 and all(ready for _, ready in observed), observed
            db.execute("DELETE FROM observed_results")
        assert api("feature_inspect", id=key, since=result["revision"])["unchanged"]
        assert result["red"]["s1"]["outcome"] == "failed"
        assert [e["exit"] for e in result["ledger"] if e["label"] in ("red", "green")] == [1, 0]
        tree = Path(result["worktree"])
        assert (tree / "answer.txt").read_text() == "42\n"
        assert git("rev-list", "--count", original + "..HEAD", cwd=tree) == "1"
        assert not git("status", "--porcelain", cwd=tree)
        assert Path(result["reportPath"]).is_file() and Path(result["notesPath"]).is_file()
        assert result["reviewedHead"] == git("rev-parse", "HEAD", cwd=tree)
        if profile == "Mixed":
            assert "codex auditor" in (home / "calls").read_text().splitlines()[-6:]
        assert git("rev-parse", "HEAD") == original
        assert (repo / "answer.txt").read_text() == "local changes\n"
        print("PASS", profile, "verified local commit, review and registration")

    local_review(result)
    (tree / "notes.md").write_text("reviewer comments\n")
    api("feature_review", id=key, text="Preserve reviewer comments")
    revised = wait(key)
    assert revised["outcome"]["unverifiedCommits"] and not revised["agentApproved"]
    assert revised["brief"]["constraints"][-1]["source"] == "reviewer"
    assert len(json.loads((home / "reviews").read_text())) == 4
    print("PASS reviewer constraints and unverified human edits")

    retry = wait(launch("retry"))
    assert retry["agentApproved"] and retry["runStats"]["retries"] == 1
    assert len([x for x in retry["ledger"] if x["label"] == "red"]) == 1
    repair = wait(launch("repair", verify=["python3 test_answer.py"]))
    assert repair["agentApproved"] and len(repair["commits"]) == 2
    assert (Path(repair["worktree"]) / "notes.md").is_file()
    stuck = wait(launch("multi-stuck", verify=["python3 test_answer.py"], max_retries=0))
    assert not stuck["agentApproved"] and stuck["outcome"]["stuck"]
    assert (Path(stuck["worktree"]) / "notes.md").exists()
    (home / "mode").write_text("ok")
    api("feature_resume", id=stuck["id"])
    continued = wait(stuck["id"])
    assert continued["continued"] and not continued["outcome"]["stuck"]
    assert (Path(continued["worktree"]) / "notes.md").exists(), "Continuation overwrote a later verified slice"
    print("PASS failing-test retention, repair and continuation")

    outage = wait(launch("review-outage"))
    assert outage["failureKind"] == "review" and not outage["agentApproved"]
    (home / "mode").write_text("ok")
    api("feature_review", id=outage["id"])
    recovered = wait(outage["id"])
    assert recovered["agentApproved"] and recovered["reviewedHead"] == outage["reviewedHead"]
    for mode in ("bad-link", "bad-git"):
        bad = wait(launch(mode, max_retries=0))
        assert not bad["agentApproved"] and bad["outcome"]["stuck"]
        assert bad["reviewedHead"] == original
    print("PASS review-only recovery and invalid staging tree rejection")

    broken = wait(launch(gate=dict(gate, focusedTestCmd="missing-test-runner {files}"), max_retries=0))
    assert not broken["agentApproved"] and broken["reviewedHead"] == original
    assert "Focused runner failed" in broken["stuck"]["s1"]["reason"]
    assert [e["exit"] for e in broken["ledger"] if e["label"] == "red"] == [127]
    print("PASS broken runner cannot establish failing-test evidence")

    key = launch(gated=True)
    pending = wait(key, "waiting")
    tree = Path(pending["worktree"])
    (tree / "answer.txt").write_text("work in progress\n")
    git("add", "answer.txt", cwd=tree)
    api("feature_decide", id=key, revision=pending["revision"], decision="approve")
    blocked = wait(key, "failed")
    assert "index changed" in blocked["error"] and git("show", ":answer.txt", cwd=tree) == "work in progress"
    assert (tree / "answer.txt").read_text() == "work in progress\n"
    print("PASS staged edits during plan approval stop the build without losing work")

    key = launch("blocked")
    until((home / "worker-started").exists)
    cancelled = api("feature_cancel", id=key)
    assert cancelled["state"] == "cancelled"
    assert wait(key, "cancelled")["agentApproved"] is False
    assert "error" in api("feature_review", id=key, revision=cancelled["revision"])
    # Kill the server with a staged candidate before Git advances the ref.
    # The hook aborts the original commit even if Git outlives its parent.
    hook = repo / ".git/hooks/pre-commit"
    hook.write_text('#!/bin/sh\nif [ "$(cat "$HOME/mode")" = before-commit ]; then\n'
                    'touch "$HOME/commit-ready"\nsleep 1\nexit 1\nfi\n')
    hook.chmod(0o700)
    key = launch("before-commit")
    until((home / "commit-ready").exists)
    process.kill()
    process.wait(timeout=10)
    (home / "mode").write_text("ok")
    start()
    interrupted = wait(key, "interrupted")
    assert interrupted["pendingCommit"]["slice"] == "s1"
    tree = Path(interrupted["worktree"])
    assert git("rev-parse", "HEAD", cwd=tree) == original
    until(lambda: not Path(git("rev-parse", "--absolute-git-dir", cwd=tree), "index.lock").exists())
    api("feature_resume", id=key, revision=interrupted["revision"])
    restored = wait(key)
    assert restored["agentApproved"] and len(restored["commits"]) == 1
    assert restored["runStats"]["builderAttempts"] == 1
    print("PASS restart before commit with verified candidate")

    # The post-commit hook blocks after Git advanced the ref but before the
    # controller can record it. Recovery must recognize that exact tree.
    hook = repo / ".git/hooks/post-commit"
    hook.write_text('#!/bin/sh\nif [ "$(cat "$HOME/mode")" = crash-commit ]; then\n'
                    'touch "$HOME/commit-sent"\nsleep 2\nfi\n')
    hook.chmod(0o700)
    key = launch("crash-commit")
    until((home / "commit-sent").exists)
    process.kill()
    process.wait(timeout=10)
    (home / "mode").write_text("ok")
    start()
    interrupted = wait(key, "interrupted")
    assert interrupted["pendingCommit"]["slice"] == "s1"
    api("feature_resume", id=key, revision=interrupted["revision"])
    restored = wait(key)
    assert restored["audit"]["clean"] and len(restored["commits"]) == 1
    assert git("rev-list", "--count", original + "..HEAD", cwd=restored["worktree"]) == "1"
    print("PASS restart between commit and checkpoint")

    key = launch("crash-registration")
    until((home / "registration-sent").exists)
    process.kill()
    process.wait(timeout=10)
    (home / "mode").write_text("ok")
    start()
    interrupted = wait(key, "interrupted")
    api("feature_resume", id=key, revision=interrupted["revision"])
    final = wait(key)
    assert final["agentApproved"]
    assert (home / "registered").read_text().splitlines().count(final["reviewSlug"]) == 1
    assert key in [r["id"] for r in api("feature_list")["runs"]]
    assert not (home / "worker-leak").exists()
    assert not (home / "late-task").exists()
    assert all(row["base"] == original for row in json.loads((home / "reviews").read_text()).values())
    print("PASS cancel, restart and idempotent registration")

    # A closed conversation can no longer act as the approver. Simulate
    # the expired owner of a saved plan without depending on a live editor.
    key = launch(gated=True)
    pending = wait(key, "waiting")
    with sqlite3.connect(state / "workflows.sqlite3") as conn:
        conn.execute("UPDATE feature_runs SET body=json_set(body,'$.owner','expired') WHERE id=?", (key,))
    stale = api("feature_inspect", id=key, since=pending["revision"])
    assert stale["ownerExpired"]
    assert "error" in api("feature_decide", id=key, revision=pending["revision"], decision="approve")
    assert "error" in api("feature_decide", id=key, reauthorize=True, revision=0, decision="approve")
    api("feature_decide", id=key, reauthorize=True, revision=pending["revision"], decision="approve")
    accepted = wait(key)
    assert accepted["owner"] is None and accepted["priorOwners"][-1]["owner"] == "expired"
    assert accepted["agentApproved"] and accepted["execution"] == pending["execution"]
    print("PASS expired conversation and revision-bound reauthorization")

    # Share the disposable acli implementation with Epic. A story may
    # suggest commands, but it never authorizes them.
    shutil.copy(Path(__file__).with_name("test-flock-epic.py"), home / "acli")
    (home / "acli").chmod(0o700)
    config = home / ".config/collie"
    config.mkdir(parents=True, exist_ok=True)
    (config / "epic.json").write_text('{"jira":"acli"}')
    description = ("Acceptance criteria:\n- [test] Return 42\nConstraints:\n- Keep API\n"
                   "Out of scope:\n- Public release\nVerify: touch $HOME/unapproved")
    status = dict(name="In Progress", statusCategory=dict(key="indeterminate"))
    story = dict(key="J-2", fields=dict(summary="Return 42", description=description, status=status))
    (home / "jira.json").write_text(json.dumps({"J-2": story}))
    request = dict(story="J-2", goal="", acceptance=[])
    plan = preview(**request)
    assert not plan["jira"] and plan["goal"] == "Return 42", plan
    assert plan["brief"]["acceptance"][0]["text"] == "Return 42"
    assert plan["brief"]["constraints"] == [
        dict(source="user", text="Keep the public API"), dict(source="story", text="Keep API")
    ]
    assert plan["brief"]["exclusions"] == ["Public release"]
    assert plan["brief"]["suggestedChecks"] == ["touch $HOME/unapproved"]
    assert not (home / "J-2.json").exists()
    (home / "lost-reply").touch()
    key = launch(jira=True, **request)
    interrupted = wait(key, "failed")
    assert interrupted["failureKind"] == "handoff" and interrupted["registered"]
    (home / "lost-reply").unlink()
    api("feature_resume", id=key, revision=interrupted["revision"])
    posted = wait(key)
    assert posted["posted"] and posted["agentApproved"]
    assert len(json.loads((home / "J-2.json").read_text())) == 1
    assert not (home / "unapproved").exists()
    assert (home / "registered").read_text().splitlines().count(posted["reviewSlug"]) == 1
    print("PASS Jira brief, suggested checks and idempotent comment on in-progress story")

    scoped_gate = dict(suiteCmd="python3 test_answer.py && (! test -f tests/test_extra.py || python3 tests/test_extra.py)",
                       focusedTestCmds=[dict(paths="test_answer.py", cwd=".", cmd="python3 {files}")])
    partial = wait(launch("partial-focus", gate=scoped_gate))
    assert partial["agentApproved"]
    assert partial["red"]["s1"]["outcome"] == "unchecked", "Missing package runner counted as evidence"
    assert partial["red"]["s1"]["unrunnable"] == ["tests/test_extra.py"]
    assert [r["label"] for r in partial["ledger"] if r["label"] in ("red", "green")] == ["red", "green"]
    print("PASS partial focused-test coverage recorded separately from successful checks")

    unavailable = wait(launch("missing-coverage", verify=["python3 test_answer.py"]))
    assert unavailable["failureKind"] == "review" and not unavailable["agentApproved"]
    assert unavailable["outcome"]["uncoveredAcceptance"]
    assert len(unavailable["commits"]) == 1, "Unavailable review produced a speculative repair commit"
    print("PASS missing coverage never creates speculative changes")

    library = api("list")
    exported = library["definitions"]["feature"]
    saved = api("save", name="checked-change", revision=library["config"]["revision"], **exported)
    assert "error" not in saved, saved
    paired = [wait(launch(**params)) for params in [{}, {"program": "checked-change"}]]
    for field in ("strategy", "execution", "minimumByProvider", "baseSha", "outcome", "agentApproved", "gate"):
        assert paired[0][field] == paired[1][field], field
    assert all(run["registered"] and run["agentApproved"] and len(run["commits"]) == 1 for run in paired)
    assert paired[0]["usage"]["calls"] == paired[1]["usage"]["calls"] == 6
    for params in [{}, {"program": "checked-change"}]:
        waiting = wait(launch(gated=True, **params), "waiting")
        stopped = api("feature_cancel", id=waiting["id"], revision=waiting["revision"])
        assert stopped["state"] == "cancelled" and not stopped.get("commits")
        failed = wait(launch(gate=dict(suiteCmd="false"), **params), "failed")
        assert failed["baselineFailure"] and not failed.get("commits")
    assert "error" in preview(program="checked-change", childPlan={"steps":[]})

    # Exercise the same pre-commit, post-commit and registration fault
    # boundaries for the Library copy. The journal owns each recovery.
    for mode, marker in [("before-commit", "commit-ready"), ("crash-commit", "commit-sent"),
                         ("crash-registration", "registration-sent")]:
        (home / marker).unlink(missing_ok=True)
        key = launch(mode, program="checked-change")
        until((home / marker).exists)
        process.kill()
        process.wait(timeout=10)
        (home / "mode").write_text("ok")
        start()
        interrupted = wait(key, "interrupted")
        tree = Path(interrupted["worktree"])
        until(lambda: not Path(git("rev-parse", "--absolute-git-dir", cwd=tree), "index.lock").exists())
        api("feature_resume", id=key, revision=interrupted["revision"])
        restored = wait(key)
        assert restored["strategy"] == paired[1]["strategy"] and restored["agentApproved"]
        assert restored["runStats"]["builderAttempts"] == 1 and len(restored["commits"]) == 1
        assert (home / "registered").read_text().splitlines().count(restored["reviewSlug"]) == 1

    if library["dynamic"]:
        stale = preview(program="checked-change")
        plan_only = "return {steps:[{op:'plan',approval:ctx.input.gated,prompt:'Identify each risk.'}]};"
        edited = dict(exported, source=plan_only)
        save = api("save", name="checked-change", revision=saved["config"]["revision"], **edited)
        assert "error" not in save, save
        assert "definition changed" in api("feature_start", receipt=stale["receipt"])["error"]
        plan = wait(launch(program="checked-change"))
        assert plan["usage"]["calls"] == plan["limits"]["minimumCalls"] == 1
        assert plan["plan"]["slices"] and not plan.get("registered") and not plan.get("commits")
        assert "error" in api("feature_review", id=plan["id"])
        assert "error" in preview(program="adhoc", **dict(edited, source=plan_only.replace("ctx.input.gated", "false")), gated=True)
        assert "error" in preview(program="adhoc", **dict(edited, source="return {steps:[{op:'propose',when:'always'}]};"))
        serial = exported["source"].replace("order: 'parallel'", "order: 'critique-first'").replace("when: 'always'", "when: 'clean'")
        report = wait(launch("missing-coverage", program="adhoc", **dict(exported, source=serial)))
        assert not report["registered"] and not report["agentApproved"] and Path(report["reportPath"]).exists()
    print("PASS renamed Feature, prevented forged steps, gated cancellation and edited proposal policy")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="flock-feature-") as directory:
        # Match the canonical evidence path even when macOS TMPDIR starts with /var.
        home = Path(directory).resolve()
        directory = str(home)
        SERVER = home / "collie-server"
        shutil.copy(Path(sys.argv[1]).resolve(), SERVER)
        state = home / "state"
        repo = home / "project with spaces"
        repo.mkdir()
        env = dict(HOME=directory, PATH=directory + ":/usr/bin:/bin", COLLIE_SERVER_STATE=str(state))
        for name in ("claude", "codex", "tuicr-reviews"):
            tool = home / name
            tool.write_text(ADAPTER)
            tool.chmod(0o700)
        (home / "mode").write_text("ok")
        git("init", "-q", "-b", "main")
        git("config", "user.name", "Test")
        git("config", "user.email", "test@example.invalid")
        (repo / "answer.txt").write_text("1\n")
        (repo / "test_answer.py").write_text("from pathlib import Path\nassert Path('answer.txt').read_text().strip() == '1'\n")
        git("add", ".")
        git("commit", "-q", "-m", "Baseline")
        gate = dict(suiteCmd="python3 test_answer.py", focusedTestCmd="python3 {files}", timeoutSec=10)
        start()
        try:
            exercise()
        finally:
            process.terminate()
            process.wait(timeout=10)
