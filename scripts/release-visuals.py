"""Compare every rendered frame to the reviewed digest set without publishing host state."""
import argparse
import hashlib
import json
from pathlib import Path
import tempfile
import runpy

gallery = runpy.run_path(str(Path(__file__).with_name("component-gallery.py")))
baseline = Path(__file__).with_name("release-frames.json")


def digests(root):
    return {name: "sha256:" + hashlib.sha256((root / f"{name}.png").read_bytes()).hexdigest()
            for name in gallery["load"](root)}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--record-reviewed", type=Path)
    parser.add_argument("--binary", type=Path, default=Path("target/debug/collie-desktop"))
    args = parser.parse_args()
    if args.record_reviewed:
        baseline.write_text(json.dumps(digests(args.record_reviewed), indent=2, sort_keys=True) + "\n")
        return
    with tempfile.TemporaryDirectory() as tmp:
        actual = digests(gallery["capture"](args.binary, Path(tmp), True))
    expected = json.loads(baseline.read_text())
    changed = sorted(key for key in actual.keys() | expected.keys() if actual.get(key) != expected.get(key))
    if changed:
        raise SystemExit("Review changed frames before release: " + ", ".join(changed))
    print(f"Verified {len(actual)} reviewed frames")


if __name__ == "__main__":
    main()
