# Android package migration and encrypted push

See the [personal relay plan](../docs/personal-push-relay.md) for the proposed shared sender.

This is a staged rollout. Keep the current install until migration, an actual
completion and the new update feed have all been checked on the phone.

## Build and install order

1. Build a bridge release with `scripts/build-android.sh --release --legacy-bridge` and
   `COLLIE_FIREBASE_CONFIG` unset. Use the existing signing key and a higher
   version code for the upgrade from 0.2.211. Add `--publish` to target the
   existing root feed. Install this update first.
2. Register the Android application ID `io.github.seavenly.collie` in the
   selected Firebase project. The older Kotlin and JNI namespace stays internal.
   Save the Android client JSON outside the checkout. Keep service account
   credentials exclusively on the HQ host.
3. Use the regular SDK, NDK, Rune, Rust and signing setup plus SDK platform 36,
   Gradle 8.11.1 and JDK 17. Run
   `COLLIE_FIREBASE_CONFIG=/private/path/google-services.json scripts/build-android.sh --release`.
   Verify the application ID and signing certificate with aapt2 and apksigner.
4. After installing the bridge, open **Collie Classic** and use **Check for
   updates** again. Follow the bridge’s prompts. If it offers
   **Download**, open the saved APK in Downloads to install alongside Classic.
   Stop if Play Protect blocks the app. Open **Collie**. On first launch the bridge checks
   the requesting UID, package and signature. The new app checks the provider
   and signer before importing. Only the SSH key, two server profile files
   and command preferences are eligible. The new app re-encrypts the protected
   files under its own Keystore key and commits the directory in one rename.
   The Binder transfer is limited to 384 KiB. A failed import leaves the old
   app untouched. A first launch without the bridge initializes a fresh
   directory, and subsequent launches never overwrite an existing directory.
5. Check every server, drafts, pins, host fingerprints, terminal input and
   approvals. Grant notification permission to the new app. Verify a background
   completion and tap through to its originating server. Disable alerts in
   the old app to avoid duplicate notifications. Android installation and
   notification permissions do not transfer automatically.

Use `COLLIE_FIREBASE_CONFIG=/private/path/google-services.json scripts/build-android.sh --publish`
for the new package after device testing. The new app uses the separate
`/app/` directory under the SSH-forwarded release server. The legacy feed
remains at the root for pre-bridge versions. Publish the new app first so
Classic can offer the migration immediately. Each publisher rejects the other application ID and
checks the pinned signing certificate.

## Repeat releases on the Collie VM

Use the existing Android build environment and the original signing key.
For new builds on this VM, add these settings before running the publisher.
The native toolchain can keep its existing Java runtime. Gradle needs a full
JDK with javac.

```sh
push_tools="$HOME/.cache/collie-build/android-tools/push"
export GRADLE_USER_HOME="$push_tools/cache"
export GRADLE_OPTS="-Dorg.gradle.java.home=$push_tools/jdk"
export PATH="$push_tools/gradle-8.11.1/bin:$PATH"
export COLLIE_FIREBASE_CONFIG="$HOME/.config/collie/firebase/google-services.json"
scripts/build-android.sh --publish
```

Keep using the Firebase project `seavenly-collie`. Only the Android client
configuration belongs in the build. Never use the HQ sender key here.
The bridge is a one-time upgrade. Future releases go to the app feed only.

## Collie Server and legacy HQ setup

Follow [Add push to another Rex server](#add-push-to-another-rex-server)
for direct delivery. For additional personal hosts see the [relay guide](../docs/personal-push-relay.md). Set `COLLIE_FCM_CREDENTIALS`
to the service account file in the host service environment. Collie Server
also recognizes `RUNE_REX_FCM_CREDENTIALS` for older installations. With
neither setting, push requires explicit relay enrollment. The Rust service reuses
the HQ device registry and runs the sender itself. Keep the Python packages
below for standalone HQ and rollback.

Registration travels over the existing authenticated server connection. The
sender requests FCM validation before accepting a registration. A server
without a successful registration defaults to in-app alerts.
The server stores token and key material in a private push.sqlite3 file.
Protect this file and backups like credentials. Google receives routing
metadata, a random binding and encrypted data. Titles and event IDs are
inside AES-256-GCM, authenticated against the per-server binding.
With multiple servers, Collie adds the saved server name on the phone.
It stays in encrypted device storage. Renaming a server keeps its existing
binding, and the registration payload excludes the local label.
Completion previews include a short excerpt of the reply, the matching
prompt and a workspace name inside that encrypted payload. The server
stores at most 60 current preview rows in the private HQ database and
prunes entries older than a day hourly. A missing reply falls back to the
task title. The public lock-screen version omits the preview. A user who
allows sensitive lock-screen content can still see private notifications.

**Reply** opens Android’s inline editor. Submitting the text opens the
matching agent in Collie for review. Only the user can send it from the
composer. An existing draft or active handoff blocks insertion. No server
login or SSH key goes to Firebase.

## Add push to another Rex server

Run this checklist on each **direct sender**. The sender
runs in Collie Server. Pairing with `collie-setup.py --install-server` checks
server access. Firebase setup and delivery checks are separate. For a personal server without Firebase credentials, use the
[personal relay](../docs/personal-push-relay.md).

1. Use the **existing Android app's Firebase project**. Confirm the Firebase
   Cloud Messaging API is enabled. Give this host a dedicated service account
   with [FCM send permission](https://docs.cloud.google.com/iam/docs/roles-permissions/firebasecloudmessaging)
   (`cloudmessaging.messages.create`). The server compares the account's project ID
   with the phone's project ID. No new Android app, APK, inbound port or
   Firebase CLI login on this host is required.
2. The current sender reads a service account JSON key. Provision it through
   an approved secret channel under the Rex user's account, for example at
   `~/.config/collie/firebase/sender.json` with directory mode 700 and file
   mode 600. Keep it out of the repository, setup codes, reports and chat.
   The Android build's `google-services.json` cannot authorize a sender.
   Follow [Google's key handling guidance](https://cloud.google.com/iam/docs/best-practices-for-managing-service-account-keys).
3. Allow outbound HTTPS to Google's OAuth and FCM endpoints.
   [Rust Collie Server](../README.md#install-collie-server) includes the sender.
   For [legacy Python HQ](../README.md#upgrade-legacy-python-hq), upgrade the
   host and its sibling `hq_*.py` modules together for `/v1/push/register`.
4. Configure the workspace service below. Rust retains the existing service
   names and credential setting. Restart only this service when a brief
   interruption is acceptable. Leave Rex and its sessions running.

### Linux with the repository systemd user unit

Run as the Rex user. Review `systemctl --user cat collie-hq.service` locally
and preserve existing overrides. Use `systemctl --user edit collie-hq.service`
to add the following setting.

```ini
[Service]
Environment=COLLIE_FCM_CREDENTIALS=%h/.config/collie/firebase/sender.json
```

**Legacy Python HQ only.** If using a virtual environment, install
`google-auth[requests]` and `cryptography` there. For the stock Python unit,
install them in a private directory and add
`Environment=PYTHONPATH=%h/.local/share/collie/hq-push/deps` under `[Service]`.

```sh
deps="$HOME/.local/share/collie/hq-push/deps"
/usr/bin/python3 -m pip install --target "$deps" 'google-auth[requests]' cryptography
PYTHONPATH="$deps" /usr/bin/python3 -c 'from google.auth.transport.requests import AuthorizedSession; from cryptography.hazmat.primitives.ciphers.aead import AESGCM'
```

Restart the service and check the logs on either installation.

```sh
systemctl --user daemon-reload
systemctl --user restart collie-hq.service
systemctl --user is-active collie-hq.service
journalctl --user -u collie-hq --since '10 minutes ago' | grep -E 'Push unavailable|FCM'
```

### macOS with the repository LaunchAgent

**Legacy Python HQ only.** Install `google-auth[requests]` and
`cryptography` in the interpreter from
`ProgramArguments[0]` in `~/Library/LaunchAgents/local.collie.hq.plist`.
For a dedicated virtual environment, set `COLLIE_HQ_PYTHON` to its absolute
Python path when running `scripts/install-hq-mac.sh`. The legacy installer rewrites
the plist, so reapply this setting after reinstalling.

For both Rust and Python, set the credentials and reload the LaunchAgent.

```sh
agent="$HOME/Library/LaunchAgents/local.collie.hq.plist"
plutil -replace EnvironmentVariables.COLLIE_FCM_CREDENTIALS -string "$HOME/.config/collie/firebase/sender.json" "$agent" &&
  plutil -lint "$agent" &&
  launchctl bootout "gui/$(id -u)/local.collie.hq" &&
  launchctl bootstrap "gui/$(id -u)" "$agent"
grep -E 'Push unavailable|FCM' "$HOME/Library/Logs/collie-hq.log" | tail
```

### Verify the new server

- The server can stay online even if its log says `Push unavailable`. Check
  the credentials path, key permissions and project. For legacy Python HQ,
  also check the service's Python imports. A quiet log before the first
  event is inconclusive.
- With Phone alerts enabled, disconnect and reconnect the newly configured
  server in Collie to refresh registration. On clients that offer **Retry
  push**, use that after correcting a registration failure.
- On that server, check the default HQ database without displaying secrets.

```sh
python3 - <<'PY'
from pathlib import Path
import sqlite3
path = Path.home() / ".local/state/collie-hq/push.sqlite3"
with sqlite3.connect(path.as_uri() + "?mode=ro", uri=True) as db:
    print("Active registrations:", db.execute(
        "SELECT count(*) FROM devices WHERE expires > strftime('%s','now')"
    ).fetchone()[0])
PY
```

- With **Push alerts active** and Collie open, run
  `collie-hq ask --notify "Foreground push check?"` in a disposable Rex
  terminal. Verify the request appears in Activity without an Android banner.
  Answer it, background Collie, and send a second question. Check for one
  banner and tap it to open the original task. Finish an agent turn with
  Collie open on a different task. Verify the completion appears in Activity
  without an Android notification. Repeat in the background and check that
  tapping the completion notification opens the correct terminal.
- Background Collie on task A. Send a question to A and finish a turn on B.
  Open Collie from the launcher. Only A’s banner should clear. Check that
  the question is still pending and unread in Activity. Switch to B and
  verify its banner clears. Repeat after stopping the background process
  with `adb shell am kill io.github.seavenly.collie` to check cold restore.
- A registration can belong to another device or be stale. With **all**
  servers connected, background Collie and complete a task on the new host.
  Check for `FCM accepted completion` there, confirm the phone receives the
  alert and opens the correct task, and verify the listener notification
  clears. Repeat for the other hosts if the listener remains.

## Why the live listener appears

With Phone alerts enabled, open **Settings → Notifications** to see the
delivery mode for each server. A failed registration leaves other senders
working. **Live listener fallback** is off by default. Enable it only if
you want an ongoing Android notification and live connections while any
active server lacks push coverage.

If the status names a server, check its Collie Server connection in **Servers**.
**Retry push** retries a failed registration without disconnecting the
terminal. A missing connection must be configured first. A successful
registration on one host cannot confirm readiness on the other hosts.

### Check the listener without Firebase

Use a disposable Rex terminal on a host running Collie Server. Install a
development build without Firebase, connect to that host, and enable
**Phone alerts**. Grant notification permission and enable **Live listener fallback**. Check for the ongoing
listener notification before starting.

1. With Collie open, run `collie-hq ask --notify "Foreground check?"`
   inside the Rex terminal. The question should appear in Activity without
   an Android question notification. Run `collie-hq answer last` and wait
   for the question to clear.
2. Press Home and leave Collie in Recents. From another Rex client attached
   to that terminal, run `collie-hq ask --notify "Background check?"`.
   Expect one new Android notification. Run `collie-hq answer last` while
   Collie is still hidden. The question notification should disappear and
   the ongoing listener should stay.
3. Repeat after a network handoff. Tap the question notification and check
   that Collie opens the right task. Answer the question, then background
   and reopen the app. Check for duplicate notifications and verify the
   original terminal still accepts input.

These checks cover the live SSH listener. Repeat the encrypted push checks
above on a phone with Google Play services before rolling out push.

## Limits and verification

- Delivery covers agent completions reported to the server, questions and targeted waits.
  Unmanaged Rex-only completions on a push-enabled host require a separate
  event source. Test this case before rollout.
- Collie Server observes local changes once per second. No idle network polling is
  required by the sender. New events expire after ten minutes. Events during
  a server outage and pending retries across a restart can be missed.
- Registrations expire after 30 days. Resume renews after a day and picks up
  token changes. Reopen the app after a token reset. Disconnected profiles
  are ignored locally and inaccessible remote registrations age out.
- If a terminal works but Phone alerts are missing, open **Servers** and
  check the affected server's **Connection details** for Collie Server status.
  Android attaches Rex once and subscribes to that same catalog for alerts.
  A Collie Server retry must reuse the catalog. Exercise both paths with
  `cargo test --lib --features android-client ssh_alerts_reuse_attached_rex`.
- On the host, check `journalctl --user -u collie-hq --since "15 minutes ago"`.
  An “FCM accepted completion” entry confirms handoff to Firebase. Delivery
  to the device and display by Android still need a phone check. The log
  omits tokens, binding IDs, titles, and message content.
- Run `python3 scripts/test-hq-push.py`, `scripts/test-android-push.sh`,
  `python3 scripts/test-android-feed.py`, `scripts/test-android-update.sh`
  and `scripts/test-android-alert-delivery.sh`. Use the push Python environment
  and the build JDK, Kotlin compiler and Rust toolchain. Set
  `COLLIE_TEST_SERVER` to the path of the built `collie-server` binary for
  `test-hq-push.py` to exercise upgrading a disposable legacy registry.
  If your build shell uses a different
  Python, set `COLLIE_HQ_PYTHON` to the interpreter with `cryptography`
  for `scripts/test-android-push.sh`. Offline tests cannot prove background
  delivery by Google Play services or migration on a real Android device.
