#!/usr/bin/env python3
"""Verify the existing signed update feed and optionally mirror its APK to a private draft."""
import argparse
import hashlib
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile
from xml.etree import ElementTree

ROOT = Path(__file__).resolve().parents[1]
REPO = "Seavenly/collie"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--draft", action="store_true", help="upload the verified APK to a new private draft")
    args = parser.parse_args()
    os.chdir(ROOT)
    sdk = os.environ.get("ANDROID_HOME") or os.environ.get("ANDROID_SDK_ROOT")
    if not sdk:
        parser.error("Set ANDROID_HOME or ANDROID_SDK_ROOT")
    manifest = ElementTree.parse("android/AndroidManifest.xml").getroot()
    version = manifest.attrib["{http://schemas.android.com/apk/res/android}versionName"]
    if not re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+", version):
        parser.error("Expected a numeric release version")
    name = f"collie-android-{version}-arm64-v8a.apk"
    feed = Path.home() / ".local/share/collie/android-releases/app"
    with tempfile.TemporaryDirectory() as folder:
        apk = Path(folder) / name
        shutil.copyfile(feed / name, apk)
        subprocess.run([sys.executable, "scripts/publish-android-update.py", "--check-live", "--app",
                        apk, "--build-tools", Path(sdk) / "build-tools/35.0.0"], check=True)
        with apk.open("rb") as stream:
            sha = hashlib.file_digest(stream, "sha256").hexdigest()
        print(sha, name)
        if not args.draft:
            return
        if subprocess.check_output(["git", "status", "--porcelain"]):
            parser.error("Draft from the clean commit used for this Android build")
        if subprocess.check_output(["gh", "api", f"repos/{REPO}", "--jq", ".private"]).strip() != b"true":
            parser.error("Expected a private repository")
        revision = subprocess.check_output(["git", "rev-parse", "HEAD"], text=True).strip()
        sums = Path(folder) / "SHA256SUMS"
        sums.write_text(f"{sha}  {name}\n")
        subprocess.run(["gh", "release", "create", f"android-v{version}", "--repo", REPO,
                        "--draft", "--prerelease", "--target", revision, "--title", f"Collie for Android {version}",
                        "--notes", "Signed ARM64 APK verified against the existing Check for updates feed.",
                        apk, sums], check=True)


if __name__ == "__main__":
    main()
