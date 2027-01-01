#!/usr/bin/env python3
"""Check that a `claude` typed in a Rex terminal starts with the same hooks as a session opened in Collie,
through the shell function the dotfiles install, `collie claude`, and a stand-in Claude that
runs the SessionStart hook it was given, as Claude Code does, against disposable server state.
Subcommands, print runs and terminals outside Rex run as typed. Native typed commands use the terminal's
PATH. The historical Python fixture uses the mise shim."""
import json
import os
from pathlib import Path
import runpy
import sqlite3
import subprocess
import tempfile
from uuid import uuid4

SCRIPTS = Path(__file__).resolve().parent
DOTFILES = Path(os.environ.get("COLLIE_TEST_DOTFILES", Path.home() / ".dotfiles"))
ALIASES = (DOTFILES / "config/zsh/aliases.zsh").resolve(strict=True)

# Records how it was started, then runs its SessionStart hooks as Claude Code would.
FAKE_CLAUDE = r'''#!/usr/bin/env python3
import json, os, subprocess, sys
args = sys.argv[1:]
with open(os.environ["FAKE_CLAUDE_LOG"], "a") as log:
    log.write(json.dumps({"args": args, "launch": os.environ.get("COLLIE_SERVER_LAUNCH"),
                          "program": sys.argv[0],
                          "title": os.environ.get("COLLIE_SERVER_TITLE"),
                          "umask": os.umask(0o022)}) + "\n")
if "--settings" in args:
    settings = json.loads(args[args.index("--settings") + 1])
    payload = {"hook_event_name": "SessionStart", "source": "startup",
               "session_id": os.environ["FAKE_CLAUDE_SESSION"], "cwd": os.getcwd()}
    for group in settings.get("hooks", {}).get("SessionStart", []):
        for hook in group["hooks"]:
            subprocess.run(["/bin/sh", "-c", hook["command"]], input=json.dumps(payload), text=True,
                           check=True, stdout=subprocess.DEVNULL)
'''


def main():
    with tempfile.TemporaryDirectory() as directory:
        root = Path(directory)
        bin_dir, state, work = root / "bin", root / "state", root / "work"
        shims, standalone = root / "data/mise/shims", root / ".local/bin"
        for folder in (bin_dir, state, work, shims, standalone):
            folder.mkdir(parents=True)
        # The same stand-in in every place: the log says which one ran.
        for place in (shims, bin_dir, standalone):
            (place / "claude").write_text(FAKE_CLAUDE)
            (place / "claude").chmod(0o755)
        native = os.environ.get("COLLIE_TEST_SERVER")
        (bin_dir / "collie").symlink_to(Path(native).resolve() if native else SCRIPTS / "reference/host.py")
        log = root / "claude.log"
        conversation = str(uuid4())
        # This may itself run in a tracked terminal, whose variables a pass-through would keep.
        base = {key: value for key, value in os.environ.items() if not key.startswith(("COLLIE_SERVER_", "COLLIE_HQ_"))}
        base.pop("MISE_DATA_DIR", None)
        env = dict(base, HOME=str(root), XDG_CONFIG_HOME=str(root), XDG_STATE_HOME=str(root),
                   XDG_DATA_HOME=str(root / "data"),
                   COLLIE_SERVER_STATE=str(state), PATH=f"{bin_dir}:{os.environ['PATH']}",
                   REX_SESSION=f"session:{uuid4()}", REX_BLOCK=f"block:{uuid4()}",
                   COLLIE_SERVER_TITLE="Another task", FAKE_CLAUDE_LOG=str(log),
                   FAKE_CLAUDE_SESSION=conversation)

        def typed(*arguments, **changes):
            """Runs `claude ARGUMENTS` as typed at an interactive zsh prompt."""
            run_env = {key: value for key, value in {**env, **changes}.items() if value is not None}
            subprocess.run(["zsh", "-f", "-c", 'umask 022; source "$1" && shift && claude "$@"',
                            "collie-test", str(ALIASES), *arguments], env=run_env,
                           cwd=work, check=True, timeout=30)
            return json.loads(log.read_text().splitlines()[-1])

        if native:
            os.environ["COLLIE_PRIVATE_NATIVE_EXE"] = str(Path(native).resolve())
        host = runpy.run_path(str(SCRIPTS / "reference/host.py"), run_name="hq_host")
        os.environ["COLLIE_SERVER_STATE"] = str(state)
        stamp = host["launch_stamp"]("claude")

        started = typed("--resume", "picked")
        assert started["args"][0] == "--settings", started["args"]
        assert started["args"][2:] == ["--resume", "picked"], started["args"]
        assert started["launch"] == stamp and started["title"] is None, started
        assert started["umask"] == 0o022, "Claude keeps the terminal's umask, not the server's"
        expected_program = (bin_dir if native else shims) / "claude"
        assert started["program"] == str(expected_program), started["program"]
        with sqlite3.connect(state / "attention.sqlite3") as db:
            row = db.execute("SELECT title, launch_stamp, archived_at FROM agent_sessions WHERE agent_id = ?",
                             (conversation,)).fetchone()
        assert row is not None, "Collie should track the session typed in the terminal"
        assert row == (f"Claude · {work.name}", stamp, None), row
        print("PASS claude typed in a Rex terminal starts with Collie's hooks and launch stamp")

        for arguments in (["mcp", "list"], ["-p", "hello"], ["--print=json"], ["--version"],
                          ["--bg"], ["--help"], ["--", "--version"], ["--settings", "{}"]):
            ran = typed(*arguments)
            if native and arguments[0] == "--":
                # The native parser treats text after the option terminator as a prompt.
                assert ran["args"][2:] == arguments and ran["launch"] == stamp
            else:
                assert ran["args"] == arguments and ran["launch"] is None, (arguments, ran)
        assert typed("hello", REX_BLOCK=None)["args"] == ["hello"]
        print("PASS subcommands, print and background runs, own settings, and non-Rex terminals run as typed")


if __name__ == "__main__":
    main()
