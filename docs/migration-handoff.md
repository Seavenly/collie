# Collie migration handoff

Snapshot from 20 December 2026. Start in `tools/collie`. Read the repository
guidance and [connectivity checks](connectivity.md#checks-before-retiring-compatibility-paths).
Fetch `origin/feat/collie` in the dotfiles clone. For an isolated checkout,
run the following from the repository root with an unused destination.

```sh
git fetch origin feat/collie
git worktree add --detach "$HOME/collie-verification-0255" FETCH_HEAD
cd "$HOME/collie-verification-0255/tools/collie"
```

Use the same commit on the Mac and mgmt. The earlier private handoff patch
was for the previous release. Skip it when using this branch. Keep unrelated
edits and existing profiles intact.

## What is running

- The dev VM runs Rust Collie Server under the existing `collie-hq.service`
  user unit, listening on loopback port 8765. Its token, schema 11 workspace,
  push registry, earlier hook commands and rollback release were preserved.
  Rex stayed running. Leave dev in place during Mac tests.
- Rex carries terminal traffic independently. The shared embedded SSH client
  opens separate connections for Rex and Collie Server. Attention and workspace
  subscriptions use versioned WebSockets. HTTP handles actions, initial reads
  and fallback. Native Rex clients still work. Keep OpenSSH profiles and the
  Python compatibility worker for older hooks, fallback commands and rollback.
- Android 0.2.255 passed the foreground completion and background tap-through
  checks on a phone. The 0.2.253 speculative SSH login was removed after
  four unsuccessful phone handoffs. Network transition delays remain.
- Linux fixtures passed with both desktop SSH modes, recovery on the same
  terminal, host trust checks, preview forwarding and installer rollback.
  They cannot validate native signing, launchd, sleep or notification clicks.
  The mgmt host has not been inspected or switched by this handoff.

## Mac client first

A Mac connecting to dev needs only the client. Do not install a local workspace
service for this test. Record the OS version, current app path, connection mode
and profile location. Keep the existing bundle for rollback. With Command Line
Tools and Rustup installed, set OLD_APP to the absolute existing app path.
Choose an unused destination and run from tools/collie.

```sh
TEST_APP="$HOME/Applications/Collie Migration Test.app"
./scripts/package-mac.sh --from-app "${OLD_APP:?Set OLD_APP first}" --output "$TEST_APP"
"$TEST_APP/Contents/MacOS/collie" --check-connection
open "$TEST_APP"
```

Quit the old client first to avoid competing notification handlers. Keep live
Rex sessions intact. If the old app is absent or uses a different mode, see
[client setup](../README.md) and test the existing OpenSSH alias and pinned
Collie SSH profile separately. Pin a verified fingerprint. Use the Mac's own
key, and keep tokens outside the bundle. Never paste keys or tokens in logs.

1. Launch from Finder. Check a disposable terminal, Activity, Today, Review
   and a forwarded preview. Check the originating task opens from notifications
   when focused and hidden. Run `python3 scripts/test-mac-report-bridge.py`.
2. Sleep and wake with output streaming. Verify one keystroke reaches the same
   pane once, the preview reloads and attention catches up. Record timings
   and check for duplicate alerts. Test bad pins only on a disposable profile.
3. If needed, quit the test build and reopen the original app. Report results
   per SSH mode. Keep untested items explicit. Use disposable services for
   failure injection. A local Mac server and launchd upgrade are a separate
   test only on a host intended to run Rex.

## Second host rollout

The mgmt upgrade can proceed independently of Mac testing. Use that host's
own Rex account and the same source snapshot. First identify the active unit,
state directory and environment overrides, available space, Python 3.10+
and Cargo toolchain. Verify the active database really is the one selected
by the installer. Check the Rex PID, working terminal, push setup and service
health before making changes. Preserve that host's token and credentials.

Follow [Collie Server preview](../README.md#collie-server-preview). Back up
the state, commands, service files and overrides privately. Use SQLite online
backup for each live database, including push if present, and verify integrity.
For an existing HQ installation require schema 11 before switching. If older,
follow the documented legacy upgrade first. Stop on a newer schema, an
unknown state location or a missing backup. Never copy dev state to mgmt.

Build on the target and run these checks with STATE set to its verified path.

```sh
(
  set -eu
  test -f "${STATE:?Set STATE first}/attention.sqlite3"
  export CARGO_TARGET_DIR="$PWD/server/target"
  cargo build --locked --release --manifest-path server/Cargo.toml --bin collie-server
  bin="$CARGO_TARGET_DIR/release/collie-server"
  "$bin" check-upgrade "$STATE/attention.sqlite3"
  python3 scripts/test-install-server.py "$bin"
)
```

The check operates on an in-memory copy. Confirm the original schema is 11
and that the installer resolves the same directory before activation.
For an approved rollout run
`python3 scripts/install-server.py --binary "$PWD/server/target/release/collie-server"`
as the Rex user. The installer checks authenticated attention.
Verify the running executable, unchanged Rex PID, existing terminal, agent
hooks, workspace data and push routing to mgmt. No re-pairing is expected.
If verification fails after activation, use
`python3 scripts/install-server.py --rollback` with the same state settings.
This restores the prior managed installation while retaining newer activity.
