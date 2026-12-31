"""Cut independently versioned Collie releases from a clean main branch."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import runpy
import shutil
import subprocess
import sys
import tarfile
import tempfile
import tomllib
from xml.etree import ElementTree

import release_plan

REPO = "Seavenly/collie"
CARGO = {"desktop": Path("Cargo.toml"), "server": Path("server/Cargo.toml")}
ANDROID = Path("android/AndroidManifest.xml")
TARGETS = {"ubuntu-24.04": "x86_64-unknown-linux-gnu", "ubuntu-24.04-arm": "aarch64-unknown-linux-gnu",
           "macos-26": "aarch64-apple-darwin"}


def run(*args):
    subprocess.run(args, check=True)


def read(*args):
    return subprocess.check_output(args, text=True).strip()


def version(component, *, committed=False):
    path = ANDROID if component == "android" else CARGO[component]
    text = read("git", "show", f"HEAD:{path}") if committed else path.read_text()
    if component == "android":
        return ElementTree.fromstring(text).attrib["{http://schemas.android.com/apk/res/android}versionName"]
    return tomllib.loads(text)["package"]["version"]


def bump(current, part):
    major, minor, patch = map(int, current.split("."))
    return {"major": f"{major+1}.0.0", "minor": f"{major}.{minor+1}.0",
            "patch": f"{major}.{minor}.{patch+1}"}[part]


def change_versions(versions):
    # Let Cargo regenerate lockfiles, but reject any collateral dependency changes.
    files = []
    for name in versions:
        if name == "android":
            files.append(ANDROID)
        else:
            files.extend([CARGO[name], CARGO[name].with_suffix(".lock")])
    before = {path: path.read_bytes() for path in files}
    try:
        for name, new in versions.items():
            old = version(name)
            if name == "android":
                data, count = re.subn(r'android:versionCode="([0-9]+)"',
                                      lambda m: f'android:versionCode="{int(m[1])+1}"', ANDROID.read_text())
                if count != 1:
                    raise ValueError("Expected a single Android version code")
                ANDROID.write_text(data.replace(f'android:versionName="{old}"', f'android:versionName="{new}"'))
            else:
                manifest = CARGO[name]
                lock = manifest.with_suffix(".lock")
                package = tomllib.loads(manifest.read_text())["package"]["name"]
                manifest.write_text(manifest.read_text().replace(f'version = "{old}"', f'version = "{new}"', 1))
                run("cargo", "tree", "--depth", "0", "--manifest-path", manifest)
                prefix = f'name = "{package}"\nversion = '
                expected = before[lock].decode().replace(prefix + f'"{old}"', prefix + f'"{new}"')
                if lock.read_text() != expected or expected == before[lock].decode():
                    raise ValueError(f"Unexpected dependency changes in {lock}")
            if version(name) != new:
                raise ValueError(f"Failed to update {name} version")
    except BaseException:
        for path, data in before.items():
            path.write_bytes(data)
        raise
    return files


def digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def packages(folder, name, commit):
    assets = []
    for runner, target in TARGETS.items():
        stem = f"collie-{name}-{commit[:12]}-{target}"
        path = folder / runner / (stem + ".tar.gz")
        if (path.parent / "SHA256SUMS").read_text().strip() != f"{digest(path)}  {path.name}":
            raise ValueError(f"Checksum mismatch for {runner}")
        with tarfile.open(path, "r:gz") as bundle:
            if bundle.extractfile(stem + "/REVISION").read().decode().strip() != commit:
                raise ValueError(f"Wrong revision for {runner}")
            binary = bundle.getmember(stem + ("/collie-desktop" if name == "desktop" else "/collie-server"))
            if not binary.isfile() or not binary.mode & 0o111 or not binary.size:
                raise ValueError(f"Missing executable for {runner}")
        assets.append(path)
    return assets


def dispatch(name, tag, commit):
    output = read("gh", "workflow", "run", "release.yml", "-R", REPO, "--ref", "main",
                  "-f", f"component={name}", "-f", f"tag={tag}", "-f", f"revision={commit}")
    print(output, flush=True)


def local_native(name, commit, folder):
    target = re.search(r"^host: (.+)$", read("rustc", "-vV"), re.M)[1]
    if target not in TARGETS.values():
        raise ValueError(f"Unsupported release target: {target}")
    if name == "server":
        run("cargo", "test", "--locked", "--manifest-path", "server/Cargo.toml", "--workspace")
        run("scripts/package-server.sh", folder)
    else:
        run(sys.executable, "scripts/package-desktop.py")
        binary = Path(os.environ.get("CARGO_TARGET_DIR", "target")) / "release/collie-desktop"
        run("env", "COLLIE_DEMO=1", binary, "--proof", folder / "proof")
        shutil.copy(Path("dist") / f"collie-desktop-{commit[:12]}-{target}.tar.gz", folder)
    return [folder / f"collie-{name}-{commit[:12]}-{target}.tar.gz"]


def android_apk(folder):
    return folder / f"collie-android-{version('android')}-arm64-v8a.apk"


def android_version_code():
    return int(ElementTree.parse(ANDROID).getroot().attrib[
        "{http://schemas.android.com/apk/res/android}versionCode"])


def verify_android(apk, tools, pin, *, visuals=False):
    publisher = runpy.run_path("scripts/publish-android-update.py")
    code, label, sha = publisher["signed_build"](apk, tools, pin, app=True)
    if (label, code) != (version("android"), android_version_code()):
        raise ValueError("APK does not match the release manifest")
    if visuals:
        publisher["verify_visuals"](label)
        if digest(apk) != sha:
            raise ValueError("APK changed during verification")
    return code, label, sha


def android(folder, preview, resume=False):
    tools = Path(os.environ.get("ANDROID_HOME") or os.environ["ANDROID_SDK_ROOT"]) / "build-tools/35.0.0"
    pin = (Path.home() / ".config/collie/android-signing.sha256").read_text().strip()
    run(sys.executable, "scripts/test-android-feed.py")
    run("scripts/test-android-update.sh")
    apk = android_apk(folder)
    subprocess.run(["scripts/build-android.sh", "--release"], check=True,
                   env=dict(os.environ, COLLIE_ANDROID_OUTPUT_DIR=str(folder)))
    (folder / "io.github.seavenly.collie-arm64-v8a.apk").rename(apk)
    verify_android(apk, tools, pin, visuals=True)
    return [apk]


def sign_catalog(tag, commit, assets, folder):
    manifest = folder / "manifest.json"
    signature = folder / "manifest.sig"
    data = dict(schema=1, tag=tag, commit=commit, assets=[
        dict(name=p.name, bytes=p.stat().st_size, sha256=digest(p)) for p in assets])
    if tag.startswith("android-"):
        data["versionCode"] = android_version_code()
    manifest.write_text(json.dumps(data, sort_keys=True, separators=(",", ":")) + "\n")
    key = Path.home() / ".config/collie/release-ed25519.pem"
    if not key.is_file() or key.stat().st_mode & 0o077:
        raise ValueError("Expected an owner-only release signing key")
    run("openssl", "pkeyutl", "-sign", "-rawin", "-inkey", key, "-in", manifest, "-out", signature)
    run("openssl", "pkeyutl", "-verify", "-rawin", "-pubin", "-inkey", "assets/release-public.pem",
        "-in", manifest, "-sigfile", signature)
    return [manifest, signature]


def publish(name, tag, commit, assets, folder):
    if read("git", "ls-remote", "origin", f"refs/tags/{tag}").split() != [commit, f"refs/tags/{tag}"]:
        raise ValueError("Remote release tag changed")
    if name == "android":
        apk, = assets
        compact = folder / (apk.name + ".gz")
        writer = runpy.run_path(str(Path(__file__).with_name("publish-android-update.py")))["write_compressed"]
        with compact.open("wb") as output:
            writer(apk, output)
        if compact.stat().st_size < apk.stat().st_size:
            assets = [apk, compact]
    metadata = sign_catalog(tag, commit, assets, folder)
    sums = folder / "SHA256SUMS"
    sums.write_text("".join(f"{digest(p)}  {p.name}\n" for p in assets))
    flags = ["--prerelease", "--latest=false"] if "-preview." in tag else []
    previous = read("git", "tag", "--merged", f"{commit}^", "--sort=-version:refname", "--list",
                    f"{name}-v*").splitlines()
    base = previous[0] if previous else None
    changes = read("git", "log", "--no-merges", "-40", "--format=- %s (%h)",
                   f"{base}..{commit}^" if base else f"{commit}^")
    notes = folder / "notes.md"
    comparison = f"[Full comparison](https://github.com/{REPO}/compare/{base}...{tag})" if base else ""
    notes.write_text(f"Built from {commit}. [Installation and rollback](https://github.com/{REPO}/blob/{commit}/docs/releases.md)\n\n{changes}\n\n{comparison}\n")
    run("gh", "release", "create", tag, "-R", REPO, "--verify-tag", "--title",
        f"Collie {name.title()} {tag.split('-v')[1]}", "--notes-file", notes, *flags, *assets, *metadata, sums)


def check_checkout():
    if read("git", "branch", "--show-current") != "main" or read("git", "status", "--porcelain"):
        raise ValueError("Start on a clean main branch")
    origin = read("git", "remote", "get-url", "--push", "origin").removesuffix(".git")
    if origin not in (f"https://github.com/{REPO}", f"git@github.com:{REPO}", f"ssh://git@github.com/{REPO}"):
        raise ValueError(f"Expected origin to push to {REPO}")
    if read("gh", "repo", "view", REPO, "--json", "nameWithOwner", "--jq",
            '.nameWithOwner') != REPO:
        raise ValueError(f"Expected origin {REPO}")
    run("git", "fetch", "origin", "main", "--tags")
    if read("git", "rev-parse", "HEAD") != read("git", "rev-parse", "origin/main"):
        raise ValueError("Sync main with origin before cutting a release")


def release(args):
    if not args.dry_run:
        check_checkout()
    auto = args.component == "auto"
    if auto and args.resume:
        here = read("git", "tag", "--points-at", "HEAD").splitlines()
        names = [name for name in release_plan.COMPONENTS if any(
            tag.startswith(name + "-v") and release_plan.TAG.fullmatch(tag)
            and ("-preview." in tag) == args.preview for tag in here)]
        if not names:
            raise ValueError("No release tags at HEAD for the selected channel")
    elif auto:
        names = release_plan.select(REPO, args.preview, read)
        if not names:
            print("No release needed.")
            return
    else:
        names = release_plan.COMPONENTS if args.component == "all" else [args.component]
    versions = {name: version(name, committed=auto and args.dry_run) for name in names}
    if not args.resume:
        versions = {name: bump(v, args.part) for name, v in versions.items()}
    tags = {name: f"{name}-v{v}" + ("-preview.1" if args.preview else "") for name, v in versions.items()}
    print("Local" if args.local else "CI", "Planned" if args.dry_run else "Resume" if args.resume else "Cut", ", ".join(tags.values()), flush=True)
    if args.dry_run:
        return
    if args.resume:
        here = read("git", "tag", "--points-at", "HEAD").splitlines()
        if not all(tag in here for tag in tags.values()):
            raise ValueError("Resume from the tagged release commit with the original component and channel")
        published = read("gh", "release", "list", "-R", REPO, "--exclude-drafts", "--limit", "100",
                         "--json", "tagName", "--jq", ".[].tagName").splitlines()
        tags = {name: tag for name, tag in tags.items() if tag not in published}
        if not tags:
            print("Already published.")
            return
    elif any(read("git", "tag", "--list", tag) for tag in tags.values()):
        raise ValueError("Release tag already exists")
    if args.local and "android" in tags:
        if not (os.environ.get("ANDROID_HOME") or os.environ.get("ANDROID_SDK_ROOT")):
            raise ValueError("Set ANDROID_HOME on the trusted Android signing host")
        if not os.environ.get("COLLIE_FIREBASE_CONFIG"):
            raise ValueError("Set COLLIE_FIREBASE_CONFIG to retain Android push support")
    run(sys.executable, "scripts/test-release.py")
    run(sys.executable, "scripts/test-cut-release.py")
    if not args.resume:
        if "desktop" in tags:
            run("scripts/bootstrap.sh", "--check-rune")
        files = change_versions(versions)
        run("git", "commit", "-m", "Release " + ", ".join(tags.values()), "--", *files)
        run("git", "push", "--atomic", "origin", "HEAD:refs/heads/main",
            *(f"HEAD:refs/tags/{tag}" for tag in tags.values()))
    commit = read("git", "rev-parse", "HEAD")
    if not args.local:
        for name, tag in tags.items():
            dispatch(name, tag, commit)
        return
    # Only release builds carry their commit as the published revision.
    os.environ["COLLIE_RELEASE_REVISION"] = commit
    with tempfile.TemporaryDirectory(prefix="collie-release-") as tmp:
        builds = {}
        for name, tag in tags.items():
            folder = Path(tmp) / name
            folder.mkdir()
            if name == "android":
                if read("git", "status", "--porcelain") or read("git", "rev-parse", "HEAD") != commit:
                    raise ValueError("Checkout changed during native builds")
                builds[name] = android(folder, args.preview, args.resume)
            else:
                builds[name] = local_native(name, commit, folder)
        for name, tag in tags.items():
            publish(name, tag, commit, builds[name], Path(tmp) / name)


def main():
    parser = argparse.ArgumentParser(prog="./scripts/release.sh", description=__doc__,
        formatter_class=argparse.RawDescriptionHelpFormatter,
        epilog="Examples:\n  ./scripts/release.sh --dry-run\n  ./scripts/release.sh\n  ./scripts/release.sh android")
    parser.add_argument("component", nargs="?", default="auto", choices=["auto", *release_plan.COMPONENTS, "all"],
        help="auto (default) compares committed HEAD with each component’s latest published GitHub release. "
             "Shared client changes select desktop and Android, protocol changes select all three. "
             "Docs and tests alone need no release. Unpublished newer tags stop auto selection. Name a component or all to force selection.")
    group = parser.add_mutually_exclusive_group()
    for part in ("patch", "minor", "major"):
        group.add_argument("--" + part, action="store_const", const=part, dest="part",
                           help=f"bump {part} version" + (" (default)" if part == "patch" else ""))
    group.add_argument("--resume", action="store_true", help="retry unpublished tags at HEAD")
    builder = parser.add_mutually_exclusive_group()
    builder.add_argument("--local", action="store_true", help="Build on this host and publish only its targets")
    builder.add_argument("--ci", action="store_false", dest="local", help="Dispatch hosted releases (default)")
    parser.set_defaults(part="patch", local=False)
    parser.add_argument("--preview", action="store_true", help="include previews in auto comparisons and publish prereleases")
    parser.add_argument("--dry-run", action="store_true", help="show selection and planned tags without building or publishing")
    try:
        release(parser.parse_args())
    except (OSError, ValueError, KeyError, subprocess.CalledProcessError, tarfile.TarError) as error:
        sys.exit(str(error))


if __name__ == "__main__":
    main()
