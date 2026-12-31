#!/usr/bin/env python3
"""Show timing gaps and network events from a Collie Android diagnostic."""
import argparse
from bisect import bisect_left
import json
import os
from pathlib import Path

EVENTS = {
    "wifi", "cellular", "both", "unknown", "network", "rex_stall", "ssh_ready",
    "ssh_ping", "ssh_recheck", "Reply", "Timeout", "Closed", "No reply", "tcp_start", "tcp_ready",
    "tcp_timeout", "control_ready", "size_request", "size_owned", "size_denied",
    "frame_received", "frame_draw",
    "candidate_start", "candidate_auth", "candidate_used", "candidate_dropped",
}


def times(values, duration):
    if not isinstance(values, list):
        raise ValueError
    previous = 0
    for t in values:
        if type(t) is not int or not previous <= t <= duration:
            raise ValueError
        previous = t
    return values


def summarize(data):
    duration = data["duration_ms"]
    if (data["format"] != "collie.handoffs.v1" or type(duration) is not int
            or not 0 <= duration <= 300_000):
        raise ValueError
    timeline = []
    counts = []
    series = {"Rex": data["rex_ms"], "Size owned": data["interactive_ms"], "HTTP": data["http_ms"]}
    frames = {"frame_received": [], "frame_draw": []}
    signals = []
    previous = 0
    for stamp, event in data["events_ms"]:
        times([previous, stamp], duration)
        previous = stamp
        if event not in EVENTS:
            raise ValueError
        if event in frames:
            frames[event].append(stamp)
        else:
            if event == "network":
                signals.append(stamp)
            timeline.append((stamp, event))
    if any(frames.values()):
        series.update({"Frame": frames["frame_received"], "Draw": frames["frame_draw"]})
    for label, samples in series.items():
        replies = times(samples, duration)
        counts.append(f"{label} {len(replies)}")
        for start, end in zip(replies, replies[1:]):
            if end - start >= 1500:
                timeline.append((start, f"{label} gap {end - start} ms, next sample at {end}"))
        if replies and duration - replies[-1] >= 1500:
            timeline.append((replies[-1], f"{label} no later sample before stop ({duration - replies[-1]} ms)"))
    for start, stop in zip(signals, [*signals[1:], duration + 1]):
        deltas = []
        for label, samples in series.items():
            index = bisect_left(samples, start)
            if index < len(samples) and samples[index] < stop:
                deltas.append(f"{label} +{samples[index] - start} ms")
        if deltas:
            timeline.append((start, "First samples after signal · " + ", ".join(deltas)))
    yield f"{duration} ms recorded. Samples " + ", ".join(counts)
    for stamp, description in sorted(timeline, key=lambda row: row[0]):
        yield f"{stamp:>7} ms  {description}"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("report", nargs="?", type=Path, help="Defaults to the newest saved report")
    args = parser.parse_args()
    base = Path(os.environ.get("XDG_STATE_HOME") or Path.home() / ".local/state")
    directory = Path(os.environ.get("COLLIE_SERVER_STATE") or base / "collie/server")
    older = list((Path.home() / ".local/state/collie/handoffs").glob("handoff-*.json"))
    try:
        report = args.report or max(
            (p for p in [directory / "handoff-latest.json", *older] if p.is_file() and not p.is_symlink()),
            key=lambda p: p.stat().st_mtime_ns, default=None)
        if report is None:
            parser.error("No reports found. Stop the Android test and choose Save to server.")
        with report.open("rb") as stream:
            raw = stream.read(256 * 1024 + 1)
        if len(raw) > 256 * 1024:
            raise ValueError
        print("\n".join(summarize(json.loads(raw))))
    except (OSError, ValueError, TypeError, KeyError, RecursionError):
        parser.error("Cannot read a valid Collie handoff report.")


if __name__ == "__main__":
    main()
