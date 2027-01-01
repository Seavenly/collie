# Collie

Work from this repository root. Read README.md and the relevant checks in
VERIFICATION.md. For interface work, follow DESIGN.md and inspect rendered
results. Check recurring actions and status against the icon-first guidance in
DESIGN.md before adding visible labels. Apply a design change to every
surface that shares the treatment through the shared control, unless
DESIGN.md records an exception. Run server tests with `cargo test --locked --manifest-path server/Cargo.toml --workspace`.
Use disposable state for integration tests. Keep existing profiles, credentials,
hooks and rollback paths working. Never commit machine settings, signing
materials or Firebase configuration. Release artifacts must exclude them.

When sharing a local artifact in Collie Chat, verify the file exists and
link to its absolute `file:///` URI on the task host. Encode spaces and
other reserved characters so the link works on older clients too.

Use `./scripts/release.sh COMPONENT` for releases. Delegate builds and
publication to GitHub Actions unless the user explicitly requests `--local`.
Check the current run attempt before retrying a queued release. Verify
the resulting GitHub Release before announcing it. Never publish
independent feeds or ad hoc builds. Keep compilation off mgmt.

## Trails

Before adding or changing a Trail or its runtime, read
[the Trail authoring contract](docs/trail-authoring.md). Every predefined
Trail must be reproducible as a renamed custom program through the public
JavaScript API. Compose high-level operations in JS. Keep enforcement and
recovery in the host. Never grant behavior by preset identity or hide a
whole Trail behind one call. Include the renamed-copy check described in
VERIFICATION.md. Keep the CI catalog gate and paired fixtures current.

## Agent-facing behavior

When changing agent commands, decisions, handoffs, provider hooks, reports,
waits, dependencies or PR tracking, review and update `skills/collie/SKILL.md`
in the same change. Keep mandatory rules in `server/src/terminal/hooks/inbox.txt`
and `handoff.txt` short and consistent with the skill. Check README examples
and both provider fixtures in `server/tests/decisions.py` and
`server/tests/registration.py`. Verify `collie skill` against the source
and exercise changed examples with disposable state.
