"""Compare the project picker against the previous index and verify refresh."""
from http.client import HTTPConnection
import json
from pathlib import Path
import sys
import time

sys.path.insert(0, "../scripts/reference")
import hq_repos

home = Path.home()
token = (home / "token").read_text().strip()
projects = home / "dev"


def request(path="", data=None, status=200, authorized=True):
    connection = HTTPConnection(sys.argv[1], timeout=5)
    try:
        headers = {"Authorization": "Bearer " + token} if authorized else {}
        connection.request("GET" if data is None else "POST", "/v1/repos" + path,
                           None if data is None else json.dumps(data), headers)
        response = connection.getresponse()
        body = response.read()
        assert response.status == status, (response.status, body)
        if status != 404:
            return json.loads(body)
    finally:
        connection.close()


def settled():
    for _ in range(100):
        result = request()
        if not result["scanning"]:
            expected = hq_repos.Repositories()
            expected.refresh()
            assert result == expected.current(), result
            return result
        time.sleep(.02)
    raise AssertionError("Project scan stalled")


for path in ("notes", ".dotfiles", "dev/target/buildme/.git", "dev/one/Two/three/four/.git",
             "dev/.ignored/.git", "dev/Alpha/.git", "dev/Alpha/nested/.git",
             "dev/one/Two/Äpp/.git", "external/proj/.git"):
    (home / path).mkdir(parents=True)
(projects / "link").symlink_to(home / "external")
(projects / "work tree").mkdir()
(projects / "work tree/.git").touch()
request(status=404, authorized=False)
assert request()["scanning"]
old = settled()
assert len(old["paths"]) == 5
(projects / "beta/.git").mkdir(parents=True)
assert request() == old
assert request("?refresh=1") == dict(old, scanning=True)
assert str(projects / "beta") in settled()["paths"]
verify = "/verify-folder"
request(verify, {}, 404, False)
for cwd in (None, "./relative", str(home / "token"), str(home / "absent"), "/a\0", "/" * 4097):
    assert request(verify, {"cwd": cwd}, 409)["message"]
assert request(verify, {"cwd": str(projects / "work tree")}) == {}
