"""Protected release jobs use only the trusted main coordinator and verified artifacts."""
import argparse
import base64
import os
from pathlib import Path
import re
import runpy
import sys
import tempfile

import cut_release as cut


def validate(component, tag, revision):
    if (component not in (*cut.CARGO, "android")
            or not re.fullmatch(r"[a-f0-9]{40}", revision)
            or not re.fullmatch(rf"{component}-v\d+\.\d+\.\d+(-preview\.1)?", tag)):
        raise ValueError("Invalid release request")
    if cut.read("git", "rev-parse", f"refs/tags/{tag}") != revision:
        raise ValueError("Tag does not match the requested revision")
    cut.run("git", "merge-base", "--is-ancestor", revision, "origin/main")
    if cut.read("git", "rev-parse", "HEAD") != revision:
        raise ValueError("Unexpected checkout")
    if tag.split("-v")[1].split("-")[0] != cut.version(component):
        raise ValueError("Component version does not match its tag")


def secret(path, name):
    path.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
    with path.open("xb") as out:
        out.write(base64.b64decode(os.environ.pop(name), validate=True))


def sign_android(root):
    tools = Path(os.environ["ANDROID_HOME"]) / "build-tools/35.0.0"
    config = Path.home() / ".config/collie"
    key = config / "android-signing/key.p12"
    password = key.with_name("password")
    pin = config / "android-signing.sha256"
    if any(item.exists() for item in (key, password, pin)):
        raise ValueError("Signing requires a clean, isolated runner")
    try:
        secret(key, "ANDROID_KEY_B64")
        secret(password, "ANDROID_PASSWORD_B64")
        pin.write_text(os.environ["ANDROID_CERT_SHA256"])
        output = root / f"collie-android-{cut.version('android')}-arm64-v8a.apk"
        cut.run(sys.executable, "scripts/sign-android.py", "release", tools / "apksigner",
                root, root / "unsigned.apk", output)
    finally:
        key.unlink(missing_ok=True)
        password.unlink(missing_ok=True)
    publisher = runpy.run_path("scripts/publish-android-update.py")
    code, label, _ = publisher["signed_build"](output, tools, pin.read_text().strip(), app=True)
    if label != cut.version("android") or code != int(cut.ElementTree.parse(cut.ANDROID).getroot().attrib[
            "{http://schemas.android.com/apk/res/android}versionCode"]):
        raise ValueError("Unexpected Android version")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("step", choices=("validate", "sign-android", "publish"))
    step = parser.parse_args().step
    os.umask(0o077)
    component, tag, revision = (os.environ[k] for k in ("COMPONENT", "TAG", "REVISION"))
    validate(component, tag, revision)
    root = Path("dist").resolve()
    if step == "sign-android":
        if component != "android":
            raise ValueError("Only Android can use the APK signer")
        sign_android(root)
    elif step == "publish":
        if component == "android":
            assets = [root / "signed" / f"collie-android-{cut.version('android')}-arm64-v8a.apk"]
        else:
            assets = cut.packages(root, component, revision)
        key = Path.home() / ".config/collie/release-ed25519.pem"
        if key.exists():
            raise ValueError("Publishing requires a clean, isolated runner")
        try:
            secret(key, "MANIFEST_KEY_B64")
            with tempfile.TemporaryDirectory() as stage:
                cut.publish(component, tag, revision, assets, Path(stage))
        finally:
            key.unlink(missing_ok=True)


if __name__ == "__main__":
    main()
