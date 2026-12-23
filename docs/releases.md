# Private releases

[Releases](https://github.com/Seavenly/collie/releases) belong to this
private repository. Each component has its own version. Use an exact tag
like `android-v0.2.258-preview.1`, `server-v0.1.2-preview.1` or
`desktop-v0.508.1-preview.1`. Check the listed platforms before choosing a tag.
The release command publishes automatically after verification. Previews are
opt-in. The command never installs an update on a running host.

## Download and verify

Use Python 3.10+ and GitHub CLI authenticated for this repository. To get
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

Use a clean, synced main checkout of this private repository. Run one of
these commands at the repository root. Each command publishes when the
required checks pass. Use `--dry-run` to print the planned tags without
changing files, calling GitHub or starting a build.

```sh
./scripts/release.sh desktop --patch
./scripts/release.sh server --minor
./scripts/release.sh android --patch
./scripts/release.sh all --preview
```

Use Python 3.11+, Git, a recent authenticated GitHub CLI that prints the
workflow run URL, and the pinned Rust toolchain. Run `scripts/bootstrap.sh`
for desktop and Android builds. GitHub access needs permission to push
main and tags, dispatch and watch workflows, download artifacts and create
releases. The coordinator stays running locally, so keep the terminal open.

- Choose `--major`, `--minor` or `--patch` (default). Each component advances
  its own numeric version. Android also increments its version code.
  `--preview` consumes a version and adds `-preview.1` to the Git tag.
  The next stable cut bumps again. A preview never updates the phone feed.
- The command commits the versions and pushes main and the selected tags
  together. Ordinary pushes never trigger builds. Desktop and server each
  dispatch a read-only Actions workflow at the exact tag. Standard runners
  build Linux x86-64, Linux ARM64 and Apple Silicon packages in parallel.
  Private Actions jobs consume the account's included minutes. Each runner
  has a 30-minute timeout. The Mac signing key stays on your Mac.
- Run Android and `all` on the [Android signing host](../android/README.md)
  with ANDROID_HOME, Kotlin, Java, Gradle, the existing signer and visual
  baseline, and COLLIE_FIREBASE_CONFIG pointing to the Android client JSON.
  The release runs feed and updater tests, checks the APK and compares
  visual captures. Stable cuts update and verify the loopback feed before
  uploading those exact bytes to GitHub. The phone needs no GitHub token.
- After all requested builds and tests pass, the coordinator publishes one
  GitHub release per component with notes and SHA256SUMS. No second approval
  is required. GitHub uploads and the phone feed are separate operations.
  An interruption can leave a published feed or some completed releases.

### Recover a failed cut

A failed build leaves the version commit and tags in place. Fix transient
environment problems and retry from the same main commit. Include
`--preview` again when retrying a preview.

```sh
./scripts/release.sh desktop --resume
./scripts/release.sh all --preview --resume
```

Resume skips published components. For the same tag and commit, it rejoins
an active workflow or reuses successful builds with unexpired artifacts.
It also reuses a verified stable APK when the feed has advanced. To finish
an unaffected component separately, resume just that component before
advancing main. Check
for a leftover unpublished GitHub draft if an upload was interrupted.
If the fix requires source changes, commit them and cut a new version.
Never move a published tag. Use the installation sections above for rollback.
