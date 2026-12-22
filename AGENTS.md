# Collie

Work from this repository root. Read README.md and the relevant checks in
VERIFICATION.md. For interface work, follow DESIGN.md and inspect rendered
results. Run server tests with `cargo test --locked --manifest-path server/Cargo.toml --workspace`.
Use disposable state for integration tests. Keep existing profiles, credentials,
hooks and rollback paths working. Never commit machine settings, signing
materials or Firebase configuration. Release artifacts must exclude them.

Track the private release migration in issue #1. After release validation,
return to issue #2 for the mgmt rollout. Keep compilation off mgmt.
