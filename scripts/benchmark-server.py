"""Compare loopback attention reads on one disposable SQLite workspace."""
import argparse
from contextlib import contextmanager
from http.client import HTTPConnection
import json
import math
import os
from pathlib import Path
import sqlite3
from statistics import median
import subprocess
import sys
from tempfile import TemporaryDirectory
from time import perf_counter

HOST = str(Path(__file__).parent.joinpath("reference", "host.py").resolve())


@contextmanager
def serve(root, binary):
    env = {"HOME": str(root), "COLLIE_SERVER_STATE": str(root), "PATH": os.defpath, "PYTHONDONTWRITEBYTECODE": "1"}
    command = [str(binary), "serve"] if binary else [sys.executable, HOST, "serve"]
    with subprocess.Popen(command + ["--port", "0"], env=env, stdout=subprocess.PIPE, text=True) as server:
        try:
            line = server.stdout.readline()
            address = line.strip().split()[-1]
            token = (root / "token").read_text().strip()
            yield address, {"Authorization": "Bearer " + token}
        finally:
            server.terminate()
            try:
                server.wait(timeout=5)
            except subprocess.TimeoutExpired:
                server.kill()


def get(endpoint, path, tag=None):
    address, headers = endpoint
    connection = HTTPConnection(address, timeout=10)
    try:
        headers = headers.copy()
        if tag:
            headers["If-None-Match"] = tag
        connection.request("GET", path, headers=headers)
        response = connection.getresponse()
        body = response.read()
        assert response.status == (304 if tag else 200), response.status
        return response.headers["ETag"], body
    finally:
        connection.close()


def measure(endpoint, name, path, trials):
    tag, body = get(endpoint, path)
    model = json.loads(body)
    for mode, validator in (("full", None), ("unchanged", tag)):
        samples = []
        for _ in range(trials):
            start = perf_counter()
            get(endpoint, path, validator)
            samples.append(1000 * (perf_counter() - start))
        p95 = sorted(samples)[math.ceil(.95 * len(samples)) - 1]
        print(f"{name:14} {mode:10} median {median(samples):5.2f} ms   p95 {p95:5.2f} ms   body {0 if validator else len(body)}")
    return model


def run(root, args):
    with serve(root, None):
        pass
    with sqlite3.connect(root / "attention.sqlite3") as db:
        db.executemany("""INSERT INTO agent_sessions
            (id, provider, agent_id, session, block, cwd, title, checkout_root, archived_at)
            VALUES (?, 'codex', ?, ?, 'b', '/', ?, '/', ?)""",
                       ((f"{i:032x}", str(i), str(i), f"Task {i}", None if i < 30 else 1)
                        for i in range(1535)))
    previous = None
    for binary in (None, args.server):
        print("Collie Server" if binary else "Python reference")
        with serve(root, binary) as endpoint:
            live = measure(endpoint, "live", "/v1/attention?scope=live", args.trials)
            archive = measure(endpoint, "archive", "/v1/archive?format=pages-v1&version=" + live["archive_version"],
                              args.trials)
            if previous is not None:
                assert previous == (live, archive), "Responses differ"
            previous = live, archive


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("server", type=Path)
    parser.add_argument("--trials", type=int, default=50)
    args = parser.parse_args()
    with TemporaryDirectory() as directory:
        run(Path(directory), args)
