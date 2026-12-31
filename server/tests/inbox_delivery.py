"""Exercise submit -> worker -> terminal with busy providers and disposable state."""
import json
import os
from pathlib import Path
import sqlite3
import subprocess
import sys
import tempfile
import time
from urllib.request import Request, urlopen
from uuid import uuid4

binary = Path(sys.argv[1]).resolve()
with tempfile.TemporaryDirectory() as folder:
    home = Path(folder).resolve()
    session = f"session:{uuid4()}"
    thread = str(uuid4())
    env = dict(HOME=str(home), PATH=f"{home}:/usr/bin:/bin", COLLIE_SERVER_STATE=str(home),
               TEST_THREAD=thread, REX_SESSION=session)
    rex = home / "rex"
    rex.write_text(f"#!{sys.executable}\n" + r'''
import json, os, sys
from pathlib import Path
root = Path.home()
method = sys.argv[-2].split(".")[-1]
request = json.load(sys.stdin)
if method == "process":
    print(json.dumps({"foreground":{"pid":os.getppid()}}))
elif method == "format":
    print(json.dumps({"content":(root/"screen").read_text()}))
elif method == "write":
    text = request["args"]["data"]
    with (root/"sent").open("a") as out:
        print(json.dumps([request["block_id"],text]),file=out)
    print(json.dumps({"bytes_written":len(text.encode())}))
else:
    print("{}")
''')
    rex.chmod(0o700)
    claude = home / "claude"
    claude.write_text(f"#!{sys.executable}\n" + '''
import json, os
print(json.dumps([dict(sessionId=os.environ["TEST_THREAD"], kind="interactive", status="busy", pid=os.getppid())]))
''')
    claude.chmod(0o700)
    sent = home / "sent"
    sent.touch()
    server = subprocess.Popen([binary, "serve", "--port", "0"], env=env, cwd=home,
                              text=True, stdout=subprocess.PIPE)
    try:
        address = server.stdout.readline().strip().split()[-1]
        token = (home / "token").read_text().strip()
        db = sqlite3.connect(home / "attention.sqlite3", isolation_level=None)

        def wait_for(field, expected):
            deadline = time.monotonic() + 6
            while time.monotonic() < deadline:
                value = db.execute("SELECT value FROM question_details WHERE question=?", (q,)).fetchone()[0]
                decision = json.loads(value)["decision"]
                if decision.get(field) == expected:
                    return
                time.sleep(.02)
            raise AssertionError(decision)

        for provider, mark in (("codex", "›"), ("claude", "❯")):
            block = f"block:{uuid4()}"
            agent = uuid4().hex
            db.execute("INSERT INTO agent_sessions(id,provider,agent_id,session,block,cwd,title) VALUES(?,?,?,?,?,?,?)",
                       (agent, provider, thread, session, block, folder, "test"))
            db.execute("INSERT INTO agent_activity VALUES(?, 'working','turn',1,1)", (agent,))
            for held in (False, True):
                q = uuid4().hex
                db.execute("INSERT INTO questions(id,session,block,event_key,body,created,agent) VALUES(?,?,?,?,?,1,?)",
                           (q,session,block,q,"Test?",agent))
                db.execute("INSERT INTO question_details VALUES(?,?)",
                           (q,json.dumps(dict(decision=dict(state="open",revision=1,messages=[],blocking=False)))))
                screen = home / "screen"
                clear = f"Working (esc to interrupt)\n{mark} \n─────\n1 background terminal"
                screen.write_text(f"{mark} user draft\n─────" if held else clear)
                before = sent.read_text()
                start = time.monotonic()
                request = Request(f"http://{address}/v1/questions/{q}/respond",
                                  data=json.dumps(dict(agent=agent,revision=1,action="ask" if held else "send",
                                                       text="private answer")).encode(),
                                  headers={"Authorization":"Bearer "+token,"Content-Type":"application/json"})
                with urlopen(request, timeout=5) as response:
                    assert response.status == 200
                if held:
                    wait_for("delivery_wait","prompt")
                    assert sent.read_text() == before
                    screen.write_text(clear)
                wait_for("delivery","notified")
                wait_for("delivery_wait", None)
                elapsed = time.monotonic()-start
                [line] = sent.read_text()[len(before):].splitlines()
                target, notice = json.loads(line)
                assert target == block and "private answer" not in notice
                assert ("/decision/" if held else "/inbox/") in notice
                print(f"PASS {provider} {'draft retry' if held else 'working'} {elapsed:.2f}s")
    finally:
        server.terminate()
        server.wait(timeout=5)
