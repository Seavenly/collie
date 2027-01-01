# Python compatibility reference

This directory preserves the historical behavior used by disposable parity
tests, upgrade fixtures, and `scripts/export-server-schema.py`. The Rust
server is the implementation to change for product work. The reference
files stay out of installed releases. Do not run the fixture against a live
workspace.

Keep the schema export reproducible with `python3 scripts/export-server-schema.py --check`.
Remove a reference path only when an independent fixture covers its behavior.
