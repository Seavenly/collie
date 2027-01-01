# Collie cleanup goal

The 26 December 2026 audit covered the client, server and platform code.
The starting revision was `369247d` plus the shared segmented control
changes in the working tree. This checklist records the scope of each
change and the evidence used to verify it.

## Client

- [x] **C1. Compute Today inbox results once per render.** In
  `src/today_ui/inbox_view.rs` and `triage_panel.rs`, replace repeated
  scans for the tally, filters, rows and empty state with a borrowed
  `InboxResults`. Normalize the query once. Skip text processing for a
  blank query. Count tags before filtering by the selected tag. Share the
  matcher with keyboard selection. Compare scan counts on a large inbox
  for blank and multi-term queries. Run inbox tests and
  `COLLIE_TODAY_INBOX_PROOF`.
- [x] **C2. Share literal search and highlight mapping.** Move the repeated
  matching in `src/review_ui/diff/find.rs`, `src/chat/index.rs` and
  `src/chat/panels.rs` behind `LiteralQuery::matches` and `first_range`.
  Preserve Review's reusable ASCII buffer, whole-string Unicode lowercase
  and original UTF-8 byte ranges even for partial matches in expanded
  characters. Callers handle trimming and excerpt policy. Test İ, K,
  emoji and literal whitespace. Run Chat and Review search proofs.
- [x] **C3. Centralize cyclic picker navigation.** Give `ListViewport` in
  `src/ui/controls.rs` a typed navigation input and a result for movement,
  activation or consumed input. Migrate Finder, Commands, repositories
  and Review files. Keep identity, scrolling, deferred submission and
  shortcuts such as Ctrl-N/P local. Preserve Archive and worktree pickers'
  distinct clamping or skipping behavior. Exercise empty and unselected
  lists, wrapping, page limits, repeated Enter, focus and resizing in
  picker tests and proofs.

## Server

- [x] **S1. Limit an inbox claim to its agent.** In
  `server/src/launch/resume/inbox.rs`, use one eligibility definition for
  full discovery and an indexed per-agent recheck under the writer lock.
  Keep ordered batch equality, activity, ownership, two observations and
  reservation before Rex I/O. Never retry an ambiguous delivery. Extend
  `notify_once_per_batch_and_recheck_ownership` for multiple agents,
  concurrent new replies and ownership changes. Compare query plans and
  work at 1, 10 and 100 agents.
- [x] **S2. Give decisions one owner.** In `server/src/terminal/decisions.rs`,
  own creation or verification, revision-checked actions and conditional
  delivery updates. Migrate `terminal/pins.rs` and `launch/resume/inbox.rs`.
  Keep CLI and HTTP permissions distinct. Preserve event-key reuse rules,
  ownership, transaction scope, unknown JSON fields and legacy rows without
  delivery markers. Test the transition table and both provider fixtures in
  `server/tests/decisions.py` and `registration.py`. Run the server workspace
  suite and check the agent contract against the shipped skill.

## Client infrastructure and release tools

- [x] **I1. Unify Rex data handshakes.** Put ticket parsing and
  `open_data` in `src/protocol/data.rs`, returning the socket and welcome
  metadata to `src/terminal_stream.rs`, `src/worker/upload.rs` and
  `src/worker/download.rs`. Accept Ping/Pong during negotiation consistently.
  Preserve concurrent terminal authorization and socket opening, terminal
  nonce validation, control keepalives, deadlines, streaming and staging.
  Test rejection, malformed input, early close and Ping/Pong with a fake
  socket. Run disposable Rex preview and catalog typing checks.
- [x] **I2. Centralize passive workspace polling.** In
  `src/server_api/workspaces.rs`, share subscription ownership, data-saver cadence,
  retry, timeout and dirty-flag handling between `src/review.rs` and
  `src/today.rs`. Have a reader accept paused, timed or subscribed mode,
  indicate when to read and record outcomes. Leave visit cancellation,
  historical dates and write receipts in Today. Leave mutations and
  validator resets in Review. Check timers, hiding, outage and recovery
  in `src/server_api/attention_tests.rs` plus the subscription queue tests.
- [x] **I3. Share bounded image decoding.** Give `src/worker/download.rs`,
  `src/terminal/clipboard_image.rs` and `src/chat/markup.rs` named decode
  policies. Generate the 160-pixel thumbnail directly, skipping the
  intermediate preview. Preserve per-caller limits, JPEG orientation,
  PNG originals, full-resolution markup and output sizing. Test oversized,
  malformed, rotated and transparent images, aspect ratios and Chat
  attachments. Compare peak allocation on a large photo.
- [x] **I4. Share Android artifact checks.** Have `scripts/cut_release.py`
  and `scripts/hosted_release.py` use one Python implementation of expected
  APK naming, signed build inspection and manifest version checks that
  returns verified metadata. Preserve isolated signing, local visual checks,
  digest rechecks and publication restrictions. Exercise both paths with
  synthetic artifacts and mocked tools in `scripts/test-cut-release.py`.
  Run `scripts/test-release.py` and `scripts/test-android-feed.py`.
  No live signing or publication is part of this goal.

## Verification on Linux

The final client suite passed 288 tests with 25 opt-in tests skipped by
default. The thumbnail and disposable Rex preview tests also passed when
run explicitly. Desktop proofs used the CPU renderer, including simulated
phone layouts. No physical device, live signing or release was involved.

- C1. On 4,096 entries, the original header, filters, rows and empty state
  visited 16,384 source entries per render. The new implementation visited
  4,096 for both a blank query and `ops FRIDAY`. Both versions returned the
  same tally, badge counts, empty state and ordered row identities. This
  comparison excludes the old extra passes over filtered badge results.
  The Today proof verified filtering and item actions at desktop and
  phone widths.
- C2. Chat search and the Review draft proof passed. The latter found
  a case-insensitive Unicode match outside the horizontal viewport and
  marked the correct side of a split deletion. Unit tests covered expanded
  lowercase characters, emoji and whitespace.
- C3. Picker tests covered empty lists, stale selections, repeated Enter,
  wrapping, paging and viewport changes. The Finder and Commands proof,
  the 1,200-file Review proof and both repository proofs passed. With 323
  repositories the picker mounted 17 rows. The connected repository
  fixture checks the agent sidebar and uses Finder to switch terminals.
- S1. With two queued replies per agent, one claim under an immediate
  transaction took 216, 2,277 and 76,347 SQLite VM instructions at 1, 10
  and 100 agents. The scoped query took 209, 264 and 804 respectively.
  SQLite 3.53.1 used the agent primary key and `questions_agent`. The
  ownership guard still checks other live sessions.
- S1 and S2. All 122 server workspace tests passed, including changed
  ownership, replacement replies and the Claude and Codex fixtures.
  The rebuilt server's `skill` output matched `skills/collie/SKILL.md`.
- I1. The three handshake tests passed along with a disposable Rex preview,
  file upload and image upload. The client-free build now gates Chat's
  attachment type with the same client feature as downloads. The
  48-session, 56-block Rex catalog test recovered the same terminal and
  observed all 24 keys in order. With 22 ms of delay each way, p95 time from key to worker frame
  was 51.1 ms.
- I2. Client tests passed for timer reads, historical dates, explicit
  refresh, hide with a full queue, subscription replacement, outage
  backoff and recovery.
- I3. The ignored `thumbnail_peak_memory` test ran each path in a fresh
  process on a synthetic 4,000 by 3,000 RGBA PNG. Peak resident memory
  dropped from 88,244 to 75,772 KiB. Each path produced a 160 by 120
  thumbnail. The measurement includes the whole process. Both provider
  fixtures passed Chat history, attachment, image export and send checks
  against disposable Rex and Collie Server instances. Image tests covered
  oversized and malformed data, JPEG rotation, transparency and sizing.
- I4. All 25 checks passed across the release coordinator, offline
  release and Android feed suites. They used synthetic credentials,
  mocked signing tools and loopback transfers.
