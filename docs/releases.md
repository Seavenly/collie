# Private releases

[Releases](https://github.com/Seavenly/collie/releases) belong to this
private repository. Each component has its own version. Use an exact tag
like `android-v0.2.256`, `server-v0.1.0-preview.1` or
`desktop-v0.508.0-preview.1`. Check the listed platforms before choosing a tag.
A draft is for review. A published prerelease is available to readers who
choose that version. No job installs a release on a running host.

## Download and verify

Use Python 3.10+ and GitHub CLI authenticated for this repository. To get
just the downloader on a machine without a checkout, review
[scripts/collie-release.py](../scripts/collie-release.py) and save a copy.

```sh
gh api repos/Seavenly/collie/contents/scripts/collie-release.py \
  -H 'Accept: application/vnd.github.raw+json' > collie-release.py
python3 collie-release.py android-v0.2.256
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
Confirm the target CPU and glibc version. Adjust the target if necessary.

```sh
python3 scripts/collie-release.py server-v0.1.0-preview.1 --target x86_64-unknown-linux-gnu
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

## Make a release

Use a clean checkout of the intended commit on main. Push the commit before
drafting. Keep the repository private during verification.

- For a native build on your own host, run `scripts/package-server.sh dist`
  or `python3 scripts/package-desktop.py`. The server package runs the
  disposable installer tests. Run `python3 scripts/test-release.py` to check
  packaging, simulated Mac signing and download validation.
- For a hosted build, manually run [Build a private release draft](https://github.com/Seavenly/collie/actions/workflows/release.yml)
  from main. Select one component and host. A separate publishing job
  creates a draft with a unique preview tag. Check Actions allowance and
  spending limits first. Pushes, pull requests and tags never start the job.
  The Mac runner builds for Apple Silicon. The signing key stays on the Mac.
- For Android, follow the [signed update process](../android/README.md)
  on the trusted build host. Run `python3 scripts/draft-android.py` with
  Python 3.11+, Java and ANDROID_HOME to verify the signed APK against the
  live update feed. Add `--draft` to upload only that APK and its checksum.
  Keep the existing in-app feed while releases are private. No GitHub
  credential goes in the APK. Android usually requires a higher version
  code to deliver fixes via the feed. Keep the signing identity unchanged.

Review draft contents, source SHA, architecture and checksums before
publication. Never upload an installed Mac bundle or copy local state,
server credentials, signing files or Firebase service account keys. Leave
preview releases marked as prereleases until the relevant hardware checks pass.
