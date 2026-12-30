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
    """Mirror collie-server's managed Claude Code policy check for this host."""
    names = ("managed-settings.json", "managed-settings.d", "managed-mcp.json")
    folders = ("/etc/claude-code", "/Library/Application Support/ClaudeCode")
    plists = [Path("/Library/Managed Preferences/com.anthropic.claudecode.plist")]
    if user := os.environ.get("USER"):
        plists.append(Path("/Library/Managed Preferences") / user / "com.anthropic.claudecode.plist")
    return any(Path(f, n).exists() for f in folders for n in names) or any(p.exists() for p in plists)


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
    probe.write_text("""#!/usr/bin/python3
import json, sys
from pathlib import Path
root = Path.cwd()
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
else:
    assert json.loads(sys.argv[sys.argv.index("--settings")+1])["disableAllHooks"] is True
    assert "--strict-mcp-config" in sys.argv and "--no-session-persistence" in sys.argv
    assert first["request"]["subtype"] == "initialize" and not sys.stdin.read()
    print(json.dumps({"type": "control_response", "response": {"request_id": first["request_id"],
          "response": {"commands": [command]}}}))
""")
    probe.chmod(0o700)
    if provider == "claude" and claude_managed():
        # Collie never runs Claude Code to list commands under a managed
        # policy, since per-run settings cannot override managed hooks.
        # Check the passive discovery it uses instead.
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
        "COLLIE_HQ_STATE": str(hq),
        "XDG_CONFIG_HOME": str(root / "config"),
        "XDG_STATE_HOME": str(root / "state"),
        "COLLIE_SOCKET": str(socket),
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
assert input() == "/model"
fd = sys.stdin.fileno()
saved = termios.tcgetattr(fd)
tty.setcbreak(fd)
def expect(keys):
    for byte in keys:
        assert os.read(fd, 1) == bytes([byte])
def models(second, level="Low", later=False):
    marker = "›" if codex else "❯"
    prefix = [" ", " "]
    prefix[second] = marker
    if codex and later:
        show(f"  Select Model and Effort\\n↑\\n{prefix[0]} 9. GPT-5.6 Terra\\n{prefix[1]}     GPT-5.6 Luna\\n  enter select · esc back")
    elif codex:
        show(f"  Select Model and Effort\\n{prefix[0]} 1. GPT-6.1 Terra (current)\\n{prefix[1]} 2. GPT-6.1 Sol\\n↓\\n  enter select · esc back")
    else:
        show(f"  Select model\\n  {prefix[0]} 1. Default ✔  Use the default model (currently Opus 5.5)\\n  {prefix[1]} 2. Opus  Opus 5.6 · Complex tasks\\n    3. Opus  Opus 5.5 · Everyday tasks\\n    4. Sonnet  Sonnet 5.5 · Routine tasks\\n    5. Haiku  Haiku 5.5 · Quick tasks\\n  ◐ {level} effort ←/→ to adjust\\n  Enter to set as default · s to use this session only · Esc to cancel")
models(False)
if codex:
    expect(b"\\n")
    show("  Select Reasoning Level for GPT-6.1 Terra\\n› 1. Medium\\n  2. High\\n  enter default · s session · esc back")
    expect(b"\\033")
    models(False)
    expect(b"\\033[6~")
    models(False, later=True)
    expect(b"\\n")
    show("  Select Reasoning Level for GPT-5.6 Terra\\n› 1. Low\\n  2. High\\n  enter default · s session · esc back")
    expect(b"\\033")
    models(False, later=True)
expect(b"\\033[B")
models(True, later=codex)
if codex:
    expect(b"\\n")
    show("  Select Reasoning Level for GPT-5.6 Luna\\n  1. Low\\n› 2. Medium (default)\\n  3. High\\n  4. Extra high\\n  enter default · s session · esc back")
    expect(b"\\033[B")
    show("  Select Reasoning Level for GPT-5.6 Luna\\n  1. Low\\n  2. Medium (default)\\n› 3. High\\n  4. Extra high\\n  enter default · s session · esc back")
else:
    expect(b"\\033[C")
    models(True, "Medium")
    expect(b"\\033[C")
    models(True, "High")
expect(b"s")
termios.tcsetattr(fd, termios.TCSANOW, saved)
show(prompt)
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
    stream.write(json.dumps(record)+'\\n')
    item["content"][0]["text"] = "Literal reference: " + line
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
    env.update(
        COLLIE_HQ_URL=url,
        COLLIE_HQ_TOKEN_FILE=str(hq / "token"),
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
    assert (captures / provider / "original.png").read_bytes() == base64.b64decode(image)
    if provider == "claude":
        assert (root / "sent.stop").read_bytes() == b"\x1b", "Stop should send only Escape"
    assert (root / "sent.retro").read_text().endswith("`collie-hq retro skill` on this host for /collie-retro decisions")
    assert (root / "sent.consume").read_text().endswith("`collie-hq retro skill --consume` on this host for /collie-retro-consume --pending")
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
