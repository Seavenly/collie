"""Exercise the real HTTP service with a deterministic provider inventory."""
from datetime import datetime
from http.client import HTTPConnection
import json
from pathlib import Path
import runpy
import sys
import time

sys.path.insert(0, "../scripts/reference")
import hq_review

host = runpy.run_path("../scripts/reference/host.py")
root = host["workspace"]()
fixture = root / "pulls.json"


config = root / ".config/collie"
entries = [
    dict(number=1, author={"login": "team"}, title="Requested", isDraft=False,
         updatedAt="2026-01-28T12:00:00Z", reviewRequests=[{"login": "me"}], assignees=[],
         labels=[{"name": "Ready", "color": "FFFFFF"}]),
    dict(number=2, author={"login": "me"}, title="My work", isDraft=True, updatedAt="2026-01-27T12:00:00Z",
         reviewRequests=[], assignees=[], headRefName="topic", headRepository={"nameWithOwner": "me/fork"}),
    dict(number=3, author={"login": "team"}, title="Held", isDraft=False, updatedAt="2026-01-26T12:00:00Z",
         reviewRequests=[], assignees=[{"login": "me"}], labels=[{"name": "Bot approved"}]),
]
activity = {"number": 2, "author": {"login": "me"}, "comments": {"nodes": [
    {"author": {"login": "reviewer"}, "createdAt": stamp}
    for stamp in ("2000-01-01T00:00:00Z", "2090-01-01T12:00:00Z")
]}}
settings = {"repositories": ["org/repo"], "working_hours": None,
            "bot_gate": {"repositories": ["org/repo"], "review_labels": ["Ready"],
                         "approval_labels": ["Bot approved"]}}


def provider():
    def run(*args, **kwargs):
        if args[1] == "pr":
            return json.loads(fixture.read_text())
        items = [activity] if any(" author:me " in arg for arg in args) else []
        return {"data": {"search": {"nodes": items, "pageInfo": {"hasNextPage": False}}}}

    pulls, errors, _, limits = hq_review.github_rows(run, "org/repo", "me", hq_review.config(), [], {})
    assert not errors and not limits
    return {"repositories": ["org/repo"], "pulls": pulls, "linked_pulls": [], "omitted_pulls": 0,
            "search_limits": [], "errors": [], "refreshing": False, "paused_until": None, "resumes_at": None,
            "sources": {key: {"errors": [], "refreshing": False} for key in ("saved", "agents", "github")}}


saved = [{"kind": "pr", "slug": "gh:Org/repo/pr/1", "active": True},
         {"kind": "pr", "slug": "org/repo/pr/0"}, {"kind": "other", "slug": "org/repo/pr/7"}]
legacy = dict(kind="legacy", worktree=str(root), base="main", branch="topic", health="current")
agents = [legacy, dict(legacy, summary="Updated résumé", slug="feature"),
          dict(legacy, lifecycle="archived", branch="old"),
          dict(legacy, kind="manifest", manifest=str(root / "manifest.json"),
               branch="other", base_sha="1" * 40, head_sha="2" * 40, slug="bad\nname",
               session_slug="user@repo/commits/1111111..2222222")]
fields = ("slug", "title", "branch", "worktree", "checkout_root", "status", "health",
          "kind", "revision", "token", "pinned_range", "session_slug")


def expected_registry():
    return {"registry": hq_review.registry_rows(lambda *args: saved),
            "agent_reviews": [{k: row[k] for k in fields} for row in hq_review.agent_rows(agents)]}


if sys.argv[1] == "prepare":
    config.mkdir(parents=True, exist_ok=True)
    (config / "review.json").write_text(json.dumps(settings))
    fixture.write_text(json.dumps(entries))
    (root / "activity.json").write_text(json.dumps(activity))
    folder = root / "fixture-bin"
    folder.mkdir(exist_ok=True)
    for cli, rows in (("tuicr", saved), ("tuicr-reviews", agents)):
        (root / (cli + ".json")).write_text(json.dumps(rows))
        program = folder / cli
        program.write_text("""#!/usr/bin/python3
from pathlib import Path
import os
import sys
with (Path.home() / "parents").open("a") as log:
    print(Path(sys.argv[0]).name, os.getppid(), file=log)
print((Path.home() / (Path(sys.argv[0]).name + ".json")).read_text())
""")
        program.chmod(0o700)
    gh = folder / "gh"
    gh.write_text("""#!/usr/bin/python3
from pathlib import Path
import json, os, sys
root = Path.home()
with (root / "parents").open("a") as log:
    print(Path(sys.argv[0]).name, os.getppid(), file=log)
args = sys.argv[1:]
if args[:2] == ["pr", "list"]:
    print((root / "pulls.json").read_text())
elif args[:2] == ["pr", "view"]:
    print((root / "facts").read_text())
elif args[-1] == "user":
    print(json.dumps({"login": "me"}))
elif any("query CollieLinkedPulls" in arg for arg in args):
    assert "owner=org" in args and "name=other" in args
    assert any("p7: pullRequest(number: 7)" in arg for arg in args)
    if not (root / "linked.json").exists():
        sys.exit(1)
    print((root / "linked.json").read_text())
elif any("query CollieReviewActivity" in arg for arg in args):
    rows = [json.loads((root / "activity.json").read_text())] if any(" author:me " in arg for arg in args) else []
    if any(" reviewed-by:me " in arg for arg in args) and (root / "rereviews.json").exists():
        rows = json.loads((root / "rereviews.json").read_text())
    print(json.dumps({"data": {"search": {"nodes": rows, "pageInfo": {"hasNextPage": False}}}}))
else:
    print((root / "thread").read_text())
""")
    gh.chmod(0o700)
    raise SystemExit


def request(action="", payload=None, *, status=200, tag=None, compare=True):
    connection = HTTPConnection(sys.argv[1], timeout=5)
    headers = {"Authorization": "Bearer " + (root / "token").read_text().strip()}
    if tag:
        headers["If-None-Match"] = tag
    try:
        connection.request("POST" if payload is not None else "GET", "/v1/review" + action,
                           json.dumps(payload) if payload is not None else None, headers)
        response = connection.getresponse()
        body = response.read()
        assert response.status == status, (action, response.status, body)
        if payload is not None:
            assert "ETag" not in response.headers
        if status == 304:
            assert not body
            return
        data = json.loads(body)
        if status == 200 and (action.startswith("/pull") or not compare):
            return data
        if status == 200:
            with host["open_db"](root) as db:
                expected = host["decorate_review_state"](db, provider())
                expected.update(expected_registry())
                assert isinstance(data["updated"], int)
                expected["updated"] = data["updated"]
                assert data == expected, (data, expected)
            return data, response.headers["ETag"]
    finally:
        connection.close()


with host["open_db"](root) as db:
    db.executemany("INSERT INTO review_terminals VALUES (?, 'session', 'block')",
                   [(key,) for key in ("gh:Org/repo/pr/1", "org/repo/pr/2", "branch-review:local", "bad/pr/2")])
for route in ("/v1/provider-canary", "/internal/review"):
    connection = HTTPConnection(sys.argv[1], timeout=5)
    try:
        connection.request("GET", route, headers={"Authorization": "Bearer " + (root / "token").read_text().strip()})
        assert connection.getresponse().status == 404
    finally:
        connection.close()


def settled():
    deadline = time.monotonic() + 4
    while time.monotonic() < deadline:
        data = request(compare=False)
        if not data["refreshing"]:
            return data
        time.sleep(.02)
    raise AssertionError("Registry refresh did not finish")


settled()
initial, tag = request()
assert len(initial["open_diffs"]) == 2
request(tag=tag, status=304)
assert request("/refresh", {}, tag="*", compare=False)["refreshing"]
settled()
initial, _ = request()
request("/seen", {"key": "org/repo#2", "clear": 1}, status=409)
seen, _ = request("/seen", {"key": "Org/repo#2", "clear": False})
assert seen["pulls"][1]["unanswered"] == 0
assert seen["pulls"][1]["feedback_seen_at"] == "2090-01-01T12:00:00Z"
request(tag=tag)
restored, _ = request("/seen", {"key": "org/repo#2", "clear": True})
assert restored == initial
request("/snooze", {"key": "org/repo#3", "duration": "week"}, status=409)
(config / "review.json").write_text(json.dumps(dict(settings, working_hours={"days": [2, 6]})))
for duration in ("week", "next_workday"):
    snoozed, _ = request("/snooze", {"key": "org/repo#1", "duration": duration})
    assert "snoozed_until" in snoozed["pulls"][0]
    with host["open_db"](root) as db:
        until = db.execute("SELECT until FROM review_snoozes").fetchone()[0]
        assert until == hq_review.snooze_until(duration, datetime.now())
(config / "review.json").write_text(json.dumps(settings))
entries[0]["assignees"].append({"login": "me"})
fixture.write_text(json.dumps(entries))
request("/refresh", {}, compare=False)
settled()
updated, _ = request()
assert "snoozed_until" not in updated["pulls"][0]
with host["open_db"](root) as db:
    assert not db.execute("SELECT * FROM review_snoozes").fetchall()

# Use the rollback implementation as the oracle for the complete wire payload.
facts = dict(number=1, title="New release", author={"login": "me"}, baseRefName="main",
             headRefName="feature", isDraft=False, state="OPEN", additions=2, deletions=1,
             changedFiles=1, body="<!--internal--> Details. <!--unfinished",
             labels=[{"name": "Ready", "color": "FF00CC"}, {"name": "Other", "color": "red"}],
             statusCheckRollup=[{"name": "Build", "state": "SUCCESS"},
                                {"name": "Build", "state": "FAILURE"},
                                {"context": "Lint", "state": "PENDING"}])
(root / "facts").write_text(json.dumps(facts))
comment = dict(id="c1", author={"login": "friend"}, createdAt="2026-03-01T12:00:00Z",
               bodyText="Review   this", body="Review\n\n" + "界" * 1800,
               url="https://github.com/org/repo/pull/1#discussion_2",
               diffHunk="@@ -2,2 +2,2 @@\n a\n-old\n+new")
thread = dict(id="t1", path="lib.rs", line=3, originalLine=3, diffSide="LEFT",
              isOutdated=False, isResolved=False, comments={"nodes": [comment], "totalCount": 1},
              recent={"nodes": [comment]})
pull = dict(author={"login": "me"}, reviewThreads={"nodes": [thread]}, comments={"nodes": [
    dict(comment, author={"login": "bot[bot]"}),
    dict(comment, url="https://github.com/org/repo/pull/2#wrong"),
]})
discussion = {"data": {"viewer": {"login": "me"}, "repository": {"pullRequest": pull}}}
(root / "thread").write_text(json.dumps(discussion))
expected = hq_review.github_overview(lambda *args: facts, "org/repo", 1)
expected["discussion"] = hq_review.github_discussion(lambda *args: discussion, "org/repo", 1, set())
assert request("/pull?Org/repo%231") == expected
(root / "thread").write_text('{"errors":[{}]}')
assert request("/pull?org/repo%231") == expected
partial = request("/pull/refresh?org/repo%231")
assert partial["discussion_error"] and "discussion" not in partial
assert partial["checks"] == expected["checks"]
(root / "facts").write_text(json.dumps(dict(facts, number=2)))
request("/pull/refresh?org/repo%231", status=409)
assert request("/pull?org/repo%231") == partial

# A broken saved registry keeps its last snapshot while the independent
# agent reader publishes its new one, then clears the warning on recovery.
settled()
(root / "tuicr.json").write_text("not json")
agents.append(dict(legacy, branch="another"))
(root / "tuicr-reviews.json").write_text(json.dumps(agents))
request("/refresh", {}, compare=False)
degraded = settled()
assert degraded["sources"]["saved"]["errors"] == degraded["errors"] and len(degraded["errors"]) == 1
assert not degraded["sources"]["agents"]["errors"]
assert degraded["registry"] == initial["registry"]
assert degraded["agent_reviews"] == expected_registry()["agent_reviews"]
(root / "tuicr.json").write_text(json.dumps(saved))
request("/refresh", {}, compare=False)
assert not settled()["errors"]
request()

# A task may reference a PR outside configured repositories. Keep its last
# confirmed state on incomplete replies, then drop it on confirmed merge.
with host["open_db"](root) as db:
    db.execute("""INSERT INTO agent_sessions (id, provider, agent_id, session, block, cwd, title, checkout_root)
        VALUES ('one', 'codex', 'thread', 's', 'b', '/', 'Test', '/')""")
    db.execute("INSERT INTO review_links (agent, pr) VALUES ('one', 'org/other#7')")


def linked(repo, state):
    pull = dict(entries[0], number=7, state=state, labels={"nodes": []})
    (root / "linked.json").write_text(json.dumps({"data": {"repository": {"nameWithOwner": repo, "p7": pull}}}))
    request("/refresh", {}, compare=False)
    return settled()["linked_pulls"]


rows = linked("Org/Other", "OPEN")
assert [row["key"] for row in rows] == ["org/other#7"], rows
(root / "linked.json").unlink()
request("/refresh", {}, compare=False)
assert settled()["linked_pulls"] == rows
assert linked("org/wrong", "MERGED") == rows
assert linked("org/other", None) == rows
cache = hq_review.load_feed_cache(root / "review-feed.json", hq_review.config())
assert cache.linked == {"org/other#7": rows[0]}
assert cache.by_repo["org/repo"] == provider()["pulls"]
assert linked("org/other", "MERGED") == []
assert not hq_review.load_feed_cache(root / "review-feed.json", hq_review.config()).linked
pid = (root / "server-pid").read_text().strip()
assert set((root / "parents").read_text().splitlines()) == {
    f"{command} {pid}" for command in ("gh", "tuicr", "tuicr-reviews")
}

# Decoding a page can fail after visiting the first cached PR. That PR
# must stay visible even if the next entry lacks its review evidence.
reviewed = dict(entries[0], number=8, title="Needs another look", labels={"nodes": []},
                viewerReview={"nodes": [{"author": {"login": "me"}, "submittedAt": "2026-01-01"}]},
                commits={"nodes": [{"commit": {"committedDate": "2026-01-02"}}]})
page = root / "rereviews.json"
page.write_text(json.dumps([reviewed]))
request("/refresh", {}, compare=False)
previous = [row for row in settled()["pulls"] if row.get("rereview")]
assert [row["number"] for row in previous] == [8], previous
page.write_text(json.dumps([reviewed, dict(entries[0], number=9)]))
request("/refresh", {}, compare=False)
partial = settled()
assert partial["sources"]["github"]["errors"], partial
assert [row for row in partial["pulls"] if row.get("rereview")] == previous
page.write_text("[]")
request("/refresh", {}, compare=False)
recovered = settled()
assert not recovered["errors"]
assert not any(row.get("rereview") for row in recovered["pulls"])
