# Collie migration handoff

Updated 24 December 2026. Start in the Seavenly/collie checkout. Read the repository
guidance and [connectivity checks](connectivity.md#checks-before-retiring-compatibility-paths).
Fetch `origin/main` in the standalone Collie clone. For an isolated checkout,
run the following from the repository root with an unused destination.

```sh
git fetch origin main
git worktree add --detach "$HOME/collie-verification-0256" FETCH_HEAD
cd "$HOME/collie-verification-0256"
```

Record the commit tested on each host. The earlier private handoff patch
was for the previous release. Skip it when using this branch. Keep unrelated
edits and existing profiles intact.

## What is running

- The dev VM runs Rust Collie Server under the existing `collie-hq.service`
  user unit, listening on loopback port 8765. Its token, schema 11 workspace,
  push registry, earlier hook commands and rollback release were preserved.
  Rex stayed running.
- Local Rust service operation on the work Mac was confirmed on 21 December.
  The Mac updates resolve the installed executable through launchd symlinks
  and avoid setting provider directory overrides for default profiles. Keep
  explicit overrides for custom profiles. Linux [resume checks](../VERIFICATION.md)
  passed with the Rust server at `91101904` for both Claude and Codex, including
  when Rex used different profile directories. Local Mac operation does not exercise
  remote SSH, sleep and wake, notification clicks or a live launchd rollback.
- Rex carries terminal traffic independently. The shared embedded SSH client
  opens separate connections for Rex and Collie Server. Attention and workspace
  subscriptions use versioned WebSockets. HTTP handles actions, initial reads
  and fallback. Native Rex clients still work. OpenSSH is reserved for explicit
  desktop aliases. Preserve prior installations for rollback. Builds after
  server 0.1.3 preview 1 use the native CLI and hooks without the HQ worker.
- Android 0.2.255 passed the foreground completion and background tap-through
  checks on a phone. The 0.2.253 speculative SSH login was removed after
  four unsuccessful phone handoffs. Network transition delays remain.
- Linux fixtures passed with both desktop SSH modes, recovery on the same
  terminal, host trust checks, preview forwarding and installer rollback.
  They cannot validate native signing, launchd, sleep or notification clicks.
- The owner confirmed Rust Collie Server running on mgmt on December 24.
  The rollout is complete. Verify notification routing with the central push
  service when it is introduced.

## Remote Mac client checks

A Mac connecting to dev needs only the client. Do not install a local workspace
service for this test. Record the OS version, current app path, connection mode
and profile location. Keep the existing bundle for rollback. With Command Line
Tools and Rustup installed, set OLD_APP to the absolute existing app path.
Choose an unused destination and run from the repository root.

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

For another host or a repeat installation, use that host's
own Rex account and the same source snapshot. First identify the active unit,
state directory and environment overrides, available space, Python 3.10+,
CPU architecture and glibc version. Verify the active database really is the one selected
by the installer. Check the Rex PID, working terminal, push setup and service
health before making changes. Preserve that host's token and credentials.

Follow [Install Collie Server](../README.md#install-collie-server). Back up
the state, commands, service files and overrides privately. Use SQLite online
backup for each live database, including push if present, and verify integrity.
For an existing HQ installation require schema 11 before switching. If older,
follow the documented legacy upgrade first. Stop on a newer schema, an
unknown state location or a missing backup. Never copy dev state to mgmt.

Use the [prebuilt Linux package](../README.md#prebuilt-linux-servers)
from dev if its architecture and runtime match. The installer tests run
on the builder. Keep compilation off mgmt. On the target, after verifying
the checksum and extracting the package, you can check the database
separately before the approved install. From the extracted directory run
`./collie-server check-upgrade "${STATE:?Set STATE first}/attention.sqlite3"`.
This uses an in-memory copy. Allow enough free memory for the copy even
when using a prebuilt binary. Confirm the original schema is 11 and that
the installer resolves the same state directory. The installer repeats
the check before switching and verifies authenticated attention afterward.

Verify the running executable, unchanged Rex PID, existing terminal, agent
hooks, workspace data and push routing to mgmt. No re-pairing is expected.
If verification fails after activation, use
`python3 scripts/install-server.py --rollback` with the same state settings.
This restores the prior managed installation while retaining newer activity.
