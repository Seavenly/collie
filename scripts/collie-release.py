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
from urllib.request import Request, urlopen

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


def download(url, path, limit):
    with urlopen(Request(url, headers={"User-Agent":"Collie-Release"}), timeout=60) as response:
        if not response.url.startswith("https://"):
            raise ValueError("Expected HTTPS")
        with path.open("xb") as out:
            while chunk := response.read(256 * 1024):
                if out.tell() + len(chunk) > limit:
                    raise ValueError("Release asset exceeds its limit")
                out.write(chunk)


def check_manifest(tag, directory, asset, public):
    base = f"https://github.com/{REPO}/releases/download/{tag}"
    manifest, signature = directory / "manifest.json", directory / "manifest.sig"
    download(base + "/manifest.json", manifest, 65536)
    download(base + "/manifest.sig", signature, 64)
    subprocess.run(["openssl", "pkeyutl", "-verify", "-rawin", "-pubin", "-inkey", public,
                    "-in", manifest, "-sigfile", signature], check=True)
    data = json.loads(manifest.read_bytes())
    expected = {"name":asset["name"], "bytes":asset["size"], "sha256":asset["digest"].removeprefix("sha256:")}
    if (data.get("schema") != 1 or data.get("tag") != tag or expected not in data.get("assets", [])
            or not re.fullmatch("[0-9a-f]{40}",data.get("commit",""))):
        raise ValueError("Signed release does not match the requested asset")
    return data["commit"]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("tag", help="Exact server-v…, desktop-v… or android-v… tag")
    parser.add_argument("--output", type=Path, default=Path.home() / ".cache/collie/releases")
    parser.add_argument("--install-server", action="store_true")
    parser.add_argument("--from-app", type=Path, help="Repackage a Mac update using this installed app")
    parser.add_argument("--target", help="Download for a different machine, e.g. x86_64-unknown-linux-gnu")
    parser.add_argument("--legacy-unsigned", action="store_true", help="Allow historical releases without a signed manifest")
    parser.add_argument("--public-key", type=Path, default=Path(__file__).resolve().parents[1] / "assets/release-public.pem")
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
    out = args.output.expanduser().resolve()
    out.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=out) as tmp:
        folder = Path(tmp)
        listing = folder / "listing.json"
        download(f"https://api.github.com/repos/{REPO}/releases/tags/{args.tag}", listing, 1024*1024)
        release = json.loads(listing.read_bytes())
        asset = select(release, args.tag, target)
        signed = any(a["name"] in ("manifest.json", "manifest.sig") for a in release["assets"])
        if not signed and not args.legacy_unsigned:
            raise ValueError("No manifest. Use --legacy-unsigned only for a trusted historical release")
        commit = check_manifest(args.tag, folder, asset, args.public_key) if signed else None
        path = folder / asset["name"]
        download(f"https://github.com/{REPO}/releases/download/{args.tag}/{path.name}", path, 512*1024*1024)
        verify(path, asset)
        source = path if path.suffix == ".apk" else unpack(path)
        if commit and source.is_dir() and (source / "REVISION").read_text().strip() != commit:
            raise ValueError("Signed revision mismatch")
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
        subprocess.run([destination / "scripts/package-mac.sh", "--binary", destination / "collie-desktop",
                        "--from-app", args.from_app.resolve(), "--output", new_app], check=True,
                       env=dict(os.environ, COLLIE_REQUIRE_SIGN_IDENTITY="1"))


if __name__ == "__main__":
    os.umask(0o077)
    try:
        main()
    except (OSError, ValueError, tarfile.TarError, subprocess.CalledProcessError) as error:
        sys.exit(str(error))
