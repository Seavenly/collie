#!/usr/bin/env python3
"""Download a pinned Collie release. Installation is opt-in."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import platform
import re
import shutil
import subprocess
import sys
import tarfile
import tempfile

REPO = "Seavenly/collie"


def select(release, tag, target):
    if release["draft"] or release["tag_name"] != tag:
        raise ValueError("Expected a published release with the requested tag")
    component = tag.split("-")[0]
    if component == "android":
        pattern = r"collie-android-[0-9.]+-arm64-v8a\.apk"
    else:
        pattern = rf"collie-{component}-[0-9a-f]{{12}}-{re.escape(target)}\.tar\.gz"
    matches = [item for item in release["assets"] if re.fullmatch(pattern, item["name"])]
    if len(matches) != 1 or not re.fullmatch(r"sha256:[0-9a-f]{64}", matches[0].get("digest") or ""):
        raise ValueError(f"Expected one checksummed {component} asset for {target}")
    return matches[0]


def verify(path, asset):
    digest = hashlib.sha256()
    with path.open("rb") as stream:
        for chunk in iter(lambda: stream.read(1024 * 1024), b""):
            digest.update(chunk)
    if path.stat().st_size != asset["size"] or "sha256:" + digest.hexdigest() != asset["digest"]:
        raise ValueError("Release size or SHA-256 mismatch")


def unpack(path):
    root = path.parent / path.name.removesuffix(".tar.gz")
    root.mkdir()
    with tarfile.open(path, "r:gz") as archive:
        for entry in archive:
            dest = path.parent / entry.name
            if not dest.is_relative_to(root) or ".." in Path(entry.name).parts or entry.name.startswith("/"):
                raise ValueError("Unsafe package path")
            if entry.isdir():
                dest.mkdir(parents=True, exist_ok=True)
            elif entry.isfile():
                dest.parent.mkdir(parents=True, exist_ok=True)
                with archive.extractfile(entry) as source, dest.open("xb") as out:
                    shutil.copyfileobj(source, out)
                dest.chmod(0o700 if entry.mode & 0o111 else 0o600)
            else:
                raise ValueError("Unexpected package link or special file")
    revision = (root / "REVISION").read_text().strip()
    if not re.fullmatch("[a-f0-9]{40}", revision) or f"-{revision[:12]}-" not in root.name:
        raise ValueError("Package revision mismatch")
    return root


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("tag", help="Exact server-v…, desktop-v… or android-v… tag")
    parser.add_argument("--output", type=Path, default=Path.home() / ".cache/collie/releases")
    parser.add_argument("--install-server", action="store_true")
    parser.add_argument("--from-app", type=Path, help="Repackage a Mac update using this installed app")
    parser.add_argument("--target", help="Download for a different machine, e.g. x86_64-unknown-linux-gnu")
    args = parser.parse_args()
    if not re.fullmatch(r"(server|desktop|android)-v\d+\.\d+\.\d+(-preview\.\d+)?", args.tag):
        parser.error("Use an explicit Collie release tag")
    if args.install_server and not args.tag.startswith("server-"):
        parser.error("--install-server requires a server release")
    if args.from_app and (sys.platform != "darwin" or not args.tag.startswith("desktop-")):
        parser.error("--from-app requires a Mac and a desktop release")
    if args.target and (args.from_app or args.install_server):
        parser.error("Cross-platform downloads cannot be installed locally")
    arch = {"arm64": "aarch64"}.get(platform.machine(), platform.machine())
    target = args.target or arch + ("-apple-darwin" if sys.platform == "darwin" else "-unknown-linux-gnu")
    api = ["gh", "api", "--hostname", "github.com"]
    base = f"repos/{REPO}/releases"
    release = json.loads(subprocess.check_output([*api, f"{base}/tags/{args.tag}"]))
    asset = select(release, args.tag, target)
    out = args.output.expanduser().resolve()
    out.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=out) as tmp:
        path = Path(tmp) / asset["name"]
        with path.open("xb") as file:
            subprocess.run([*api, "-H", "Accept: application/octet-stream",
                            f"{base}/assets/{int(asset['id'])}"], stdout=file, check=True)
        verify(path, asset)
        source = path if path.suffix == ".apk" else unpack(path)
        destination = out / source.name
        if destination.exists() or destination.is_symlink():
            raise ValueError(f"Destination exists. Choose another --output directory for {destination.name}")
        source.rename(destination)
    print(f"Verified {asset['digest']} and saved {destination}", flush=True)
    if args.install_server:
        subprocess.run([sys.executable, destination / "scripts/install-server.py",
                        "--binary", destination / "collie-server"], check=True)
    if args.from_app:
        revision = (destination / "REVISION").read_text().strip()
        new_app = Path.home() / "Applications" / f"Collie {args.tag} {revision[:12]}.app"
        subprocess.run([destination / "scripts/package-mac.sh", "--binary", destination / "collie",
                        "--from-app", args.from_app.resolve(), "--output", new_app], check=True,
                       env=dict(os.environ, COLLIE_REQUIRE_SIGN_IDENTITY="1"))


if __name__ == "__main__":
    os.umask(0o077)
    try:
        main()
    except (OSError, ValueError, tarfile.TarError, subprocess.CalledProcessError) as error:
        sys.exit(str(error))
