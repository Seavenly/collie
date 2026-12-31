"""Run against a disposable server with real host counters and no user profile."""
import concurrent.futures
import contextlib
import gzip
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.request


@contextlib.contextmanager
def service(binary, root):
    hq = root / "hq"
    env = {
        "PATH": "/usr/bin:/bin",
        "HOME": str(root),
        "COLLIE_SERVER_STATE": str(hq),
        "XDG_CONFIG_HOME": str(root / "config"),
        "XDG_STATE_HOME": str(root / "state"),
        "REX_SERVER": str(root / "rex.sock"),
    }
    child = subprocess.Popen(
        [binary, "serve", "--port", "0"], cwd=root, env=env,
        stdout=subprocess.PIPE, text=True,
    )
    try:
        url = "http://" + child.stdout.readline().split()[-1] + "/v1/health"
        token = (hq / "token").read_text().strip()

        def get(query="", auth=True):
            headers = {"Accept-Encoding": "gzip"}
            if auth:
                headers["Authorization"] = "Bearer " + token
            req = urllib.request.Request(url + query, headers=headers)
            with urllib.request.urlopen(req, timeout=5) as response:
                assert response.headers["Cache-Control"] == "no-store"
                data = response.read()
                if response.headers.get("Content-Encoding") == "gzip":
                    data = gzip.decompress(data)
                return json.loads(data)

        for _ in range(50):
            try:
                get()
                break
            except urllib.error.HTTPError as error:
                if error.code != 503:
                    raise
                time.sleep(0.1)
        yield get
    finally:
        child.terminate()
        child.wait(timeout=10)


def check(binary, root):
    with service(binary, root) as get:
        for query, auth, expected in [
            ("", False, 404), ("?range=20", True, 400),
            ("?path=/", True, 400), ("?processes=all", True, 400),
        ]:
            try:
                get(query, auth)
            except urllib.error.HTTPError as error:
                assert error.code == expected
            else:
                raise AssertionError("unexpectedly accepted request")
        first = get()
        assert first["recording"] and not first["history"] and not first["processes"]
        initial = first["sample"]["at"]
        with concurrent.futures.ThreadPoolExecutor(5) as pool:
            ranges = [3600, 21600, 86400, 604800, 2592000]
            for result in pool.map(lambda n: get(f"?range={n}"), ranges):
                assert result["history"]["points"] and result["processes"] is None
        processes = get("?processes=1")["processes"]["rows"]
        assert len(processes) <= 5
        assert all(set(p) == {"name", "cpu", "mib"} for p in processes)
        time.sleep(5.5)
        second = get("?range=3600&processes=1")
        assert second["sample"]["at"] > initial
        assert 0 <= second["sample"]["values"][0] <= 1000
        assert len(second["history"]["points"]) >= 2
        assert (root / "hq/health.sqlite3").stat().st_mode & 0o077 == 0
    with service(binary, root) as get:
        restored = get("?range=3600")
        assert restored["history"]["points"][0][0] <= initial
        assert restored["processes"] is None
    print("PASS scoped health, authorization, sampling, five windows, concurrent reads and restart")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as folder:
        check(Path(sys.argv[1]).resolve(), Path(folder).resolve())
