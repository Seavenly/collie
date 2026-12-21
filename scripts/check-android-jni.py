#!/usr/bin/env python3
"""Compare Collie's DEX native method names with the final APK's Rust exports."""
import argparse
from pathlib import Path
import re
import shutil
import subprocess
import tempfile
import zipfile


PREFIX = "Java_dev_collie_prototype_"
METHOD = re.compile(
    r"\(in Ldev/collie/prototype/([^;]+);\)\s+"
    r"name\s+: '([^']+)'\s+type\s+: '[^']+'\s+access\s+: [^\n]*\bNATIVE\b"
)


def check(apk, abi, dexdump, nm):
    # These callbacks use short, non-overloaded JNI names. Inspect private
    # methods too, including those in a secondary DEX in a push build.
    dump = subprocess.check_output([dexdump, apk]).decode(errors="replace")
    methods = METHOD.findall(dump)
    expected = {PREFIX + owner + "_" + name for owner, name in methods}
    if not methods or len(expected) != len(methods):
        raise SystemExit("Missing or overloaded Collie native declarations in APK")
    with tempfile.TemporaryDirectory() as directory, zipfile.ZipFile(apk) as package:
        member = f"lib/{abi}/libcollie.so"
        if package.namelist().count(member) != 1:
            raise SystemExit(f"Expected one {member} in APK")
        library = Path(directory) / "libcollie.so"
        with package.open(member) as src, library.open("wb") as dest:
            shutil.copyfileobj(src, dest)
        output = subprocess.check_output([nm, "-D", "--defined-only", library], text=True)
    symbols = {line.split()[-1] for line in output.splitlines() if line.strip()}
    exports = {name for name in symbols if name.startswith(PREFIX)}
    if expected != exports:
        raise SystemExit(f"Missing Collie exports {sorted(expected - exports)}\n"
                         f"Missing Android declarations {sorted(exports - expected)}")
    print(f"Verified {len(expected)} Collie JNI names in the {abi} APK")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("apk", type=Path)
    parser.add_argument("abi", choices=["arm64-v8a", "x86_64"])
    parser.add_argument("dexdump", type=Path)
    parser.add_argument("nm", type=Path)
    check(**vars(parser.parse_args()))
