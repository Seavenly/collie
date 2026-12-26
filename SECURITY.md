# Security

Report security issues privately through GitHub's **Report a vulnerability**
action on this repository. Avoid including credentials, live host details or
private transcripts in public issues.

Use the latest stable release. Verify the selected component, target and
version before installing. Keep a recovery path and retain the previous
server installation until the new service has passed its health check.
See [release verification](docs/releases.md).

The Android app signing key and the Ed25519 catalog signing key are
independent. Never submit either key, Firebase configuration, a service
account, connection profiles or session data with a change.
