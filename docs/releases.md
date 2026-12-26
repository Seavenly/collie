# Collie releases

[Releases](https://github.com/Seavenly/collie/releases) are the authoritative catalog for Android, desktop and Collie Server. Each component has its own version. Use an exact tag
like `android-v0.2.258-preview.1`, `server-v0.1.2-preview.1` or
`desktop-v0.508.1-preview.1`. Check the listed platforms before choosing a tag.
The release command publishes automatically after verification. Previews are
opt-in. The command never installs an update on a running host.

## Download and verify

Use Python 3.11+ and GitHub CLI for the command-line fallback. To get
just the downloader on a machine without a checkout, review
[scripts/collie-release.py](../scripts/collie-release.py) and save a copy.

```sh
gh api repos/Seavenly/collie/contents/scripts/collie-release.py \
  -H 'Accept: application/vnd.github.raw+json' > collie-release.py
python3 collie-release.py android-v0.2.258-preview.1
```

In a checkout, use `python3 scripts/collie-release.py`. The downloader
checks the release tag, target, file size and GitHub asset SHA-256 before
unpacking. This checks integrity against GitHub. It still requires trust in
the publishing account. Download into a new directory with `--output DIR`
to repeat a download. Keep earlier versions until verification succeeds.

## Server

Check CPU and OS compatibility and read the
[backup and upgrade instructions](../README.md#install-collie-server).
For an authorized install on the current host, add `--install-server` to
the download command with a server tag. Leave it off for a dry download.
Use the target's Rex account and existing state settings.

For mgmt, prefer downloading on dev so the VM needs no GitHub credentials.
Check the target with `uname -m` and `getconf GNU_LIBC_VERSION`. Both Linux
assets for server 0.1.2 preview 1 require glibc 2.39 or newer. Use
`aarch64-unknown-linux-gnu` for ARM64.

```sh
python3 scripts/collie-release.py server-v0.1.2-preview.1 --target x86_64-unknown-linux-gnu
```

Transfer the verified directory over SSH into a fresh private directory.
Follow the [second host checklist](migration-handoff.md#second-host-rollout)
before switching. From the transferred directory use
`python3 scripts/install-server.py --binary ./collie-server`. Keep that
directory for `python3 scripts/install-server.py --rollback`. Track the
real migration and verification in [issue #2](https://github.com/Seavenly/collie/issues/2).

## Desktop

On Linux, download a desktop tag and run the extracted `./collie --version`.
Keep the previous executable and existing connection settings.

Mac builds contain the precompiled executable, icon and packaging tools.
Keep machine settings and private keys on the Mac. For an existing install,
use the actual app path and a tag with a matching Mac asset.

```sh
python3 scripts/collie-release.py "$DESKTOP_TAG" --from-app "$HOME/Applications/Collie.app"
```

This creates a separate bundle in `~/Applications`, reads settings from
the previous app and requires its configured local signing identity. The
default identity is **Collie Local Signing**. If the key is missing, check
the login Keychain. For first setup use the included
`scripts/signing-identity-mac.sh` once, then use the included
`scripts/package-mac.sh --binary "$PWD/collie"` with the connection flags
in the [Mac guide](../README.md). No Rust compiler is needed on the target.
Local signing does not provide Apple notarization. Respect managed Mac policy.

Check `codesign --verify --strict "$NEW_APP"`, run
`"$NEW_APP/Contents/MacOS/collie" --check-connection` and test opening
the new copy in Finder. Check local and remote connections, notification
clicks, microphone permission and sleep/wake. Reopen the old app to revert.

## Cut a release

Use a clean main checkout synced with origin. Run the coordinator through
`collie-build-safe` where installed. Start with `scripts/bootstrap.sh` for desktop.
Use GitHub Actions unless the user explicitly asks for a local build.

```sh
./scripts/release.sh all --dry-run
./scripts/release.sh android --preview
./scripts/release.sh desktop --patch
./scripts/release.sh server --minor
./scripts/release.sh all --patch
```

The coordinator atomically pushes the version commit and independent tags.
A competing cut fails the push and must start from the updated main.
Each tag dispatches a hosted build. Follow its printed run URL to completion.
The dispatch is not a successful release. Confirm the published tag and
assets in GitHub Releases before reporting availability. Normal pushes and
pull requests cannot request publication. Previews consume versions, including
Android version codes, and are opt-in. Each component publishes independently.

Use `--local` only on explicit request. It publishes through the same signed
catalog, using just the current native platform for desktop and server. The
machine needs OpenSSL 3 and the matching owner-only manifest key at
`~/.config/collie/release-ed25519.pem`. Android also needs the original
signer, pinned certificate, SDK, Java, Gradle, Kotlin, reviewed frames and
`COLLIE_FIREBASE_CONFIG`. Do not replace the signing identity. A local
development build is not a release.

## Hosted signing

The workflow runs on standard public runners. Restrict the three GitHub
environments to deployments from the main branch, with no matching tag rule.
The build job needs only the base64 Android Firebase client JSON in
`android-build` as `FIREBASE_CONFIG_B64`. Never use a service account.
The uncached `android-release` job needs `ANDROID_KEY_B64`,
`ANDROID_PASSWORD_B64` and the pinned `ANDROID_CERT_SHA256`. Only
`release-catalog` needs `MANIFEST_KEY_B64` (base64 Ed25519 PEM) and
release write access. Keep offline backups. Restrict write access to trusted
maintainers and review all workflow, installer and key changes.

Every new release includes a signed manifest, detached signature and
checksums. The public key in `assets/release-public.pem` must match the signer.
Plan key rotation with a client transition before replacing the trust anchor.
Never overwrite a published version. Old unsigned packages are manual only.

Android compares the rendered gallery with the reviewed frame digests.
After reviewing actual images with the gallery workflow, regenerate the
digest set with `python3 scripts/release-visuals.py --record-reviewed DIR`.
A benchmark dispatch uses the same Android build and visual jobs on main
without production signing or publication.

## Recover a failed cut

Fix transient problems and rerun `./scripts/release.sh COMPONENT --resume`
on the original tagged main commit. Include the same preview and builder
flags. Check for an unpublished draft after an interrupted upload. Inspect
it before any cleanup. For failures requiring code changes cut a new
version. Never move a release tag. Keep prior installs and the legacy
Android feed available until the first signed catalog release is installed.
