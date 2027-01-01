# Collie releases

[Releases](https://github.com/Seavenly/collie/releases) are the authoritative catalog for Android, desktop and Collie Server. Each component has its own version. Use an exact tag
like `android-v0.2.258-preview.1`, `server-v0.1.2-preview.1` or
`desktop-v0.508.1-preview.1`. Check the listed platforms before choosing a tag.
The release command publishes automatically after verification. Previews are
opt-in. The command never installs an update on a running host.

Android releases include the signed `.apk` for direct installation and,
when smaller, a gzip copy (`.apk.gz`) for in-app downloads. Both CI and
local publishing include both files in the signed manifest and checksums.
The app shows the transfer size and verifies the expanded APK against the
original signed size and SHA-256 before handing it to Android. For a manual
install, download the `.apk`.

## One-time transition

1. Install the first signed catalog APK from its Android release over the
   existing app. Keep the same package and signer. Do not uninstall or
   clear app data. Android still requires you to confirm installation.
2. Download the matching desktop package and follow the desktop steps below.
   Keep the old Mac bundle. Linux updates retain a sibling `.previous`
   executable. Quit and reopen Collie to run the new version.
3. For each managed server, verify the target, back up workspace state and
   install its prebuilt package as the existing user. Never compile on mgmt.
4. Open **Settings → Updates**. Confirm each running version and check that
   a terminal, a decision and a notification still work on each host.
   Keep the legacy feed available until all older clients have moved.

The client supplies the update helper over pinned SSH. The host fetches a
specific signed-catalog package, verifies the exact bytes and revision,
and uses a detached worker. Status and the last installer log are under
`~/.local/lib/collie/server/updates`. A lost client connection does not
authorize another installation. Check the current operation before retrying.

For a custom port, unsupported service manager, unexpected executable or
restricted SSH account without an update handler, use the manual instructions.

### Restricted SSH update handlers

A host that restricts phone access with a forced command can use the helper
at `~/.local/lib/collie/server/current/client-update.py`. The installer hashes
it together with the server and launcher. Resolve `current` once per request
and use the same release for the check and detached worker. A switch or
rollback selects the corresponding helper for the next request.

Keep the forced command, key restrictions, signature verification and action
validation in place. Ignore executable input from the client. Keep the
previously reviewed local helper for rollback to releases that predate the
bundled file. After a switch, check the running version through the phone
connection as well as locally. A stale handler can report an unavailable
server even when authenticated requests succeed.

## Download and verify

Use Python 3.11+ and OpenSSL 3 from a trusted checkout. Run
`python3 scripts/collie-release.py TAG` with the exact published tag.
No GitHub login is needed. For a standalone copy of the downloader, supply
the independently trusted `assets/release-public.pem` with `--public-key`.
The downloader checks the manifest signature, target, revision, size and
SHA-256 before installation. Use `--output DIR` to choose a fresh directory.
Only historical unsigned releases require `--legacy-unsigned`.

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
python3 scripts/collie-release.py "$SERVER_TAG" --target x86_64-unknown-linux-gnu
```

Transfer the verified directory over SSH into a fresh private directory.
Follow the [second host checklist](migration-handoff.md#second-host-rollout)
before switching. From the transferred directory use
`python3 scripts/install-server.py --binary ./collie-server`. Keep that
directory for `python3 scripts/install-server.py --rollback`. Track the
real migration and verification in [issue #2](https://github.com/Seavenly/collie/issues/2).

## Desktop

For the first upgrade to the split desktop package, download the archive manually.
Older updaters expect a single desktop executable.
On Linux, download a desktop tag and run the extracted `./collie --version`.
Keep the previous directory and existing connection settings. Run
`./collie install-desktop` from the new directory to register it on your PATH.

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
`scripts/package-mac.sh --binary "$PWD/collie-desktop"` with the connection flags
in the [Mac guide](../README.md). No Rust compiler is needed on the target.
Local signing does not provide Apple notarization. Respect managed Mac policy.

Check `codesign --verify --strict "$NEW_APP"`, run
`"$NEW_APP/Contents/MacOS/collie-desktop" --check-connection` and test opening
the new copy in Finder. Check local and remote connections, notification
clicks, microphone permission and sleep/wake. Reopen the old app to revert.

## Local development builds

Between releases, build and install the current checkout on your Mac:

```sh
python3 scripts/dev-install.py            # server, then the app
python3 scripts/dev-install.py server     # or only one of them
python3 scripts/dev-install.py desktop --debug
```

The server goes through `install-server.py` with its usual checks and
rollback. The app is packaged from `~/Applications/Collie.app` with that
bundle's connection settings and the local signing identity. The script
checks the signature and connection, then asks Collie to quit and swaps the bundle.
It keeps the last three bundles in `~/.cache/collie/previous-apps`. Open one
to revert. Use `--dry-run` to list the steps. No release key is needed.

Local builds report `local COMMIT`, and Settings → Updates shows them as
**Local build** without a checkmark. Release packaging sets
`COLLIE_RELEASE_REVISION`, so only the published commit of a version counts
as that release. The next published release is always newer than a local
build, so Updates offers it once you push and cut one. Keep remote servers
on published releases.

## Cut a release

Use a clean main checkout synced with origin. Run the coordinator through
`collie-build-safe` where installed. Start with `scripts/bootstrap.sh` for desktop.
Use GitHub Actions unless the user explicitly asks for a local build.

```sh
./scripts/release.sh --dry-run
./scripts/release.sh
./scripts/release.sh android --preview
./scripts/release.sh desktop --patch
./scripts/release.sh server --minor
./scripts/release.sh all --patch
```

With no component (or with `auto`), the coordinator checks committed changes
since each component’s latest published stable release. Preview mode also
considers published previews. Shared client changes select desktop and Android.
Protocol changes select all three. Unknown inputs conservatively select all
three, and documentation or test changes alone do not trigger a release.
Use `--dry-run` to see the reasons and `--help` for overrides. If a newer tag
is unpublished, check the existing run before retrying.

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

GitHub Actions retries an unassigned hosted runner up to twice after a
failed dispatch. Only jobs with the runner acquisition error and no started
steps qualify. Successful matrix jobs are retained. Test failures, user
cancellations and errors after signing or publication starts require review.
Check the current run attempt and published assets before intervening.

Fix remaining transient problems and rerun `./scripts/release.sh COMPONENT --resume`
on the original tagged main commit. Include the same preview and builder
flags. Check for an unpublished draft after an interrupted upload. Inspect
it before any cleanup. For failures requiring code changes cut a new
version. Never move a release tag. Keep prior installs and the legacy
Android feed available until the first signed catalog release is installed.
