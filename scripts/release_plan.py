"""Select independently published Collie components from committed changes."""
import json
from pathlib import PurePosixPath
import re
import subprocess
import tomllib

COMPONENTS = ("desktop", "server", "android")
CLIENTS = ("desktop", "android")
TAG = re.compile(r"(desktop|server|android)-v(\d+)\.(\d+)\.(\d+)(?:-preview\.(\d+))?")


def affected(path):
    """Classify shipped inputs. Unknown inputs conservatively affect every component."""
    file = PurePosixPath(path)
    if path.startswith(("skills/", "workflows/")):
        return ("server",)
    if (path.startswith(("docs/", "scripts/reference/", "server/tests/", "android/tests/", "src/bin/", "scripts/test-"))
            or file.suffix == ".md" or "tests" in file.parts or "proof" in file.parts
            or file.name in ("tests.rs", "proof.rs") or file.name.endswith("_tests.rs")
            or path in ("scripts/release-frames.json", "scripts/component-gallery.py",
                        "scripts/component-gallery.html", "scripts/release-visuals.py",
                        "scripts/cut_release.py", "scripts/release_plan.py", "scripts/release.sh",
                        "scripts/retry_release.py", "scripts/hosted_release.py", ".gitignore")):
        return ()
    if path.startswith("server/protocol/") or path in ("assets/release-public.pem", "scripts/client-update.py"):
        return COMPONENTS
    if path == "scripts/collie-command":
        return ("desktop", "server")
    if (path.startswith(("server/", "scripts/collie_state.py", "scripts/collie-server."))
            or path in ("scripts/install-server.py", "scripts/collie_service.py", "scripts/collie_rex.py",
                         "scripts/test-collie-rex.py", "scripts/package-server.sh")):
        return ("server",)
    if (path.startswith(("android/", "src/android_", "scripts/prepare-android-"))
            or file.name == "android.rs" or path in ("scripts/build-android.sh", "scripts/sign-android.py",
                "scripts/publish-android-update.py", "native/report_draft_channel.js", "examples/pr-overview.html")):
        return ("android",)
    if (file.name == "desktop.rs" or path in ("src/main.rs", "src/local_html/native.rs", "assets/Collie.icns",
            "scripts/package-desktop.py", "scripts/package-mac.sh", "scripts/run-with-rex.sh",
            "scripts/signing-identity-mac.sh") or path.startswith("native/") and file.suffix in (".m", ".h")):
        return ("desktop",)
    if (path.startswith(("src/", "assets/", "native/", "scripts/patches/"))
            or path in ("Cargo.toml", "Cargo.lock", "build.rs", "scripts/bootstrap.sh",
                        "scripts/prepare-rune-touch.sh")):
        return CLIENTS
    return COMPONENTS


def cargo_inputs(ref, path):
    # Desktop release bumps also touch the shared client manifest and lockfile.
    data = tomllib.loads(subprocess.check_output(["git", "show", f"{ref}:{path}"], text=True))
    if path == "Cargo.toml":
        data["package"].pop("version")
    else:
        for package in data["package"]:
            if package["name"] == "collie" and "source" not in package:
                package.pop("version")
    return data


def changes(component, base):
    # Include both sides of moves, including moves across platform boundaries.
    diff = subprocess.check_output(["git", "diff", "--no-renames", "--name-only", "-z", base, "HEAD", "--"])
    for raw in diff.split(b"\0"):
        path = raw.decode(errors="surrogateescape")
        if not path or component not in affected(path):
            continue
        if component == "android" and path in ("Cargo.toml", "Cargo.lock"):
            if cargo_inputs(base, path) == cargo_inputs("HEAD", path):
                continue
        yield path


def rank(tag):
    match = TAG.fullmatch(tag)
    major, minor, patch, preview = match.groups()[1:]
    return int(major), int(minor), int(patch), preview is None, int(preview or 0)


def select(repo, preview, read):
    # GitHub releases establish publication. A tag alone can still be building.
    rows = read("gh", "api", "--paginate", f"repos/{repo}/releases?per_page=100",
                "--jq", ".[] | select(.draft == false) | {tag_name, prerelease} | @json")
    published = [json.loads(row) for row in rows.splitlines()]
    merged = set(read("git", "tag", "--merged", "HEAD").splitlines())
    selected = []
    for name in COMPONENTS:
        releases = {r["tag_name"]: r["prerelease"] for r in published
                    if r["tag_name"].startswith(name + "-v") and TAG.fullmatch(r["tag_name"])}
        candidates = [tag for tag, pre in releases.items() if preview or not pre and "-preview." not in tag]
        if not candidates:
            raise ValueError(f"No published baseline for {name}. Select the component explicitly.")
        base = max(candidates, key=rank)
        if base not in merged:
            raise ValueError(f"{base} is missing from HEAD history. Sync main and fetch tags first.")
        newest = max(releases, key=rank)
        pending = [tag for tag in merged if tag.startswith(name + "-v") and TAG.fullmatch(tag)
                   and rank(tag) > rank(newest)]
        if pending:
            raise ValueError(f"{max(pending, key=rank)} is tagged but unpublished. Check its CI run before retrying.")
        paths = list(changes(name, base))
        if paths:
            selected.append(name)
            print(f"{name} since {base}: " + ", ".join(paths[:3]) +
                  (f" (+{len(paths)-3} more)" if len(paths) > 3 else ""))
        else:
            print(f"{name} unchanged since {base}")
    return selected
