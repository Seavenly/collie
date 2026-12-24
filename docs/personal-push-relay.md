# Personal push relay

Use a private relay for personal machines that can reach it over HTTPS.
Keep work profiles on their own direct sender or leave them in-app only.
Enabling a personal route gives the relay timing and device routing metadata.
Message text is encrypted by the originating server for the phone.

## Home

Home can use the relay itself or retain a [direct sender](../android/PUSH.md#add-push-to-another-rex-server).
Use a separate relay service with its own Firebase sender in the same project,
persistent private storage and a trusted registrar public key. Configure the
primary Rust service with COLLIE_PUSH_REGISTRAR pointing to an owner-only
JSON file outside the checkout. Its fields are:

- `origin` - canonical HTTPS origin such as `https://push.example.invalid`, without a trailing slash
- `epoch` - the relay's 32 lowercase hexadecimal generation identifier
- `seed` - standard base64 encoding of the 32-byte Ed25519 registrar seed

To send exclusively through the relay, set `COLLIE_PUSH_HOME_PROJECT` to
the Android Firebase project ID and unset direct sender credentials on Home.
This mode takes priority even if direct credentials are still configured.
Home keeps its existing phone registry. It enrolls a separate private
`home-relay.seed` on registration or when a route is missing. Preserve this
file with the private state backup. The registrar key only signs enrollment.
If the relay fails, delivery retries until expiry without direct fallback.
To roll back, remove the project override and restore direct credentials
before restarting. Existing registrations remain valid.

Only Home holds the registrar seed. Restart the service after setup. Keep
the origin, keys, device records and private deployment settings out of
source, APK resources, logs and screenshots.

## Additional personal machines

1. Install the Rust server and pair over verified SSH with server access.
   Leave direct Firebase credentials unset on the secondary.
2. Enable **Phone alerts** and open **Settings → Notifications**. Check
   that Home reports **Personal relay** or **Direct push**. Turn on **Use personal relay** only
   under the intended machine. Direct senders retain priority.
3. Check for **Personal relay** and test with the app in the background.
   A status reflects registration at the last check. It cannot confirm
   Android displayed the alert. For **Relay pending**, check both server
   connections, the network route from the secondary and the relay's TLS
   certificate, then use **Retry push**.

The secondary creates an owner-only relay.seed. Android forwards its public
key and a random binding to Home. Home resolves its own registered phone
token and signs a short-lived POST to /v1/enroll. The phone passes the
origin, epoch and a separate encryption secret to the secondary. The
secondary checks /health before pinning relay.json. Its relay.sqlite3 is
separate from push.sqlite3. The secondary submits signed encrypted events
to /v1/events without requiring Home to stay online during delivery.
Retries use a stable delivery ID. Events expire after ten minutes.

Reopen Collie after a Firebase token change. Registrations renew on resume
after a day and expire after 30 days. Turn off the switch while both hosts
are connected to remove the sender and revoke its route. The phone drops
the key locally and retries pending revocations through the original Home.
A disconnected sender's local record can survive until expiry. Changing
Home requires a fresh opt-in. To change a pinned relay, revoke first,
stop the secondary, securely archive its relay files and enroll again.

## Rollback

Turn off secondary routes before rolling back the registrar. If Home uses
the relay, restore direct delivery as described above before removing the
registrar setting. Restore the previous binary with the installer rollback
command if necessary. Keep the phone registry in place. Disable routes on the relay itself for immediate cutoff if
Home is unavailable. The optional live listener displays an ongoing Android
notification whenever push does not cover all connected servers.
