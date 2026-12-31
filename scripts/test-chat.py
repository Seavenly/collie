"""Real Rex and Collie Server, with private provider logs and a recording terminal."""

import base64
import json
import os
import shlex
import shutil
import sqlite3
import subprocess
import sys
import tempfile
import time
import uuid
from contextlib import ExitStack
from pathlib import Path
from urllib.error import HTTPError
from urllib.request import Request, urlopen


def claude_managed():
    """Mirror collie-server's managed Claude Code policy check for this host.

    A policy only allows the startup probe when it is plain JSON whose hooks
    all wait for a tool call, which an initialize-only probe never makes."""
    keys = {"$schema", "env", "hooks", "parentSettingsBehavior", "permissions"}
    tool_events = {"PermissionRequest", "PostToolUse", "PostToolUseFailure", "PreToolUse"}

    def inert(path):
        try:
            policy = json.loads(path.read_text())
        except (OSError, ValueError):
            return False
        hooks = policy.get("hooks", {}) if isinstance(policy, dict) else None
        return (isinstance(policy, dict) and set(policy) <= keys and isinstance(hooks, dict)
                and set(hooks) <= tool_events)

    def blocks(path):
        return path.exists() and not inert(path)

    folders = [Path("/etc/claude-code"), Path("/Library/Application Support/ClaudeCode")]
    plists = [Path("/Library/Managed Preferences/com.anthropic.claudecode.plist")]
    if user := os.environ.get("USER"):
        plists.append(Path("/Library/Managed Preferences") / user / "com.anthropic.claudecode.plist")
    for folder in folders:
        drop_ins = folder / "managed-settings.d"
        if (blocks(folder / "managed-settings.json") or (folder / "managed-mcp.json").exists()
                or (drop_ins.exists() and any(not inert(p) for p in drop_ins.iterdir()))):
            return True
    return any(p.exists() for p in plists)


def run(app, server, captures, provider, root, stack):
    rex = shutil.which("rex")
    assert rex, "Rex CLI required"
    # Clipboard uploads ask the server to verify the active Rex process.
    tools = root / ".local/bin"
    tools.mkdir(parents=True)
    (tools / "rex").symlink_to(Path(rex).resolve())
    # A second provider invocation may only enumerate the catalog. It must
    # never receive a draft, launch tools or start a model turn.
    probe = tools / provider
    probe.write_text(f"#!{sys.executable}\n" + """
import json, os, shlex, subprocess, sys, tomllib
from pathlib import Path
root = Path.cwd()
if sys.argv[1:] == ["agents", "--json"]:
    # Before a restart, Collie asks Claude for background work in this folder.
    print("[]")
    raise SystemExit(0)
if sys.argv[1] in ("--resume", "resume"):
    # Apply in the model picker restarts the conversation with its choice.
    # Report the resume as the real provider does, then keep serving Chat.
    # Rex starts the terminal with the account's home, not the fixture's.
    (root / "resumed.json").write_text(json.dumps(sys.argv[1:]))
    if sys.argv[1] == "--resume":
        hooks = json.loads(sys.argv[sys.argv.index("--settings") + 1])["hooks"]
    else:
        hooks = {}
        for i, option in enumerate(sys.argv):
            if option == "-c" and sys.argv[i + 1].startswith("hooks."):
                hooks.update(tomllib.loads(sys.argv[i + 1])["hooks"])
    payload = {"hook_event_name": "SessionStart", "source": "resume",
               "session_id": sys.argv[2], "cwd": str(root)}
    for group in hooks["SessionStart"]:
        for hook in group["hooks"]:
            subprocess.run(shlex.split(hook["command"]), input=json.dumps(payload), text=True,
                           check=True, stdout=subprocess.DEVNULL)
    fake = json.loads((root / "provider-args.json").read_text())
    os.execv(sys.executable, [sys.executable, *fake, "--resumed"])
assert root == Path.home()
command = {"name": "fixture-review", "description": "Review the changes", "enabled": True}
first = json.loads(input())
if Path(sys.argv[0]).name == "codex":
    assert sys.argv[1:] == ["app-server"] and first["method"] == "initialize"
    print(json.dumps({"id": first["id"], "result": {}}), flush=True)
    assert json.loads(input())["method"] == "initialized"
    request = json.loads(input())
    assert request["method"] == "skills/list" and request["params"]["cwds"] == [str(root)]
    result = {"cwd": str(root), "skills": [command, dict(command, name="fixture-hidden", enabled=False)]}
    print(json.dumps({"id": request["id"], "result": {"data": [result]}}), flush=True)
    request = json.loads(input())
    assert request["method"] == "model/list"
    efforts = [{"reasoningEffort": e, "description": f"{e.title()} reasoning"} for e in ("low", "medium", "high")]
    models = [{"model": f"gpt-fixture-{name.lower()}", "displayName": f"GPT Fixture {name}", "hidden": False,
               "description": f"{name} fixture model", "supportedReasoningEfforts": efforts}
              for name in ("Terra", "Luna")]
    models.append(dict(models[0], model="gpt-fixture-hidden", hidden=True))
    print(json.dumps({"id": request["id"], "result": {"data": models, "nextCursor": None}}), flush=True)
else:
    assert json.loads(sys.argv[sys.argv.index("--settings")+1])["disableAllHooks"] is True
    assert "--strict-mcp-config" in sys.argv and "--no-session-persistence" in sys.argv
    assert first["request"]["subtype"] == "initialize"
    rest = [json.loads(line) for line in sys.stdin if line.strip()]
    if "--model" in sys.argv:
        [usage] = rest
        assert usage["request"]["subtype"] == "get_context_usage"
        print(json.dumps({"type": "control_response", "response": {"request_id": usage["request_id"],
              "response": {"model": sys.argv[sys.argv.index("--model")+1], "rawMaxTokens": 640000}}}))
        sys.exit()
    assert not rest
    levels = ["low", "medium", "high", "xhigh", "max"]
    models = [{"value": "default", "displayName": "Default (recommended)",
               "description": "Use the default model (currently Opus 5.6)",
               "supportsEffort": True, "supportedEffortLevels": levels}]
    models += [{"value": value, "displayName": name, "description": f"{name} 5.6 · fixture",
                "supportsEffort": True, "supportedEffortLevels": levels}
               for value, name in (("opus", "Opus"), ("sonnet", "Sonnet"), ("haiku", "Haiku"))]
    print(json.dumps({"type": "control_response", "response": {"request_id": first["request_id"],
          "response": {"commands": [command], "models": models}}}))
""")
    probe.chmod(0o700)
    # Collie prefers mise shims over PATH, and a Rex terminal starts with the
    # account's home. Give both the fixture's own shims, so no test ever
    # launches a real provider.
    shims = root / "mise" / "shims"
    shims.mkdir(parents=True)
    (shims / provider).symlink_to(probe)
    managed = provider == "claude" and claude_managed()
    if managed:
        # Collie never runs Claude Code to list commands under a managed
        # policy that could run hooks at startup, since per-run settings
        # cannot override managed hooks. Check the passive discovery it uses
        # instead. Without the provider's own answer there is no model list.
        command = root / ".claude" / "commands" / "fixture-review.md"
        command.parent.mkdir(parents=True)
        command.write_text("Review the changes\n")
    socket = root / "rex.sock"
    config = root / "init.lua"
    config.touch()
    hq = root / "hq"
    env = {
        "HOME": str(root),
        "PATH": "/usr/bin:/bin",
        "REX_SERVER": str(socket),
        "ZDOTDIR": str(root),
        "COLLIE_SERVER_STATE": str(hq),
        "XDG_CONFIG_HOME": str(root / "config"),
        "XDG_STATE_HOME": str(root / "state"),
        "COLLIE_SOCKET": str(socket),
        "MISE_DATA_DIR": str(root / "mise"),
    }

    def start(*args):
        process = subprocess.Popen(
            args, env=env, stdout=subprocess.PIPE, text=True, cwd=root
        )
        stack.callback(process.wait, timeout=10)
        stack.callback(process.terminate)
        return process

    daemon = start(
        rex,
        "server",
        "run",
        "--listen",
        f"unix://{socket}",
        "--state-dir",
        str(root / "rex"),
        "--config",
        str(config),
        "--restore=false",
    )
    deadline = time.monotonic() + 10
    while not socket.is_socket():
        assert time.monotonic() < deadline and daemon.poll() is None, (
            "Rex did not start"
        )
        time.sleep(0.05)
    service = start(server, "serve", "--port", "0")
    url = "http://" + service.stdout.readline().split()[-1]
    task, native = uuid.uuid4().hex, str(uuid.uuid4())
    if provider == "codex":
        path = root / ".codex/sessions/2026/01/02" / f"rollout-test-{native}.jsonl"
        header = {"type": "session_meta", "payload": {"id": native, "cwd": str(root)}}

        def message(role, text):
            return {
                "type": "response_item",
                "payload": {
                    "type": "message",
                    "role": role,
                    "content": [
                        {
                            "type": "output_text"
                            if role == "assistant"
                            else "input_text",
                            "text": text,
                        }
                    ],
                },
            }
    else:
        path = root / ".claude/projects/test" / f"{native}.jsonl"
        header = {"sessionId": native, "cwd": str(root), "type": "system"}

        def message(role, text):
            return {
                "type": role,
                "sessionId": native,
                "message": {"content": [{"type": "text", "text": text}]},
            }

    path.parent.mkdir(parents=True)
    prompt = message("user", "How does recovery work?")
    image = base64.b64encode((Path(__file__).resolve().parents[1] / "assets/logo.png").read_bytes()).decode("ascii")
    if provider == "codex":
        prompt["payload"]["content"].append(
            {"type": "input_image", "image_url": "data:image/png;base64," + image}
        )
    else:
        prompt["message"]["content"].append(
            {"type": "image", "source": {"type": "base64", "data": image}}
        )
    parts = prompt["payload" if provider == "codex" else "message"]["content"]
    parts.extend([parts[-1]] * 4)
    if provider == "codex":
        # Codex CLI wraps clipboard images in input_text metadata.
        caption, *images = parts
        parts.clear()
        for i, block in enumerate(images, 1):
            parts.extend([
                {"type": "input_text", "text": f'<image name=[Image #{i}] path="/tmp/codex-clipboard-test{i}.png">'},
                block,
                {"type": "input_text", "text": "</image>"},
            ])
        caption["text"] = " ".join(f"[Image #{i}]" for i in range(1, 6)) + " " + caption["text"]
        parts.append(caption)
        delegated = [
            {
                "type": "response_item",
                "payload": {
                    "type": "function_call",
                    "name": "spawn_agent",
                    "call_id": "historic",
                    "arguments": json.dumps({"message": "Check old retries"}),
                },
            },
            {
                "type": "response_item",
                "payload": {
                    "type": "function_call_output",
                    "call_id": "historic",
                    "output": "Checked earlier work",
                },
            },
        ]
    else:
        delegated = [
            {
                "sessionId": native,
                "type": "assistant",
                "message": {
                    "content": [
                        {
                            "type": "tool_use",
                            "id": "historic",
                            "name": "Agent",
                            "input": {"description": "Check old retries"},
                        }
                    ]
                },
            },
            {
                "sessionId": native,
                "type": "user",
                "message": {
                    "content": [
                        {
                            "type": "tool_result",
                            "tool_use_id": "historic",
                            "content": "Checked earlier work",
                        }
                    ]
                },
            },
        ]
    operations = []
    if provider == "codex":
        operations = [{
            "type": "event_msg",
            "payload": {
                "type": "item_completed", "thread_id": native,
                "item": {
                    "type": "CommandExecution", "id": "exec-" + uuid.uuid4().hex,
                    "source": "unified_exec_startup", "status": "completed", "exit_code": 0,
                    "parsed_cmd": [
                        {"type": "read", "path": "src/upload.rs"},
                        {"type": "search", "query": "resume", "path": "src"},
                        {"type": "list_files", "path": "src"},
                        {"type": "unknown", "cmd": "private wrapper details"},
                    ],
                },
            },
        }]
    path.write_text(
        "".join(
            json.dumps(item) + "\n"
            for item in [
                header,
                message("user", "Please verify recovery."),
                *delegated,
                # Outgrow the desktop Chat window (1000 entries) so jumps reach
                # history beyond what stays loaded.
                *(message("assistant", f"Earlier check {i}") for i in range(1015)),
                prompt,
                *operations,
                message("assistant", "Resume from the **last confirmed byte**."),
            ]
        )
    )
    fake = root / "provider.py"
    fake.write_text("""from pathlib import Path
import json,sys,time
# A restart from the model picker resumes after the first exchange.
if sys.argv[6:] != ["--resumed"]:
    line = input()
    Path(sys.argv[1]).write_text(line)
    with open(sys.argv[2], 'a') as stream:
        stream.write(sys.argv[3]+'\\n'+sys.argv[4]+'\\n')
import os, sqlite3, tty, termios
def phase(value):
    with sqlite3.connect(Path(sys.argv[1]).parent/"hq/attention.sqlite3") as db:
        db.execute("UPDATE agent_activity SET phase=?, revision=revision+1", (value,))
def show(body):
    print("\\033[2J\\033[H" + body, end="", flush=True)
codex = sys.argv[5] == "codex"
prompt = "──────────\\n" + ("› " if codex else "❯ ") + "\\n──────────\\033[2;3H"
show(prompt)
phase("idle")
for suffix in ("retro", "consume"):
    request = input()
    Path(sys.argv[1]+"."+suffix).write_text(request)
    entry = json.loads(sys.argv[3])
    entry.get("payload", entry.get("message"))["content"][0]["text"] = request
    with open(sys.argv[2], 'a') as stream:
        stream.write(json.dumps(entry)+'\\n')
line = input()
phase("working")
Path(sys.argv[1]+".image").write_text(line)
record = json.loads(sys.argv[3])
item = record.get("payload", record.get("message"))
item["content"][0]["text"] = line
with open(sys.argv[2], 'a') as stream:
    stream.write(json.dumps(record)+'\\n')
line = input()
Path(sys.argv[1]+".only").write_text(line)
while not Path(sys.argv[1]+".ready").exists():
    time.sleep(0.02)
item["content"][0]["text"] = line
with open(sys.argv[2], 'a') as stream:
    if codex:
        # Codex embeds a pasted image path when it is the whole prompt.
        import base64, shlex
        [path] = shlex.split(line)
        encoded = base64.b64encode(Path(path).read_bytes()).decode()
        item["content"] = [
            {"type":"input_text","text":'<image name=[Image #1] path="/tmp/codex-clipboard-test.png">'},
            {"type":"input_image","image_url":"data:image/png;base64," + encoded},
            {"type":"input_text","text":"</image>"},
            {"type":"input_text","text":"[Image #1]"},
        ]
    stream.write(json.dumps(record)+'\\n')
    item["content"] = [{"type":"input_text" if codex else "text", "text":"Literal reference: " + line}]
    stream.write(json.dumps(record)+'\\n')
import os,tty
tty.setcbreak(sys.stdin.fileno())
Path(sys.argv[1]+".stop").write_bytes(os.read(sys.stdin.fileno(), 16))
time.sleep(40)
""")
    command = [
        sys.executable,
        str(fake),
        str(root / "sent"),
        str(path),
        json.dumps(message("user", "Please verify recovery.")),
        json.dumps(message("assistant", "Received the follow-up.")),
        provider,
    ]
    (root / "provider-args.json").write_text(json.dumps(command[1:]))
    block = {
        "flavor": "com.superlogical.terminal.shell",
        "options": {"shell": "none", "command": command},
    }
    args = {"label": provider, "initial_windows": [{"layout": {"block": block}}]}
    created = json.loads(
        subprocess.check_output(
            [rex, "--server", str(socket), "api", "call", "session.create", "-"],
            input=json.dumps(args),
            text=True,
            env=env,
        )
    )
    with sqlite3.connect(hq / "attention.sqlite3") as db:
        db.execute(
            """INSERT INTO agent_sessions (id,provider,agent_id,cwd,session,block,title)
            VALUES(?,?,?,?,?,?,?)""",
            (
                task,
                provider,
                native,
                str(root),
                created["session_id"],
                created["initial_windows"][0]["block_ids"][0],
                "Check recovery",
            ),
        )
        db.execute(
            "INSERT INTO agent_activity VALUES(?, 'working', 'test', 2, ?)",
            (task, int(time.time())),
        )
        if provider == "codex":
            db.execute(
                """INSERT INTO questions(id,session,block,event_key,body,created,kind,agent)
                   VALUES ('acacacacacacacacacacacacacacacac',?,?,?, 'Choose the build contents', ?, 'question', ?)""",
                (created["session_id"], created["initial_windows"][0]["block_ids"][0],
                 f"codex-async:{native}:turn:fixture", int(time.time()), task),
            )
    endpoint = f"{url}/v1/agents/{task}/completions"
    try:
        urlopen(endpoint, timeout=5)
    except HTTPError as error:
        assert error.code == 404
    else:
        raise AssertionError("Unauthenticated catalog access")
    catalog=json.loads(subprocess.check_output([server,"workflow","list","{}"],env=env))
    if catalog["dynamic"]:
        route=dict(provider=provider,model="sample",effort="high")
        profile=dict(allowed=[provider],roles={"reviewer":route},calls=2,seconds=30,parallel=1)
        def configure(**options):
            return json.loads(subprocess.check_output(
                [server, "workflow", "configure", json.dumps(options)], env=env
            ))["config"]["revision"]
        revision = configure(name="Demo", profile=profile, default=True)
        alternate = dict(profile, calls=1, roles={"reviewer": dict(route, effort="low")})
        configure(name="Alternate", profile=alternate, revision=revision)
        owner_env=dict(env,REX_SESSION=created["session_id"],REX_BLOCK=created["initial_windows"][0]["block_ids"][0])
        source="ctx.artifact('scope',ctx.input.data); return 'Ready';"
        request=dict(program="adhoc",plan="Keep the supplied example as a named artifact and return a confirmation. No workers are needed.",target="input",input="Demo input",roles=["reviewer"],source=source)
        plan=json.loads(subprocess.check_output([server,"workflow","propose","-"],input=json.dumps(request),text=True,env=owner_env))
        assert plan["state"]=="awaiting approval"
        env["COLLIE_CHAT_WORKFLOW_PROOF"]=plan["proposal"]
    if managed:
        env["COLLIE_CHAT_MODELS_UNAVAILABLE"] = "1"
    env.update(
        COLLIE_SERVER_URL=url,
        COLLIE_SERVER_TOKEN_FILE=str(hq / "token"),
        COLLIE_CHAT_LIVE_PROOF=provider,
        COLLIE_CHAT_ACK_FILE=str(root / "sent.ready"),
    )
    subprocess.run(
        [app, "--proof", str(captures / provider)], env=env, check=True, timeout=45
    )
    if proposal:=env.get("COLLIE_CHAT_WORKFLOW_PROOF"):
        run=json.loads(subprocess.check_output([server,"workflow","proposal",json.dumps(dict(id=proposal))],env=owner_env))
        assert run["state"]=="complete" and run["owner"]==task and run["source"]==source
        assert run["profile"]=="Alternate" and run["calls"]==1 and not run["steps"]
        listed = json.loads(subprocess.check_output([server, "workflow", "list"], env=owner_env))
        assert listed["config"]["profiles"]["Alternate"]["calls"] == 2
        assert listed["config"]["default"] == "Demo" and len(listed["runs"]) == 1
    assert (root / "sent").read_text() == "Please verify recovery.", (
        "Wrong terminal input"
    )
    auth = {"Authorization": "Bearer " + (hq / "token").read_text().strip()}
    with urlopen(Request(endpoint, headers=auth), timeout=8) as response:
        catalog = json.load(response)
        assert [item["name"] for item in catalog if item["name"].startswith("fixture-")] == ["fixture-review"]
        assert all(set(item) == {"name", "description"} for item in catalog)
    window = f"{url}/v1/agents/{task}/context-window?model=claude-fixture"
    if provider == "claude" and not managed:
        with urlopen(Request(window, headers=auth), timeout=8) as response:
            assert json.load(response) == {"window": 640000}
    else:
        # Codex records its own limit, and a managed policy rules out asking.
        try:
            urlopen(Request(window, headers=auth), timeout=8)
        except HTTPError as error:
            assert error.code == (404 if provider == "codex" else 503)
        else:
            raise AssertionError("Unexpected context limit")
    assert (captures / provider / "original.png").read_bytes() == base64.b64decode(image)
    choices = hq / "model-choices" / f"{task}.json"
    if managed:
        assert not choices.exists() and not (root / "resumed.json").exists()
    else:
        # The proof picks the second model and the second listed effort.
        model = "gpt-fixture-terra" if provider == "codex" else "opus"
        assert json.loads(choices.read_text()) == {"model": model, "effort": "medium"}
        resumed = json.loads((root / "resumed.json").read_text())
        flags = (["-m", model, "-c", 'model_reasoning_effort="medium"'] if provider == "codex"
                 else ["--model", model, "--effort", "medium"])
        assert resumed[1] == native and any(resumed[i:i + 4] == flags for i in range(len(resumed))), resumed
    if provider == "claude":
        assert (root / "sent.stop").read_bytes() == b"\x1b", "Stop should send only Escape"
    assert (root / "sent.retro").read_text().endswith("`collie retro skill` on this host for /collie-retro decisions")
    assert (root / "sent.consume").read_text().endswith("`collie retro skill --consume` on this host for /collie-retro-consume --pending")
    prompt = shlex.split((root / "sent.image").read_text())
    assert prompt[:-2] == ["Inspect", "this", "image"]
    uploaded, logo = map(Path, prompt[-2:])
    assert logo.parent == hq / "clipboard-images"
    assert logo.read_bytes() == base64.b64decode(image)
    [only] = shlex.split((root / "sent.only").read_text())
    assert Path(only).parent == hq / "clipboard-images"
    assert Path(only).read_bytes() == (captures / provider / "history.png").read_bytes()
    assert uploaded.parent == hq / "clipboard-images"
    assert uploaded.read_bytes() == (captures / provider / "history.png").read_bytes()


if __name__ == "__main__":
    app, server, captures = (Path(s).resolve() for s in sys.argv[1:])
    for provider in ("codex", "claude"):
        with (
            tempfile.TemporaryDirectory(prefix="collie-chat-") as directory,
            ExitStack() as stack,
        ):
            # macOS temporary folders are symlinks (/var -> /private/var). The
            # provider probes compare their resolved working directory with HOME.
            run(app, server, captures, provider, Path(directory).resolve(), stack)
