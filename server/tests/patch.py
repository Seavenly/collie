"""A report patch link must point to exactly the same diff across an upgrade."""
from pathlib import Path
import shutil
import subprocess
import sys
from urllib.parse import parse_qs

root = Path.home()
checkout = root / "source + café"
checkout.mkdir()
folder = checkout / "src"
folder.mkdir()
legacy = Path(__file__).resolve().parents[2] / "scripts/reference/host.py"
server = Path(sys.argv[1]).resolve()
(root / "git").symlink_to(shutil.which("git"))


def git(*args):
    return subprocess.check_output(["git", "-c", "user.name=Test", "-c", "user.email=test@example.invalid",
                                    *args], cwd=checkout, text=True).strip()


def check(*args, valid=True):
    for program in ([sys.executable, legacy], [server]):
        result = subprocess.run([*program, "report-patch-link", *args], text=True, capture_output=True,
                                cwd=folder, env=dict(PATH=str(root), HOME=str(root), PYTHONDONTWRITEBYTECODE="1",
                                                     COLLIE_SERVER_STATE=str(root / "unused")), timeout=8)
        if valid:
            assert result.returncode == 0 and result.stdout.startswith("#collie-review?"), result
            if len(program) == 2:
                expected = result.stdout
            else:
                assert result.stdout == expected, (expected, result.stdout)
        else:
            assert result.returncode and not result.stdout and "Could not start" not in result.stderr, result
    return result.stdout.strip()


git("init", "-q", "-b", "main")
git("commit", "--allow-empty", "-qm", "base")
base = git("rev-parse", "HEAD")
git("checkout", "-qb", "topic")
git("commit", "--allow-empty", "-qm", "work")
head = git("rev-parse", "HEAD")
git("checkout", "-q", "main")
git("commit", "--allow-empty", "-qm", "other changes")
git("checkout", "-q", "topic")
pr = "https://github.com/Team/App/pull/7?test#files"
name = "src/é & ~.rs"
lines = ["--line", "7", "--side", "old", "--line-text", "x + y", "--also-file", "lib",
         "--also-hunk", name, "3", "new", "", "--also-hunk", "src/main", "1", "old", 'a"b\té']
check(pr, name, *lines, "--html")
check("owner/repo#1", name)
for scope in ("staged", "unstaged", "untracked"):
    check("--worktree", scope, name)
fixed = ["--worktree", "committed", name, "--base", "refs/heads/main"]
fragment = check(*fixed, *lines)
query = parse_qs(fragment.split("?")[1])
assert query["base"] == [base] and query["head"] == [head] and query["root"] == [str(checkout)]
for args in (fixed[:-1] + ["main"], fixed[:-1] + ["refs/heads/missing"], [pr, "../file"],
             [pr, name, "--line", "7", "--also-hunk", name, "7", "new", "duplicate"],
             [pr, name, "--also-file", name], [pr, name, "--line", "1", "--line-text", "é" * 161],
             [pr, name, "--line", "0"], [pr, name, "--line-text", "missing line"],
             ["--worktree", "untracked", name, "--line", "1", "--side", "old"],
             ["team/app#2147483648", name], [pr, name, "--also-file", "é" * 500, "--also-file", "é" * 499]):
    check(*args, valid=False)
assert not (root / "unused").exists()
