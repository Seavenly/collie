#!/usr/bin/env python3
"""Verify the local HQ usage route and shared Collie usage dialog.

Claude and ChatGPT account APIs are simulated on loopback, and Codex is a
fixture program. Logins are throwaway files, so no real account is read. All
allowances and prices here are sample figures.
"""

import json
import os
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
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
from pathlib import Path
usage = Path(__file__).with_name("used")
used = int(usage.read_text()) if usage.exists() else 41
if used == 43:
    # The next refresh fails once, with a previous meter still available.
    usage.write_text("-1")
elif used == -1:
    usage.write_text("44")
    sys.exit(1)
assert sys.argv[1:4] == ["app-server", "--listen", "stdio://"]
hello = json.loads(input())
assert hello["method"] == "initialize"
print(json.dumps({{"id": hello["id"], "result": {{}}}}), flush=True)
assert json.loads(input())["method"] == "initialized"
read = json.loads(input())
assert read["method"] == "account/rateLimits/read"
print(json.dumps({{"id": read["id"], "result": {{"rateLimits": {{
    "primary": {{"usedPercent": used, "windowDurationMins": 300, "resetsAt": {reset}}},
    "secondary": {{"usedPercent": 99, "windowDurationMins": 10080, "resetsAt": {expired}}},
    "individualLimit": {{"unit": "credit", "limit": "2000", "used": "500", "resetsAt": {credits_reset}}},
}}}}}}), flush=True)
""")
    codex.chmod(0o700)
    config = root / "claude"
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
        COLLIE_HQ_STATE=str(root / "state" / "collie-hq"),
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
            token_path = root / "state" / "collie-hq" / "token"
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
                assert json.load(response)["accounts"][0]["windows"][0]["used"] == 42, "Refresh served stale usage"
            # The credit price is read once and reused, not on every refresh.
            assert calls.count("/backend-api/wham/usage/thread_usage/query") == 1, calls
            assert calls.count("/api/oauth/usage") == 2, calls
            # An expired Claude login is never used; Claude Code must renew it.
            fresh = login.read_text()
            login.write_text(json.dumps({"claudeAiOauth": {
                "accessToken": CLAUDE_TOKEN, "expiresAt": (int(time.time()) - 60) * 1000}}))
            with urlopen(request, timeout=10) as response:
                stale = json.load(response)
            assert [account["provider"] for account in stale["accounts"]] == ["codex"], stale
            assert "Claude Code's sign-in on this host has expired" in stale["message"], stale
            assert calls.count("/api/oauth/usage") == 2, "An expired login reached the API"
            login.write_text(fresh)
            (root / "used").write_text("41")
            with urlopen(request, timeout=10) as response:
                data = json.load(response)
            assert data["message"] is None and data["accounts"][0]["windows"][0]["used"] == 41, data
            (root / "used").write_text("43")
            print("PASS HQ reads account limits and spend from provider APIs and limits the response to meter fields")
            subprocess.run([str(binary), "--proof", str(output)], env=dict(
                env, COLLIE_DEMO="1", COLLIE_FOLDED_TERMINAL_PROOF="1", COLLIE_USAGE_UI_PROOF="1",
                COLLIE_HQ_URL=origin, COLLIE_HQ_TOKEN_FILE=str(token_path),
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
        finally:
            service.terminate()
            service.wait(timeout=5)
            api.shutdown()


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="collie-usage-") as directory:
        prove(Path(directory), Path(sys.argv[1]).resolve(), Path(sys.argv[2]).resolve())
