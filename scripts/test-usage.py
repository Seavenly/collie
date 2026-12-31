#!/usr/bin/env python3
"""Verify the local HQ usage route, its history, and the shared usage dialog.

Claude and ChatGPT account APIs are simulated on loopback, and Codex is a
fixture program. Logins are throwaway files, so no real account is read. All
allowances and prices here are sample figures.
"""

import json
import os
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
import sqlite3
import subprocess
import sys
import tempfile
import threading
import time
from urllib.error import HTTPError
from urllib.request import Request, urlopen

CLAUDE_TOKEN = "fixture-claude-token"
CHATGPT_TOKEN = "fixture-chatgpt-token"
THREAD = "00000000-0000-4000-8000-00000000c0de"
CLAUDE_SESSION = "00000000-0000-4000-8000-0000000c1a0d"


def collie_sessions(state):
    """Record one Codex and one Claude session as Collie's own."""
    db = sqlite3.connect(state / "attention.sqlite3")
    for provider, agent, title in (("codex", THREAD, "Fixture task"), ("claude", CLAUDE_SESSION, "Fixture review")):
        db.execute(
            "INSERT INTO agent_sessions (id, provider, agent_id, session, block, cwd, title) VALUES (?, ?, ?, ?, ?, ?, ?)",
            (f"{provider}-fixture", provider, agent, "session-fixture", "block-fixture", "/fixture/web-app", title))
    db.commit()
    db.close()


def claude_reply(log, message, output):
    """Append one Claude Code reply, written as two records as Claude Code does."""
    at = time.strftime("%Y-%m-%dT%H:%M:%S.000Z", time.gmtime())
    record = {"type": "assistant", "timestamp": at, "effort": "high", "sessionId": CLAUDE_SESSION,
              "message": {"id": message, "model": "claude-sonnet-5-5", "role": "assistant",
                          "content": [{"type": "text", "text": "private reply text"}],
                          "usage": {"input_tokens": 1200, "output_tokens": output,
                                    "cache_read_input_tokens": 40000, "cache_creation_input_tokens": 800}}}
    with log.open("a") as file:
        file.write(json.dumps(record) + "\n" + json.dumps(record) + "\n")


def provider_api(reset, weekly, calls, limited):
    """Answer the two account API calls Collie Server makes, and check them.
    While `limited` is set, the Claude account API refuses with 429."""

    class Handler(BaseHTTPRequestHandler):
        def log_message(self, format, *args):
            pass

        def reply(self, status, body):
            data = json.dumps(body).encode()
            self.send_response(status)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(data)))
            self.end_headers()
            self.wfile.write(data)

        def do_GET(self):
            calls.append(self.path)
            if self.path != "/api/oauth/usage":
                return self.reply(404, {})
            if self.headers["Authorization"] != f"Bearer {CLAUDE_TOKEN}":
                return self.reply(401, {})
            assert self.headers["anthropic-beta"].startswith("oauth-"), self.headers
            if limited.is_set():
                return self.reply(429, {"error": {"type": "rate_limit_error"}})
            self.reply(200, {
                "five_hour": {"utilization": 63, "resets_at": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime(reset))},
                "seven_day": {"utilization": 99.9, "resets_at": weekly},
                "seven_day_opus": None,
                "spend": {"enabled": True,
                          "used": {"amount_minor": 1234, "currency": "USD", "exponent": 2},
                          "limit": {"amount_minor": 5000, "currency": "USD", "exponent": 2}},
                "request_id": "private-id",
            })

        def do_POST(self):
            calls.append(self.path)
            body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
            if self.path != "/backend-api/wham/usage/thread_usage/query":
                return self.reply(404, {})
            assert self.headers["Authorization"] == f"Bearer {CHATGPT_TOKEN}", self.headers
            assert self.headers["ChatGPT-Account-Id"] == "fixture-account", self.headers
            assert body == {"thread_ids": [THREAD]}, body
            self.reply(200, {"threads": [{"thread_id": THREAD, "estimated_usage_credits_micros": 8_000_000,
                                          "estimated_usage_usd_micros": 2_000_000}]})

    server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    return server


def prove(root, binary, output):
    reset = int(time.time()) + 4 * 3600
    expired = reset - 5 * 3600
    weekly = reset + 6 * 86400 + 9 * 3600
    credits_reset = int(time.time()) + 10 * 86400
    codex = root / "codex"
    codex.write_text(f"""#!{sys.executable}
import json
import sys
import time
from pathlib import Path
here = Path(__file__).parent
usage = here / "used"
assert sys.argv[1:4] == ["app-server", "--listen", "stdio://"]

def reply(request, result):
    print(json.dumps({{"id": request["id"], "result": result}}), flush=True)

for line in sys.stdin:
    request = json.loads(line)
    method = request.get("method")
    if method == "initialize":
        reply(request, {{}})
    elif method == "account/rateLimits/read":
        used = int(usage.read_text()) if usage.exists() else 41
        if used == 43:
            # The next refresh fails once, with a previous meter still available.
            usage.write_text("-1")
        elif used == -1:
            usage.write_text("44")
            sys.exit(1)
        if used == 42:
            reply(request, {{"rateLimits": {{"secondary": {{
                "usedPercent": used, "windowDurationMins": 10080, "resetsAt": {weekly}
            }}}}}})
            continue
        reply(request, {{"rateLimits": {{
            "primary": {{"usedPercent": used, "windowDurationMins": 300, "resetsAt": {reset}}},
            "secondary": {{"usedPercent": 99, "windowDurationMins": 10080, "resetsAt": {expired}}},
            "individualLimit": {{"unit": "credit", "limit": "2000", "used": "500", "resetsAt": {credits_reset}}},
        }}}})
    elif method == "account/read":
        plan = "business" if (here / "turns").exists() else "prolite"
        reply(request, {{"account": {{"planType": plan}}}})
    elif method == "account/usage/read":
        thread = (request.get("params") or {{}}).get("threadId")
        if thread is None:
            today = time.strftime("%Y-%m-%d")
            total = 5000000 if (here / "turns").exists() else 4000000
            reply(request, {{"summary": {{}}, "dailyUsageBuckets": [{{"startDate": today, "tokens": total}}]}})
            continue
        # Codex reports a thread's usage so far; it grows with each turn.
        turns = here / "turns"
        if not turns.exists():
            reply(request, {{"threadUsage": None}})
            continue
        n = int(turns.read_text())
        reply(request, {{"summary": {{}}, "threadUsage": {{
            "threadId": thread, "estimatedUsageCreditsMicros": n * 2_000_000, "groups": [{{
                "model": "gpt-fixture", "reasoningEffort": "high", "speed": "standard",
                "inputTokens": n * 3000, "cachedInputTokens": n * 2000, "netNewInputTokens": n * 1000,
                "outputTokens": n * 100, "totalTokens": n * 3100, "estimatedUsageCreditsMicros": n * 2_000_000,
            }}],
        }}}})
""")
    codex.chmod(0o700)
    claude = root / "claude"
    claude.write_text(f"""#!{sys.executable}
import json, os, sys
from pathlib import Path
root = Path(__file__).parent
status = sys.argv[1:] == ["auth", "status", "--json"]
if not status:
    assert sys.argv[1:] == ["--safe-mode", "-p", "--no-session-persistence",
                            "--input-format", "stream-json", "--output-format", "stream-json", "--verbose"]
    assert os.environ["CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC"] == "1"
assert not sys.stdin.read()
with (root / "checks").open("a") as out:
    print("status" if status else "startup", file=out)
mode = (root / "mode").read_text()
login = Path(os.environ["CLAUDE_CONFIG_DIR"]) / ".credentials.json"
if mode == "renew" or (mode == "initialized" and not status):
    login.write_text((root / "renewed").read_text())
elif mode == "logout":
    login.unlink()
elif mode == "timeout" or (mode == "slow-startup" and not status):
    import time
    time.sleep(30)
elif mode == "error":
    sys.exit("private-cli-error")
print(json.dumps({{"loggedIn": mode != "logout", "email": "private-cli-email"}}))
sys.exit(1 if mode == "logout" else 0)
""")
    claude.chmod(0o700)
    config = root / "claude-home"
    config.mkdir()
    login = config / ".credentials.json"
    login.write_text(json.dumps({"claudeAiOauth": {
        "accessToken": CLAUDE_TOKEN, "refreshToken": "never-sent", "expiresAt": (reset + 3600) * 1000,
    }}))
    codex_home = root / "codex-home"
    sessions = codex_home / "sessions" / "2031" / "01" / "02"
    sessions.mkdir(parents=True)
    (sessions / f"rollout-2031-01-02T09-00-00-{THREAD}.jsonl").write_text("")
    (codex_home / "auth.json").write_text(json.dumps({"auth_mode": "chatgpt", "tokens": {
        "access_token": CHATGPT_TOKEN, "account_id": "fixture-account", "refresh_token": "never-sent",
    }}))
    calls = []
    limited = threading.Event()
    api = provider_api(reset, weekly, calls, limited)
    api_origin = f"http://127.0.0.1:{api.server_address[1]}"
    settings_file = config / "settings.json"
    env = dict(
        os.environ, PATH=f"{root}:{os.environ['PATH']}", XDG_STATE_HOME=str(root / "state"),
        XDG_CONFIG_HOME=str(root / "config"), REX_SERVER=str(root / "unused-rex.sock"),
        CLAUDE_CONFIG_DIR=str(config), CODEX_HOME=str(codex_home),
        COLLIE_SERVER_STATE=str(root / "state" / "collie/server"),
        COLLIE_CLAUDE_API_ORIGIN=api_origin, COLLIE_CHATGPT_API_ORIGIN=api_origin,
    )
    # HQ prefers mise shims over PATH. Never launch a real provider in this fixture.
    env["MISE_DATA_DIR"] = str(root / "mise")
    server = os.environ.get("COLLIE_TEST_SERVER") or str(
        Path(__file__).resolve().parents[1] / "server/target/debug/collie-server")
    assert Path(server).is_file(), f"Build Collie Server first or set COLLIE_TEST_SERVER: {server}"
    host = [server]
    # Status lines from earlier releases are removed; any other is left alone.
    old = {"language": "english", "statusLine": {"type": "command",
           "command": f"'{server}' record-claude '{root / 'state'}'"}}
    settings_file.write_text(json.dumps(old))
    subprocess.run(host + ["setup-claude-usage"], env=env, check=True, capture_output=True)
    assert json.loads(settings_file.read_text()) == {"language": "english"}
    mine = {"language": "english", "statusLine": {"type": "command", "command": "existing-status-line"}}
    settings_file.write_text(json.dumps(mine))
    subprocess.run(host + ["setup-claude-usage"], env=env, check=True, capture_output=True)
    assert json.loads(settings_file.read_text()) == mine
    # An old status line still calling the recorder stays quiet.
    quiet = subprocess.run(host + ["record-claude", str(root / "state")], input='{"rate_limits": {}}',
                           capture_output=True, text=True, check=True)
    assert quiet.stdout == "" and not (root / "state" / "claude-usage.json").exists()
    with subprocess.Popen(
        host + ["serve", "--port", "0"],
        env=env, text=True, stdout=subprocess.PIPE,
    ) as service:
        try:
            address = service.stdout.readline().strip().rsplit(" ", 1)[-1]
            assert address.startswith("127.0.0.1:"), address
            origin = f"http://{address}"
            token_path = root / "state" / "collie/server" / "token"
            collie_sessions(root / "state" / "collie/server")
            try:
                urlopen(origin + "/v1/usage", timeout=3)
            except HTTPError as error:
                assert error.code in (401, 404), error
            else:
                raise AssertionError("Usage was readable without the HQ token")
            request = Request(origin + "/v1/usage", headers={
                "Authorization": f"Bearer {token_path.read_text().strip()}",
            })
            with urlopen(request, timeout=10) as response:
                data = json.load(response)
            assert data["message"] is None, data
            assert [(account["provider"], account["windows"][0]["used"]) for account in data["accounts"]] == [
                ("codex", 41), ("claude", 63),
            ]
            assert all(account["windows"][0]["resets_at"] == reset
                       for account in data["accounts"])
            assert all(account["windows"][0]["duration_seconds"] == 18000 for account in data["accounts"])
            codex_spend = data["accounts"][0]["windows"][-1]
            assert codex_spend["label"] == "Monthly spend" and codex_spend["used"] == 25, codex_spend
            assert codex_spend["amounts"] == [
                {"used": 125.0, "limit": 500.0, "unit": "USD"},
                {"used": 500.0, "limit": 2000.0, "unit": "credits"},
            ], codex_spend
            assert codex_spend["resets_at"] == credits_reset
            claude_spend = data["accounts"][1]["windows"][-1]
            assert claude_spend["amounts"] == [{"used": 12.34, "limit": 50.0, "unit": "USD"}], claude_spend
            assert 0 < claude_spend["resets_at"] - time.time() <= 31 * 86400
            text = json.dumps(data)
            for private in ("private-id", "never-sent", CLAUDE_TOKEN, CHATGPT_TOKEN, "fixture-account"):
                assert private not in text, private
            # An ordinary reopen uses HQ's cached result. Explicit Refresh must
            # consult the provider even if the user just opened the dialog.
            (root / "used").write_text("42")
            with urlopen(request, timeout=10) as response:
                assert json.load(response)["accounts"][0]["windows"][0]["used"] == 41
            request.add_header("Cache-Control", "no-cache")
            with urlopen(request, timeout=10) as response:
                refreshed = json.load(response)
                assert refreshed["accounts"][0]["windows"][0]["used"] == 42, "Refresh served stale usage"
                personal = refreshed["history"]["providers"][0]
                assert not personal["days"] and not personal["tasks"], personal
                assert personal["accounts"][0]["days"] == {time.strftime("%Y-%m-%d"): 4_000_000}, personal
            subprocess.run([str(binary), "--proof", str(output)], env=dict(
                env, COLLIE_DEMO="1", COLLIE_FOLDED_TERMINAL_PROOF="1", COLLIE_USAGE_UI_PROOF="personal",
                COLLIE_SERVER_URL=origin, COLLIE_SERVER_TOKEN_FILE=str(token_path),
            ), check=True, timeout=30)
            # That refresh began counting this host's Collie sessions. Replies
            # from then on are counted; one written as two records counts once.
            time.sleep(1.1)
            project = config / "projects" / "-fixture-web-app"
            project.mkdir(parents=True)
            claude_log = project / f"{CLAUDE_SESSION}.jsonl"
            claude_reply(claude_log, "msg-1", 300)
            subagents = project / CLAUDE_SESSION / "subagents"
            subagents.mkdir(parents=True)
            claude_reply(subagents / "agent-a1.jsonl", "msg-2", 100)
            (root / "turns").write_text("2")
            rollout = sessions / f"rollout-2031-01-02T09-00-00-{THREAD}.jsonl"
            os.utime(rollout, (time.time() + 5, time.time() + 5))
            # The credit price is read once and reused, not on every refresh.
            assert calls.count("/backend-api/wham/usage/thread_usage/query") == 1, calls
            assert calls.count("/api/oauth/usage") == 2, calls
            # Claude Code owns renewal. Status may report loggedIn even offline.
            checks = root / "checks"
            assert not checks.exists(), "A valid credential started Claude Code"
            fresh = login.read_text()
            (root / "renewed").write_text(fresh)
            expired_login = json.dumps({"claudeAiOauth": {
                "accessToken": "expired", "expiresAt": (int(time.time()) - 60) * 1000}})
            rejected = json.dumps({"claudeAiOauth": {"accessToken": "rejected", "expiresAt": reset * 1000}})

            def refresh(mode):
                (root / "mode").write_text(mode)
                with urlopen(request, timeout=10) as response:
                    result = json.load(response)
                assert "private-cli-" not in json.dumps(result)
                return result

            login.write_text(expired_login)
            renewed = refresh("renew")
            assert renewed["message"] is None and renewed["accounts"][1]["provider"] == "claude", renewed
            assert calls.count("/api/oauth/usage") == 3, "An expired token reached the API"
            assert checks.read_text().splitlines() == ["status"]
            login.write_text(rejected)
            assert refresh("renew")["message"] is None
            assert calls.count("/api/oauth/usage") == 5, "Expected one retry after 401"
            login.write_text(rejected)
            assert refresh("offline")["message"] == "Could not refresh Claude usage from this host."
            assert calls.count("/api/oauth/usage") == 6, "A rejected token was reused"
            assert checks.read_text().splitlines() == ["status"] * 3
            login.write_text(expired_login)
            for mode in ("offline", "error", "timeout", "slow-startup"):
                checks.write_text("")
                stale = refresh(mode)
                expected = ["status", "startup"] if mode in ("offline", "slow-startup") else ["status"]
                assert checks.read_text().splitlines() == expected
                assert stale["accounts"][1]["windows"][0]["used"] == 63
                assert stale["message"] == "Could not refresh Claude usage from this host.", stale
            # A fully initialized profile can report loggedIn without renewing.
            checks.write_text("")
            recovered = refresh("initialized")
            assert recovered["message"] is None and login.read_text() == fresh, recovered["message"]
            assert checks.read_text().splitlines() == ["status", "startup"]
            checks.write_text("")
            login.write_text(expired_login)
            signed_out = refresh("logout")
            assert [a["provider"] for a in signed_out["accounts"]] == ["codex"]
            assert "Sign in" in signed_out["message"]
            assert refresh("logout")["message"] == signed_out["message"]
            assert checks.read_text().splitlines() == ["status"]
            assert calls.count("/api/oauth/usage") == 7
            login.write_text(fresh)
            print("PASS Claude Code renews expired or rejected tokens, keeps stale readings offline and confirms sign-out")
            (root / "used").write_text("41")
            with urlopen(request, timeout=10) as response:
                data = json.load(response)
            assert data["message"] is None and data["accounts"][0]["windows"][0]["used"] == 41, data
            print("PASS HQ reads account limits and spend from provider APIs and limits the response to meter fields")
            with urlopen(request, timeout=20) as response:
                data = json.load(response)
            history = {p["provider"]: p for p in data["history"]["providers"]}
            today = time.strftime("%Y-%m-%d")
            assert data["history"]["month"] == today[:7], data["history"]
            codex_history, claude_history = history["codex"], history["claude"]
            assert codex_history["problem"] is None and claude_history["problem"] is None, history
            # The thread was new to Collie, so all of its use counts: two turns.
            assert codex_history["days"] == [{"day": today, "input": 2000, "cached": 4000, "cache_write": 0, "output": 200}], codex_history
            assert codex_history["models"][0]["label"] == "gpt-fixture" and codex_history["models"][0]["cost"] == 4_000_000
            # Four credits at the account's own price of $0.25 a credit.
            assert abs(codex_history["models"][0]["usd"] - 1.0) < 1e-9, codex_history["models"]
            assert codex_history["tasks"][0]["title"] == "Fixture task" and codex_history["tasks"][0]["repo"] == "web-app"
            assert codex_history["accounts"][0]["tokens"] == 5_000_000, codex_history["accounts"]
            assert codex_history["accounts"][0]["days"] == {today: 5_000_000}, "Refresh served stale daily tokens"
            spend = codex_history["accounts"][0]["spend"][0]
            assert (spend["used"], spend["limit"], spend["unit"], spend["usd"]) == (500.0, 2000.0, "credits", 125.0), spend
            assert claude_history["days"] == [{"day": today, "input": 2400, "cached": 80000, "cache_write": 1600, "output": 400}], claude_history
            assert claude_history["models"][0]["label"] == "Sonnet 5.5" and claude_history["models"][0]["effort"] == "high"
            assert claude_history["tasks"][0]["title"] == "Fixture review" and claude_history["tasks"][0]["sessions"] == 1
            # Claude reports no account total, so what ran outside Collie is unknown.
            assert all(a["tokens"] is None for a in claude_history["accounts"]), claude_history["accounts"]
            text = json.dumps(data)
            for private in ("private reply text", "fixture-account", "/fixture/web-app", str(config)):
                assert private not in text, private
            with sqlite3.connect(root / "state" / "collie/server" / "usage.sqlite3") as history_db:
                stored = "\n".join(history_db.iterdump())
            assert "private reply text" not in stored and "fixture-account" not in stored
            print("PASS HQ counts what Collie's own sessions used, by day, model and task, and keeps only numbers")
            # A Claude Code release that changes its session format stops the
            # count rather than miscounting, and says so.
            with (subagents / "agent-a1.jsonl").open("a") as file:
                file.write(json.dumps({"type": "assistant", "timestamp": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()),
                                       "message": {"id": "msg-3", "model": "claude-sonnet-5-5", "tokens": {"in": 5}}}) + "\n")
            with urlopen(request, timeout=20) as response:
                data = json.load(response)
            claude_history = next(p for p in data["history"]["providers"] if p["provider"] == "claude")
            assert claude_history["problem"] == "format", claude_history
            assert claude_history["days"][0]["output"] == 400, "An unreadable reply changed the count"
            status = Request(origin + "/v1/usage?status=1", headers={
                "Authorization": f"Bearer {token_path.read_text().strip()}"})
            with urlopen(status, timeout=10) as response:
                assert json.load(response) == {"problems": [{"provider": "claude", "problem": "format"}]}
            print("PASS HQ reports a changed session format instead of miscounting")
            (root / "used").write_text("43")
            subprocess.run([str(binary), "--proof", str(output)], env=dict(
                env, COLLIE_DEMO="1", COLLIE_FOLDED_TERMINAL_PROOF="1", COLLIE_USAGE_UI_PROOF="1",
                COLLIE_SERVER_URL=origin, COLLIE_SERVER_TOKEN_FILE=str(token_path),
            ), check=True, timeout=30)
            # When Claude's account API limits Collie, keep the last reading
            # and leave the API alone for a while, even on a manual refresh.
            limited.set()
            with urlopen(request, timeout=10) as response:
                data = json.load(response)
            assert [account["provider"] for account in data["accounts"]] == ["codex", "claude"], data
            assert data["accounts"][1]["windows"][0]["used"] == 63, data
            assert "Claude is limiting usage checks" in data["message"], data
            asked = calls.count("/api/oauth/usage")
            limited.clear()
            with urlopen(request, timeout=10) as response:
                again = json.load(response)
            assert "Claude is limiting usage checks" in again["message"], again
            assert calls.count("/api/oauth/usage") == asked, "Refresh ignored Claude's rate limit"
            print("PASS HQ keeps the last Claude reading and backs off when the account API limits it")
            # A change to a personal plan must not count the previous billed
            # tokens twice. Only the increase in the local counter is new.
            (root / "turns").unlink()
            with sqlite3.connect(codex_home / "state_5.sqlite") as index:
                index.execute("CREATE TABLE threads(id TEXT PRIMARY KEY, tokens_used INTEGER)")
                index.execute("INSERT INTO threads VALUES (?, 6200)", (THREAD,))
            for offset, total in enumerate((6200, 7100, 7100), start=10):
                with sqlite3.connect(codex_home / "state_5.sqlite") as index:
                    index.execute("UPDATE threads SET tokens_used = ?", (total,))
                os.utime(rollout, (time.time() + offset, time.time() + offset))
                with urlopen(request, timeout=20) as response:
                    personal = json.load(response)["history"]["providers"][0]
                assert personal["tasks"][0]["tokens"] == total, personal
            assert personal["tasks"][0]["unpriced"] and personal["tasks"][0]["usd"] is None
            print("PASS personal task totals use only new tokens from the local thread index")
        finally:
            service.terminate()
            service.wait(timeout=5)
            api.shutdown()


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="collie-usage-") as directory:
        prove(Path(directory), Path(sys.argv[1]).resolve(), Path(sys.argv[2]).resolve())
