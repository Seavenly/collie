"""Paths for local Collie tools that read a desktop profile."""

import argparse
import os
from pathlib import Path
import re
import sys


def migrated(old, new):
    """Move ``old`` to ``new`` once, then leave a link at ``old`` for app
    bundles, agent hooks and tools that still name it. When ``new`` already
    exists, ``old`` is left alone. Mirrors ``src/legacy.rs`` in the app."""
    old, new = Path(old), Path(new)
    if not new.exists() and old.is_dir() and not old.is_symlink():
        try:
            old.rename(new)
        except OSError:
            pass  # Another process moved it first, or the move isn't possible.
    if new.is_dir() and not os.path.lexists(old):
        try:
            old.symlink_to(new.name)
        except OSError:
            pass
    return new


def profile_name(value):
    if not re.fullmatch(r"[a-z0-9][a-z0-9-]{0,23}", value):
        raise argparse.ArgumentTypeError("Use a Collie profile name of 1 to 24 letters, digits, or hyphens.")
    return value


def profile_directory(profile):
    if sys.platform == "darwin":
        support = Path.home() / "Library/Application Support"
        root = migrated(support / "Rune Rex", support / "Collie")
    else:
        state = Path(os.environ.get("XDG_STATE_HOME", ""))
        if not state.is_absolute():
            state = Path.home() / ".local/state"
        root = migrated(state / "rune-rex", state / "collie")
    return root / "profiles" / profile if profile else root

