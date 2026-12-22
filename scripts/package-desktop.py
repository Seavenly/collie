#!/usr/bin/env python3
"""Build a native desktop release without including local connection settings."""
import os
from pathlib import Path
import platform
import re
import subprocess
import tarfile
import tempfile

ROOT = Path(__file__).resolve().parents[1]
MAC_FILES = ("Cargo.toml", "assets/Collie.icns", "scripts/package-mac.sh",
             "scripts/run-with-rex.sh", "scripts/forward-ssh.sh", "scripts/signing-identity-mac.sh")


def package(binary, output, version, host, revision):
    if subprocess.check_output([binary, "--version"], text=True).strip() != f"collie {version}":
        raise ValueError("Desktop version mismatch")
    name = f"collie-desktop-{revision[:12]}-{host}"
    output.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=output) as tmp:
        archive = Path(tmp) / f"{name}.tar.gz"
        with tarfile.open(archive, "w:gz", dereference=True) as bundle:
            bundle.add(binary, f"{name}/collie", recursive=False)
            stamp = Path(tmp) / "REVISION"
            stamp.write_text(revision + "\n")
            bundle.add(stamp, f"{name}/REVISION")
            if host.endswith("-apple-darwin"):
                for path in MAC_FILES:
                    bundle.add(ROOT / path, f"{name}/{path}", recursive=False)
        return archive.replace(output / archive.name)


def main():
    os.chdir(ROOT)
    if platform.system() not in ("Linux", "Darwin"):
        raise SystemExit("Use a Linux or Mac host.")
    if subprocess.check_output(["git", "status", "--porcelain"]):
        raise SystemExit("Build a clean commit.")
    revision = subprocess.check_output(["git", "rev-parse", "HEAD"], text=True).strip()
    host = re.search(r"^host: (.+)$", subprocess.check_output(["rustc", "-vV"], text=True), re.M)[1]
    version = re.search(r'^version = "(.+)"', Path("Cargo.toml").read_text(), re.M)[1]
    subprocess.run(["./scripts/bootstrap.sh"], check=True)
    os.environ.setdefault("ZIG", str(ROOT / ".deps/zig-0.17.0/zig"))
    target = Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target")).resolve()
    subprocess.run(["cargo", "build", "--release", "--locked", "--bin", "collie",
                    "--target-dir", target], check=True)
    print(package(target / "release/collie", ROOT / "dist", version, host, revision))


if __name__ == "__main__":
    main()
