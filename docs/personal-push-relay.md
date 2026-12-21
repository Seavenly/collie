# Personal push relay plan

Proposed only. The [current Android setup](../android/PUSH.md) still uses direct
FCM delivery from each HQ. The goal is to set up one sender at home and enroll
additional personal machines during normal pairing.

## 1. Configure the home server once

Run a standalone relay under a separate service identity with a small persistent
SQLite volume and a dedicated Firebase sender credential. Keep the real HTTPS
origin in private runtime configuration outside the checkout. Use
`https://push.example.invalid` in examples. Keep the origin, credentials and
phone registrations out of source, APK resources, screenshots and diagnostics.
Treat the public hostname as discoverable.

Expose only the submission endpoint through the existing reverse proxy. Limit
request sizes, request rates and timeouts there. Keep registration, token
rotation and revocation private via the home HQ over the existing authenticated
SSH connection. Keep Rex and HQ bound to their current private interfaces.
The relay must accept only a fixed data-only envelope. It chooses the FCM
destination from its own records and never accepts arbitrary Firebase messages.

## 2. Pair personal machines

1. The phone registers its current FCM token through the trusted home HQ. The
   phone learns the public relay origin from that private configuration.
2. During Add server, show a per-server **Use personal relay** choice. Require
   explicit enrollment for each machine. Leave existing direct senders intact
   and never enroll unrelated or work machines automatically.
3. The new HQ generates a signing key locally. The phone binds its public key
   to a single device route via home HQ, then gives the new HQ the relay
   origin, route and its own per-server encryption binding over verified SSH.
   Only the relay needs the Firebase sender credential. The new HQ needs
   outbound HTTPS access to the relay, even while the phone sleeps.
4. Verify reachability and authorization during setup. If home HQ is offline,
   keep the terminal usable, show pending enrollment and retry on reconnect.
   Rotate the phone token centrally without re-pairing each machine.

## 3. Deliver and recover

HQ encrypts the existing event locally and signs the submission, including the
route, expiry and unique event ID. The relay checks authorization, freshness,
size and replay protection before forwarding. The phone verifies the binding
and deduplicates events before display. Log aggregate outcomes only.

Give each server independent alert health. A failed registration must leave
healthy registrations intact. Never silently start a persistent listener or
switch relay. Offer the listener only by explicit choice. Retry transient
failures with bounded backoff until the existing ten-minute expiry. Keep the
in-app inbox available for missed events. Removing a server immediately blocks
its binding locally. Show remote revocation as pending until acknowledged.

## 4. Roll out and verify

- Start with one secondary personal HQ. Keep the existing home sender on
  direct delivery. Ensure each event has just one delivery path.
- Test unknown senders, wrong routes, duplicate and expired events, revoked
  keys, token refresh, relay downtime, restart and recovery. Verify the public
  proxy cannot reach registration, management or terminal endpoints.
- Check that the repository, build output and logs contain no real relay
  configuration. Verify an unenrolled HQ sends nothing to the relay.
- On a locked phone using cellular data, confirm one alert per event, correct
  server navigation and no persistent listener. Check that a failing host
  leaves other notifications working. Distinguish FCM acceptance from actual
  display on the phone.
- Roll back by disabling the route and explicitly restoring direct push on
  hosts with sender credentials. Leave other hosts on in-app alerts.
