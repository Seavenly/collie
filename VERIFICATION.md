# Collie verification

Use [the component gallery](DESIGN.md), [client measurements](README.md#repeatable-client-measurements)
and [Android parity matrix](android/PARITY.md) to repeat the checks. The
[Collie report](collie://report/af31f177b5dbda54895afd396901ee23118d0e37a26806f6)
has the native captures and interactive comparisons.

## Workspace navigation

Run the demo proofs with a disposable home and a local desktop build.

```sh
for proof in TAB_COUNTS FOLDED_TERMINAL RESPONSIVE; do
    env HOME="$(mktemp -d)" COLLIE_DEMO=1 "COLLIE_${proof}_PROOF=1" \
        target/debug/collie-desktop --proof artifacts/navigation
done
```

With the keyboard visible and the folded composer collapsed, swipe the
shortcut strip inward from each edge. Check `folded-keys-scrolled.png`.
The keys should move while both drawers stay closed and the draft keeps
focus. Verify that edge swipes on the terminal still open the drawers.

Check the top bar in `tab-counts-*.png` and `workspace-docked.png`. The tabs
should stay visible with the left panel hidden. Below the docking width,
check that the tabs sit directly under the left drawer title in all four
workspaces, with the divider below them.

## Segmented control motion

Run the touch proof with a disposable home and the live server check with Rex on PATH.

```sh
HOME="$(mktemp -d)" COLLIE_DEMO=1 COLLIE_DRAWER_MOTION_PROOF=1 target/debug/collie-desktop --proof artifacts/drawer-motion
python3 scripts/test-multi-server.py target/debug/collie-desktop artifacts/server-motion --motion
```

Inspect the `slide-*.png` frames. On the first tap in Details and when switching
servers or providers in New Agent, the underline should stay level and centered
under the moving fill. The dialog should stay in place even if only one host
has existing spaces. With Reduce Motion enabled the selection lands immediately.

## Flock spaces

With Rex on PATH, run both checks against a local build. Each uses disposable
Rex state. The first captures the sidebar and Sessions drawer under
`artifacts/terminal-spaces`.

```sh
cargo build --locked --bin collie-desktop
python3 scripts/test-terminal-exit.py target/debug/collie-desktop --spaces
python3 scripts/test-terminal-exit.py target/debug/collie-desktop --tab-scope
```

Check the active agent and shortcut numbers while selecting multiple Spaces.
Verify that attention outside the filter stays discoverable, background moves
preserve focus, and a split moves together with its active pane intact.
Inspect `phone-custom.png` for a plain default Space, inline custom pills and
a second line only for task state. In `agents.png` and `phone-custom.png`,
check that the New Agent icons precede Space pills and titles, with distinct
status marks. Check both providers’ `live.png` Chat captures for the same
icon before the header title. Inspect `launch-providers.png` and
`launch-providers-light.png` for orange Claude and green Codex icons
on both the selected and unselected segments. In `wide-shell.png`, check that expanding
Terminals leaves the split visible without a top tab strip. Verify the
default survives reordering and restart, and that compact shell tabs still
support keyboard navigation and reordering.

Use `--spaces` to check rename, cancel, protected and untracked Spaces, and
empty and shell-only removal. For tracked agents run the following with a
matching server build and disposable provider fixtures.

```sh
COLLIE_TEST_REMOVE_SPACE=1 COLLIE_TEST_SERVER="$PWD/server/target/debug/collie-server" \
  python3 scripts/test-server-sessions.py target/debug/collie-desktop
```

With the same server build, verify provisioning on empty and populated hosts,
reuse of both `default` and `Default`, and stable ownership after renaming and restarting.

```sh
for mode in fresh existing reuse legacy; do
  COLLIE_TEST_DEFAULT_SPACE="$mode" COLLIE_TEST_SERVER="$PWD/server/target/debug/collie-server" \
    python3 scripts/test-server-sessions.py
done
```

Inspect `artifacts/remove-space/default-launch.png` for the unfiltered agent
destination and `artifacts/remove-space/remove-mixed.png` for removal. A stale conversation must
leave the shell running. Successful removal should archive the conversation,
stop the shell and allow resume into the same server’s default Space.

## Server health

Use a disposable server and the demo registry. Run the following through
the build guard after building both binaries.

```sh
python3 scripts/test-health.py server/target/debug/collie-server
cargo test --locked --manifest-path server/Cargo.toml --lib health::tests:: -- --ignored --nocapture
HOME="$captures/home" COLLIE_DEMO=1 COLLIE_SERVER_UI_PROOF=1 target/debug/collie-desktop --proof "$captures/servers"
bash scripts/test-android-alert-delivery.sh
bash scripts/test-android-push.sh
```

Check health-desktop.png and health-270, health-390 and health-760 with
and without selection. All plots share one time axis. A missing interval
must remain blank, a spike must survive aggregation, and vertical scroll
must still reach the bottom. Check keyboard selection, a server switch
while a request is pending, a legacy 404, a dropped connection, app
backgrounding and manual refresh in Data Saver. With the panel closed
there should be no periodic health requests. Expand processes, wait for
two samples and check that other users, arguments and paths stay private.

The ignored replay inserts 31 days of synthetic five-second samples into
the production SQLite store. It tests expiration and the 721-point bound.
On the development Linux VM a debug run used 4,739,072 bytes including
the WAL and returned 721 monthly points in about 33 ms. The compact
monthly JSON was 97,891 bytes and 26,464 bytes with fast gzip. These are
fixture measurements, excluding transport overhead. The separate sampler
benchmark ran 1,000 back-to-back native Linux probes with recording enabled
and averaged 105 microseconds of elapsed time per tick on the same VM.
This excludes process listing, queries, scheduling delays and push delivery.

Validate native counters on Apple Silicon and Linux. For device testing use
two servers, one with direct push and one with personal relay. Opt in on
one device only, check one notification per sustained incident, expiry,
recovery, restart and opt-out. Verify the tap opens the matching host and
leaves completion notifications alone. Use simulated counters to exercise
thresholds without exhausting a real machine.

## Native Chat

Run the server workspace suite and the client library tests. With Rex on
PATH, build both binaries and run these checks with paths to the local builds.
Use a temporary directory for the captures and demo home.

```sh
cargo test --locked --manifest-path server/Cargo.toml --workspace
cargo test --locked --lib
cargo build --locked --bin collie-desktop
cargo build --locked --manifest-path server/Cargo.toml --bin collie-server
captures=$(mktemp -d)
mkdir "$captures/home"
HOME="$captures/home" COLLIE_DEMO=1 COLLIE_CHAT_PROOF=1 \
  target/debug/collie-desktop --proof "$captures/demo"
python3 scripts/test-chat.py target/debug/collie-desktop server/target/debug/collie-server "$captures/live"
```

Inspect the `demo/chat-status-*.png` captures. The model, effort and context
use should stay on one line above the draft, ending at Send, at every width.
On touch layouts the draft handle stays centered.
Context use turns amber from 90%, and an unknown limit shows only tokens.

Inspect `demo/chat-retro-menu.png` at phone width. Both commands should
fit, and choosing one should leave an editable draft. The live Chat
fixture submits both requests to a recording terminal and checks the
provider transcript acknowledgment. The server's `decision_inbox_round_trip`
exercises private drafts, session scope, the bundled retro example,
history, stale choices and reverts for both providers. Run
`python3 scripts/test-journal-summary.py` for the optional journal mode.

Inspect `demo/chat-commands.png` and both providers’ `skill-menu.png`
captures. Check the highlighted match, keyboard clearance, truncation and
touch targets. The live fixture uses isolated provider executables and a
recording terminal to check discovery and selection without sending a draft.

Inspect `claude/model-menu.png` and each provider’s `model.png`,
`effort.png` and `model-applying.png`. Check that the dialog fits its
contents over the conversation, the selected segments remain legible, and
Apply stays in the footer. Inspect each provider’s `model-versions.png` and
the narrow phone dropdown in `claude/model-overflow.png`. Check that Default
comes first and each model the fixture provider lists has its own row.
Selecting a model should collapse the list and leave effort in the same
dialog. Compare the open and closed captures. The menu should align with the
field, float over the effort controls and have a distinct fill and visible
outline on all four sides. Opening it must preserve the dialog bounds. Escape
or a tap outside the menu should return to the dialog without applying a
change. The fixture opens the picker through the Chat menu with a draft for
Claude and through `/model` for Codex. Its provider stubs list their models
when Collie Server probes them. Apply restarts the conversation. The fixture
checks that the provider resumed with the chosen model and effort flags, that
the choice was saved, and that the Claude draft moved to the new terminal.
When the host has managed Claude settings that disable the probe, inspect
`claude/model-unavailable.png` instead. `python3 scripts/test-server-sessions.py`
also checks the catalog, a refused effort level and the relaunch flags for
both providers. On an idle live task, choose another model, select Apply and
check that the restarted provider reports that model before you send another
message.

### Chat network regression checks

The server workspace suite verifies that both provider formats return identical
full results on demand, keep failures visible and wake on a complete append.
Look for the compressed JSON byte counts for eight source excerpts, compact
results and an unchanged conversation. These exclude headers and SSH.
The client suite checks selection changes and stale connection epochs,
including when no grid has been received.

Run the loopback SSH comparison with a disposable Rex process and the
Android compression preference. The test prints both directions after a
warm attach, during redraws and after reopening Terminal. It requires a
quiet visit to stay attached and sustained output to save at least half
including reattachment. A burst can already be buffered when Chat pauses.

```sh
cargo test --locked --lib chat_preview_traffic -- --ignored --nocapture
```

Three local Linux runs using delayed SSH compression measured the following
median Rex preview bytes. Each workload rewrote the same terminal area
with source text. The paced run slept 60 ms between 32 KiB writes. The
test shortens the grace period to 100 ms and starts after it elapses.

| Output | Terminal live | Chat hidden stream | Chat including return |
| --- | ---: | ---: | ---: |
| Paced | 177,872 | 18,344 | 21,892 |
| Burst | 177,640 | 76,480 | 80,000 |

In a separate server test, eight successful source reads used 6,050 bytes
of compressed JSON for Codex and 6,046 for Claude. Compact pages used
1,813 and 1,812 bytes respectively. Revalidating an unchanged cursor used
127 bytes in either format. These figures omit the initial connection,
other app traffic, image downloads and subsequent detail requests.

For a device comparison, use **Settings → Data usage**. Start a fresh
measurement for Terminal, Chat and Chat followed by a return to Terminal.
Repeat the same task and compare Rex, Collie Server and Android totals over
equal intervals. Include a quiet turn, repeated output and a reconnect.
Confirm Stop, attachments, approvals and a new message work with Data saver
on and off. Loopback measurements do not represent carrier billing.

### Chat layout and interaction

Inspect `chat-trail-{plan,setup}-{1380,390,256}.png`. Both bars should
align with the composer before and after approval. The pending plan’s sidebar icon replaces the second line and
opens the same plan without approving it. Compare `feature-invitation-*.png`
and `feature-description-*.png` at desktop, short and cover widths. Check
that host commands and criteria remain visible in the collapsed view,
the full description expands in place, and the outlined Dismiss and filled
Approve actions stay equal in size and clear of the scrolling content.

Check the narrow and wide table captures for distinct rows, including
wrapped cells. Compare `chat-table-start.png` and `chat-table-end.png`.
A sideways swipe across a row should reveal the entire last column without
moving the transcript. On a phone, also swipe vertically over the table
to scroll Chat. Check the inset decision bar at cover, phone and desktop
widths. One tap opens the decision editor. Selecting an option leaves the
field empty. Type context, switch options, then tap again to clear the
selection. Close and reopen to verify that the choice and text survive
independently. Confirm that Ask sends only the typed question. Check the second-opinion destination
picker as well. Neither flow should send automatically.
Compare reading-before and reading-restored after switching to Terminal.
Inspect the five-image strip and the arrow and ellipse in markup.png. Test
Data Saver with a fresh visit. On Android, share a URL and multiple files
from another app on cold and warm starts. Cancel, retry and verify only
the selected task receives a draft. Check that HTML still opens directly.

Inspect `chat-before-registration.png` for the first-message composer.
In a fresh Collie-launched Codex task with no initial prompt, send from
Chat. Confirm the message appears once after registration and the view
stays in Chat. A plain shell named Codex must not enable this action.

Inspect `chat-jump-bottom.png`, `chat-jump-answer.png` and
`chat-jump-prompt.png`. Verify the last line clears the buttons, the
response jump aligns the first line, and the compaction divider stays
visible with its prompt. Check both providers for a prompt outside the
loaded window and a return to the latest reply.

The Chat proof drags up from the live end until older messages load.
Check `chat-after-older.png` for the same recent messages. The proof checks
the top row on each frame and continues the drag after the page arrives.
Recheck `scripts/patches/rune-touch-anchor.patch` when upgrading Rune.

Inspect the demo captures `chat-tools-256.png`, `chat-tools-412.png`,
`chat-tools-1380.png` and `chat-tool-detail.png`. Repeated reads and searches
should share one row. A failed command and an unmatched call stay separate.
Check for transparent rows, a layers icon on groups and operation icons
on single calls. Only expanded details should have a shaded background.
Nested Codex listings should appear alongside the generic call count.
Opaque calls should show their script only after expansion. Check that Find
reveals the matching output even with tools hidden.
The demo checks that tapping a relative Markdown link and an absolute file URI
opens the same path on the active agent’s Rex host.

The live check uses disposable Rex and Collie Server instances, synthetic
provider records and a recording process. Check both providers for history,
image decode, a historical subagent result and a jump back more than
300 messages. The live fixture temporarily detaches the Collie Server worker while
opening a result, returning to Latest and paging backward. Retry must reach
the intended page each time. A failed Latest must preserve the current
passage. Save a message, return to Latest and check that Saved displays
its excerpt without shifting the current page. Sending the same prompt from history must return to the
live end, acknowledge only the new prompt and show one response before
returning to Rex. The server suite also exercises live permission
hooks against mismatched IDs, repeat answers and handoff to Terminal.
Use the screenshot in the file reader to double-tap away from the center,
pan, restore fit and pinch. Verify that the toolbar stays fixed, the image
remains clipped to the viewport and the terminal font size is unchanged.
Check a remote APK larger than 8 MiB with the live Chat fixture. Cancel the
save picker, reopen it and compare the saved bytes with the original. Check
that Markdown and PNG links open directly in Preview, even with a Download
label. Check that the heading renders without Markdown markers and the
entire portrait image fits below one toolbar with no clipped bottom edge.
On Android and macOS, tap a Chat file link to a standalone HTML gallery
larger than 256 KiB and smaller than 8 MiB. Check the embedded screenshots,
expand a group, refresh, download, and return to the same conversation.
Run `scripts/test-component-gallery.py` with Chromium and the gallery to
exercise both the script-free and interactive layouts.
Use the download icon in each preview, cancel once, then save and
compare the bytes with the original.
Compare the same reply in each `chat-color-*.png` capture. Check emphasis,
headings, file paths, commands, fenced code, diff signs and underlined links.
Inspect phone, narrow, keyboard, fold and wide captures. Long-press and
right-click messages to check Quote, Copy and Save. Verify published reports
appear only on request and closing the preview restores the conversation.
Check the activity ring at the conversation tail with reduced motion.
Verify that Stop occupies the Send slot only for an empty working draft,
Return cannot trigger it and one tap delivers Escape. Check the handle
with and without context data. Long-press a response, choose Select text,
move a handle, then verify Quote preserves the draft and Copy uses only
the selected passage.
Verify five images share one row. Open the first, advance and close.
Preview a draft thumbnail and remove it without changing the composer text.
Select two images together with a typed prompt. Check both thumbnails in
`picked-together.png` and verify the draft text stays intact. Open the first
sent thumbnail and compare both files in picker order with the originals.
Check that an approval returns to Terminal with the draft intact. Inspect saved messages,
search excerpts, changes, activity and the one-time permission panel.
Open an archived chat without resuming it. Check that the composer and
live actions are absent. Verify completion routing, bookmarks and reading
position across a task switch and app restart.

On a device, change folds mid-draft, background and resume during a turn,
scroll back across several pages and jump to Latest. Check selection, links,
a disconnected host, a replaced transcript and switching between hosts
with identically named tasks. Verify that an outstanding permission prompt
receives no text from Chat and that a stale retry cannot cross tasks.
The Codex fixture keeps an asynchronous question open across actual sends.
Verify that a simultaneous synchronous prompt takes precedence. Check the
image row with one, three, five and eight attachments. Buttons should fill
the row evenly and scroll when needed. Check image-only sends while the
fixture withholds acknowledgement, then verify the caption and thumbnail
after acknowledgement. Reopen Chat for Codex and Claude. Both captioned
and image-only uploads should load thumbnails without a tap and open full
screen when tapped. A later literal reference must remain readable.
Inspect `unconfirmed-retry.png` for both providers. The fixture leaves
Chat after Rex accepts a message with no matching transcript entry.
Reopening must preserve the draft and require an explicit choice before
sending again. Check that Keep draft leaves the text unchanged.

## 0.2.208 - Fold sizing, task actions and background reads

The signed ARM64 and x86_64 builds use code 210 and the previous
certificate. The second gallery run matched all 109 reviewed views.
The report gallery loads the full set at widths from 195 to 1080 CSS
pixels. On a narrow display use Prev and Next within a group, or
choose 1:1 to inspect the original image. Escape returns to Fit.

### Terminal and account limits

The Android 16 x86_64 emulator accepted the 0.2.208 update over 0.2.207
after the emulator system server recovered from a restart. The launch
test cleared the test app’s data and used a private Rex session with
synthetic Collie Server responses. At density 160, switching from 412 × 800 to
932 × 650 sent 49 × 32 and 83 × 18 directly to the shell. The previous
build briefly sent 105 × 18 in between. Tapping Details gave 51 × 18.
Usage made one request and displayed the sample account with 62% left.
System bars can still change the row count. These are simulated display
sizes, with no physical hinge or vendor keyboard.

- Run `python3 scripts/test-terminal-exit.py target/debug/collie-desktop --unfold`.
  The disposable shell records every window change. On Linux the first
  unfold sent 57, 104 and 83 columns. The fixed sequence was 57, 83, 77,
  83, 51, 83 and 57 across the cover, inner display, narrower window,
  restored width, Details, dismissal and refold. Five consecutive runs
  passed. The test compares column changes with the settled layouts so
  a transient, incorrect width fails even when the last frame looks right.
- Run `python3 scripts/test-usage.py target/debug/collie-desktop artifacts/usage`.
  The first account response used to move Close by 137 points on the
  cover. The proof checks its bounds on load and refresh, captures a
  195-point view and checks both providers, an expired limit, the keyboard,
  the unfolded panel and Commands. The gallery also covers opening Usage
  when the host has only Rex and offers Connection details.
- The gallery includes two sizes of visible task controls. Page and link
  actions on touch used to require a hover or a 20-point target. Test
  the target sizes at 412 and 256 points. At 256, check Copy, missing-file
  guidance and long titles. After resizing to 142, 176 and 294 points,
  a second tap at the same position cancels removal. These checks use disposable examples.

### Launch and Today

- Run `python3 scripts/test-today.py target/debug/collie-desktop artifacts/today`.
  Check the full date and day arrows, direct Terminal at 360 points,
  narrow source notes with the keyboard, and Undo with Return. After
  undoing a triage change the restored item must regain keyboard focus.
- Use `COLLIE_TEST_ARCHIVE_RESUME_FOCUS=phone` with
  `python3 scripts/test-server-sessions.py target/debug/collie-desktop`. Repeat with
  `1`, `archive`, `finder` and `find`. All five modes passed with both
  providers in isolated Linux process and network namespaces. Running
  this on a host with unrelated Codex processes can correctly prevent
  resume. Keep the production guard enabled.
- Run `python3 scripts/test-server-sessions.py target/debug/collie-desktop` with
  `COLLIE_TEST_DEFAULT_CONFIG=1`, with `COLLIE_TEST_ARCHIVE_CONFIG=1`, and
  with both. A conversation in the default provider directory must resume
  with `CLAUDE_CONFIG_DIR` and `CODEX_HOME` unset, even when Rex names
  another directory: Claude Code reads the user's MCP servers from
  `~/.claude.json` only while the variable is unset. A conversation in any
  other directory must resume with that directory named.
  On Linux, all three combinations passed the Claude and Codex resume
  checks with `COLLIE_TEST_SERVER` pointing to the Rust server built from
  `91101904` in isolated process and network namespaces. The desktop debug
  build repeated the existing Rune `on_key` warning during archive scrolling.

### Mobile data

With 24 synthetic Rex sessions on API 24, the alert service's own reader
transferred 74,720 bytes for ten idle checks, down from 282,000. Five
foreground reads, each with one changing terminal, transferred 96,721 bytes
instead of 376,050. Ten idle foreground checks were unchanged at 168,136.
These are bidirectional WebSocket totals before SSH on Linux, with warm
connections and 2.03 seconds between polls. They exclude terminal screens,
Collie Server, compression and cellular overhead. The periodic full check remains
necessary for changes with no event. A dropped event followed by a later
change recovered on the next check in both scopes.

A separate Linux exercise ran the catalog loop on one connection through
foreground, hidden alerts and resume. The fixture accepted one connection
and removed the listener. An in-flight hidden result stayed separate while
the resumed workspace matched a fresh read, including changed windows and
directories. With one targeted update in each interval, full reads were
still due after 10 seconds normally and 30 seconds with Data saver.

The alert policy needs both the saved preference and current Android
permission. The Rust lease test covers revoke and regrant. An isolated
JVM exercise with synthetic Activities checked the JNI callbacks across
a handoff, a late detach and permission changes. In a separate timeout
simulation, the old service tried one new SSH connection after alerts
were disabled or its owner changed. Both counts fell to zero while the
authorized path made one attempt. Requests already underway can finish.

### Android 16 background checks

On the x86_64 emulator, keep the saved Phone alerts preference enabled.
With a single idle shell, a synthetic attention endpoint and the launcher
in front, compare 40-second windows after the app settles. Count attention
requests on the server and bytes in both directions on a loopback relay
between the emulator and SSH.

| Notification permission | Attention requests | SSH bytes |
| --- | ---: | ---: |
| Denied | 0 | 588 |
| Granted | 10 | 18,280 |
| Revoked again | 0 | 544 |

The service ran in the foreground during the granted check. There were
no new SSH connections during any measured window. Bringing the app back
resumed reads after each denial. Existing connections still carry traffic.
This fixture does not measure carrier billing or all traffic on the device.

### Remaining checks

- Check a physical Fold with the vendor keyboard, system navigation
  modes, a live account and actual mobile data counters. The emulator
  changes display size without a hinge sensor.
- `python3 scripts/test-terminal-exit.py target/debug/collie-desktop --floating-controls`
  passed the live-layer checks. Rune also logged an `on_key` view commit
  on six of six scroll frames in the debug build. Profile the handler
  before deciding which updates can skip rebuilding the view. This
  warning does not establish how many frames a phone drops.
- `git diff --check` passed. `cargo fmt --check` reported existing
  differences in `src/terminal_screen.rs` and
  `src/terminal_screen/scroll_edge.rs`. Neither changed in this work.

## 0.2.207 - Editing, workspace navigation and mobile traffic

The gallery now has 105 captures. The second run matched the reviewed
images, including short and wide connection panels, the search handoff
from Tasks to Commands and two notification searches.

### Input and focus

- Run `python3 scripts/test-foldable.py target/debug/collie-desktop artifacts/fold`.
  A pasted 26-line draft put the cursor 37 points below the editor after
  opening Keys and 171 below it after collapsing. The proof follows the
  active line through expansion, collapse, Keys and keyboard transitions.
  It also moves to the middle of the draft, keeps Japanese composition
  active over three sizes, and commits it once. Very short windows can
  shrink the shortcut strip to keep the editor and Send reachable.
- Build Collie Server, then run
  `python3 scripts/test-usage.py target/debug/collie-desktop artifacts/usage`.
  Loopback fixtures stand in for Claude's usage API and ChatGPT's thread
  estimates, with throwaway logins and sample allowances. The personal
  Codex fixture shows the account chart with no session estimates in
  `personal-agent-usage.png`. It checks that Refresh updates today's total
  and that switching to the local thread counter counts each increase once.
  The proof checks monthly spend in dollars and credits, price reuse
  and exclusion of tokens and request IDs from the response. A fake
  Claude CLI checks that expired tokens stay off the wire. When status
  reports a login but leaves the token expired, the fixture requires a
  single safe-mode startup with empty input and session persistence off.
  It checks one retry with a new token after HTTP 401, retention of the
  last reading offline and a sign-in warning after confirmed sign-out.
  The fixture serves a stale 99%
  quota, active five-hour windows and a weekly limit. The dialog hides the expired percentage and shows
  remaining capacity and reset times. A separate timed run let an active
  limit expire with the dialog open. It disappeared on the local tick.
- `COLLIE_STATUS_MOTION_PROOF=1` in demo mode covers notification
  search across 60 entries. It tests title and body matching, History,
  Back, plain text entry and the unavailable bulk dismissal. Set
  `COLLIE_TEST_NOTIFICATION_SCALE=1` for the 200-card session fixture.
- The live PTY test still measured 57 × 34 on the cover, 83 × 21 on the
  inner display, 51 × 8 with Details and the keyboard open, and 57 × 34
  after folding. These are Rune layout tests on Linux.

### Smaller workspaces

- Today tests touch selection and switching on 280, 320, 390 and 412
  point windows. On a 390 × 430 window the last expanded item used to
  leave its actions offscreen. The test now checks they scroll into view.
- With `COLLIE_TEST_REVIEW_READING=1`, the Review fixture exercises a
  patch search across a hinge with the keyboard open. At 320 points the
  query grew from 16 to 186 points and the selected line stays visible.
  The desktop check covers W to wrap and Escape to restore patch focus.
- With `COLLIE_TEST_EPIC_PHONE=1`, the Epic fixture checks touch access
  to completed stories, locating a selection and refreshing. The graph
  shows a full 75-point card at 640 × 320 and 125% scale. The initial
  layout showed 15 points. A 256-point pane keeps all four workspace
  tabs at least 44 points tall by using two rows.

### Mobile traffic

A local encrypted relay counted downstream bytes through the Android
SSH library on Linux. Both runs used delayed SSH compression, the same
client and 18,000 synthetic archive entries. The only difference was
the server. The initial read includes a failure on page seven followed
by a retry. Later rows measure one change at a time.

| Operation | Previous Collie Server | Updated Collie Server |
| --- | ---: | ---: |
| Load and retry | 2,008,642 | 1,429,862 |
| Rename | 1,849,780 | 46,324 |
| Hide | 1,850,764 | 20,464 |
| Resume | 1,851,544 | 20,456 |
| Add | 1,850,608 | 20,568 |
| Total | 9,411,338 | 1,537,674 |

The 83.7% reduction applies to this sequence. Carrier traffic, uplink,
phone CPU and battery were outside the measurement. A matching host is
needed for page revalidation and gzip. `python3 scripts/test-server-attention.py`
covers authentication, older clients, compression and sparse pages.
Worker tests reproduce an archive arriving ahead of its corresponding
live revision, an interrupted page and a newer revision arriving during
a read. A stale result cannot replace the visible archive.

## 0.2.206 - Fold continuity, terminal input and smaller downloads

### Cover and inner display

The live Rex proof reproduced two issues. An unowned preview kept the
previous 80 × 24 grid even after the terminal pane changed size. An
unexpanded draft switched to the inline desktop controls. To repeat
the check, run `python3 scripts/test-terminal-exit.py target/debug/collie-desktop --unfold`.
The final test leaves a 59 × 29 grid behind, releases the other client's
lease and asks the foreground view to fit it before any input. The PTY
program prints its dimensions on resize. Assertions compare that output,
the Rex frame and the space measured by Rune. Ten consecutive reruns
with fresh sessions matched the reference at all nine steps, including
the terminal size, focus, ownership and presence of the docked editor.

| Window in points | Keyboard | Columns | Rows |
| --- | ---: | ---: | ---: |
| 476 × 800 | 0 | 57 | 34 |
| 932 × 650 | 0 | 83 | 21 |
| 932 × 650 | 286 | 83 | 8 |
| 720 × 650 | 0 | 77 | 21 |
| 932 × 650 | 0 | 83 | 21 |
| 932 × 650 with Details | 0 | 51 | 21 |
| 932 × 650 with Details | 286 | 51 | 8 |
| 932 × 650 after closing Details | 0 | 83 | 21 |
| 476 × 800 | 0 | 57 | 34 |

- The same composer stays docked through the sequence. In the short
  inner-screen case it initially left four rows. Moving shell actions
  inline and reclaiming an empty footer restored four more.
- The shared viewport test exercises panning, a manual fit, background
  focus, a second client and the return from Epic. The IME tests also
  check the selected terminal, composition, saved drafts and restart.
- The Usage fixture renders simulated Codex and Claude accounts from
  folded Details, docked Details and Commands. It checks the authorized
  Collie Server response, usage percentages and reset times.
- The motion proof sampled 357 frames around Keys, including reversals,
  an expanded draft, the inner display and reduced motion. Finder →
  Commands held the backdrop at full strength for 14 frames. Before the
  change the first frame dropped to 22%. The input stayed focused.
- On a 360-point screen, switching Data saver displaced Refresh by 15
  points. The final vertical displacement was zero at 360 and 540 points.
  The 12-point switch transition finished immediately under reduced
  motion. Start, Clear and Refresh kept their positions at four widths.
- The search fixture checks an actual Rex terminal with 400 lines. Up
  now selects line 190 from line 371 and Down returns to 371. The test
  waits for the resized PTY before checking the visible match. The
  original draft survives Done and Android Back.
- The cleanup fixture checks the full worktree path, the extra decision
  for an uncertain task and confirmation at 256 points. The Collie Server checks
  cover replaced terminals, later assignments, failed steps and recovery.

### Data and releases

Before publishing, run the release and recovery checks with disposable state.

```sh
python3 scripts/test-release.py
python3 scripts/test-cut-release.py
python3 scripts/test-client-update.py
python3 scripts/test-dev-install.py
python3 scripts/test-retry-release.py
cargo test --locked --lib updates::
cargo test --locked --lib updates::catalog::tests::live_discovery -- --ignored --nocapture
```

The last check reads public GitHub and Rex metadata. On a clean main checkout,
use `scripts/release.sh all --dry-run` to check the planned tags. Inspect
Settings → Updates, each server’s Updates page and the confirmation on a
narrow screen. Check the Settings badge, channel selection and batch host list.
At 430 × 620, check that all five current versions and their checkmarks
fit without scrolling. Run `target/debug/collie-desktop --build-revision` and
`collie build-revision`: a local build prints `local COMMIT` and
Updates shows "Local build" with no checkmark. Builds with
`COLLIE_RELEASE_REVISION` print `release COMMIT` and show the checkmark
only for the published commit. Compare the dialog and both host positions while
loading, after a failed check and when current. Check that the Android
button shows the smaller signed transfer size when gzip is available.
Verify rollback from the server’s overflow menu,
that Back cancels the review, and
that retrying one host leaves a ready peer actionable. Verify the APK size,
download cancellation, saved-file reuse and Android installation consent.
Confirm a busy or offline peer does not block a ready server and a failed
health check prevents the next restart. Verify changed frames before
regenerating the reviewed set as described in [the release
guide](docs/releases.md). Test interruption and rollback with a disposable
managed server. Verify that Rex stays online.


`python3 scripts/measure-client.py --feeds` compares the same authenticated
loopback requests with and without revalidation. Each row uses a fresh
client, one initial fetch and unchanged responses at the usual foreground
check count for a minute. HTTP totals include request and response headers.

| Fixture | Checks | Full bytes | Conditional bytes |
| --- | ---: | ---: | ---: |
| Live attention | 60 | 1,746,000 | 56,004 |
| Review | 30 | 980,490 | 45,501 |
| Today | 4 | 69,168 | 18,615 |

These numbers exclude SSH overhead. The savings require a matching Collie Server
host. Data saver also lowers passive check frequency with a legacy host.
The local JNI checks cover unavailable counters, 64-bit byte counts and
Activity replacement. The UI fixture displays a synthetic 400.0 KB change
over 3m 30s after closing and reopening settings.

### Shared UI and recovery

Run `python3 scripts/test-foldable.py target/debug/collie-desktop artifacts/foldable`
to combine the motion, terminal, Usage and input recovery checks. The suite
uses a temporary profile and discards inherited session and test selectors.

- In the zoom test, the last theme could fall outside the menu at 125%.
  The popup now fits within the visible overlay, including the space above
  the keyboard. All seven options were visible. Selection, Escape and
  relaunch passed.
- A full input queue retried the latest size. Held and missing receipts
  kept the unsent draft available for review. The terminal also accepted
  typing during delayed divider, tab order and transfer replies.
- The Android client library passed 134 tests plus three opt-in tests
  run separately. The integration suites recorded 85 passes for Collie Server
  sessions, 52 for Review, 27 for Today and 25 for Epic. Rune still logged
  two debug diagnostics during keyboard navigation in the Collie Server suite.
- Three runs of 500 rounds covered 18,000 layouts at three sizes across
  four workspaces on the Linux build host. The highest p95 was 5.03 ms
  in Command. No layout exceeded 16.67 ms. Resident memory was unchanged
  between warm and final samples in each run. This measures CPU layout
  time only and excludes Android presentation, startup and the network.

For the terminal, the same host ran `scripts/test-terminal-exit.py` with
the following options and a disposable local Rex server. These measurements
exclude display latency and the mobile network.

| Mode | Observation | Median | p95 |
| --- | --- | ---: | ---: |
| `--render-cost` | 101 × 34 stationary grid | 2.30 ms | 2.72 ms |
| `--render-cost` | Changed frame | 5.28 ms | 6.74 ms |
| `--render-cost` | Live key to frame | 18.09 ms | 19.67 ms |
| `--paced-echo` | 48 keypresses with 6 ms program delay | 13.54 ms | 15.46 ms |

All 70 ordinary keys took the input-only path. In `--touch-latency`,
the median interval from move to viewport publication was 3.66 ms and
the 90th percentile was 3.94 ms. Trackpad momentum and touch flicks
remained scoped to their terminal.

### Signed build and availability

The ARM64 and x86_64 packages reported 0.2.206, code 208, and matched
the 0.2.205 signing certificate. All 92 shared gallery images matched
the reviewed baseline. The simulated Fold suite also passed with
conflicting inherited proof selectors.

The live loopback manifest offered code 208. The Kotlin transfer check
read 51,925,701 bytes over the original path and 24,131,363 bytes over
the compressed path. Both yielded the exact same signed ARM64 APK.
This saves 53.5% for a client that supports compression. The upgrade
from 0.2.205 still uses the original path. Cancellation, retry and
corrupt downloads were checked separately with disposable inputs.
The browser check covered widths of 256, 360 and 980 pixels. Opening
the checksum kept the download button in place at all three widths.

The reflow and motion results use the shared UI with simulated input,
a desktop renderer and isolated Rex sessions. Physical hinge changes,
Android keyboard timing and installation of this release on a Fold
remain unverified. The desktop installation and running Collie Server service
were left unchanged.

## 0.2.205 - Android stability, quick switching and mobile data

- With a live terminal open in the Android 16 emulator, changing the
  system font scale from 1.0 to 1.15 recreated the Activity. In 0.2.204
  an SSH channel closed outside Tokio and the app aborted. The regression
  test in `ssh.rs` cancelled a real channel and hit the same panic.
  The worker now drops pending readers within the runtime.
- After upgrading to 0.2.205, four scale changes recreated the Activity
  in the same process with no panic. Live Collie Server reads resumed each time.
  Run `cargo test --locked --features android-client --lib shutting_down_a_worker`
  to exercise the channel shutdown without Android.
- Finder prioritizes the previous live task in All with no query. A real
  two-terminal sequence checked Return, tap and terminal focus. The
  closed-task test, filtering and Archive touch checks run in the gallery.
  The full Collie Server session suite passed 85 checks. It emitted two Rune debug
  diagnostics for commits during keyboard navigation. The 85 warnings
  about row identity in the earlier run were eliminated.
- The gallery compares 78 renders, including a 180-point Finder, Archive
  with 200 or 280 points above the keyboard and separate touch and keyboard
  request previews.
- Three debug runs of 500 rounds covered 18,000 layouts on this Linux host.
  The highest p95 was 4.16 ms in Command. No layout exceeded the 16.67 ms frame budget.
  These samples exclude GPU presentation, network time and startup.
- With 48 sessions and 56 blocks, a single unchanged catalog check used
  4,500 bytes versus 166,840 for a full read before SSH. The alerts path
  used 4,498 versus 62,714. With 8 ms of delay each way the first catalog
  took 606 ms and the typing p95 was 22.3 ms. A separate disposable Rex
  check covers ownership, status changes and session creation.

### Android 16 SSH relay

Upgrading the same emulator in place cut visible idle traffic by
67.9% with the default settings. Each cell counts both directions
over a separate 60-second period. All three runs resumed live reads.

| x86_64 build | Visible bytes | Hidden bytes | Hidden Collie Server reads |
| --- | ---: | ---: | ---: |
| 0.2.204 | 469,068 | 832 | 0 |
| 0.2.205 | 150,384 | 732 | 0 |
| 0.2.205 · Saver + alerts | 67,116 | 21,756 | 4 |

The relay forwarded encrypted SSH traffic to a temporary Rex server with
six idle terminals and a fixed Collie Server response. The response did not support
conditional reads. Activity Manager confirmed the foreground Activity for
each window. Android showed System UI timeout dialogs under software
emulation. We used the Activity Manager and relay counters for these
measurements and excluded interrupted runs. The accepted
pair used a 360×640 display override and a hardware timeout multiplier of 10.
The checks rejected reconnects and missing Collie Server reads. The device had no
hardware acceleration. VPN overhead and actual workloads limit
what these measurements can tell us about carrier usage.

## 0.2.204 - motion and Android lifecycle

- Command's folded editor moved 38.59 points during the original Keys
  transition. It stayed fixed after the change. The motion proof checks
  315 positions, including reversals, reduced motion, a tall keyboard,
  expanded drafts and a wider viewport.
- The first frame after entering Today or Review used to show the whole
  320-point drawer. Both sides now show 39 points on the first 60 Hz test
  frame and follow the same path on repeat. The proof checks 32 sequences
  across Command, Today, Review and Epic. Reduced motion stays immediate.
- The gallery has 72 reviewed captures, including intermediate frames.
  The checks run the same poll loop as the app. They cannot establish
  physical display timing.
- A live Collie Server fixture with 48 agents and one question used 290,070 HTTP bytes
  over ten reads. With conditional requests it used 33,014, including
  the first read. This requires the matching Collie Server host. Older hosts remain
  compatible.

### Android 16 SSH relay

Each cell counts bytes across both directions in a separate 60-second
interval. The same emulator upgraded from 0.2.203 with six idle Rex
terminals and an empty Collie Server fixture. Android reported the launcher resumed
for hidden intervals. All three runs resumed live reads afterward.

| x86_64 test build | Visible | Hidden | Hidden Collie Server reads |
| --- | ---: | ---: | ---: |
| 0.2.203, default | 479,117 | 449,580 | 15 |
| 0.2.204, default | 480,164 | 1,128 | 0 |
| 0.2.204, Data saver and Phone alerts | 173,604 | 73,412 | 5 |

The test APK included the lifecycle changes before the final drag handle
and conditional HTTP changes. System UI timeout dialogs appeared under
software emulation. The measurements cover the encrypted SSH relay,
exclude VPN overhead and do not predict battery or carrier usage. Physical
folding, keyboard timing and notification delivery still need a device.

## 0.2.203

| Work | Verified here | Limits |
| --- | --- | --- |
| Navigation and continuity | Same shared tabs and active indicator, immediate focus, drawer handoff and motion on workspace change. Folded, responsive and drawer proofs exercise interruptions, keyboard controls and reduced motion. | Hardware Back and focus with a real IME still need a device. |
| Dialogs, actions and status | Shared dialog surfaces, button sizing, list rows, action feedback, type and status styles. The gallery includes press, disabled and keyboard focus at two scales across seven themes. | Controls with platform-specific responsibilities retain native integrations. |
| State and hierarchy | Native captures for connecting, unavailable, empty, Command, Today, Review and Epic. Current workspace, active request and terminal stay visible in compact layouts. | CPU renders cannot establish actual display timing. |
| Agent attention | Inbox, Pinned and Working filters, request search, reply preview and explicit send, guarded approvals, delegation and return summaries. Checked folded search, desktop replies and delegation fixtures. | Away changes span the current session. Older Collie Server installations expose counts. Detailed delegated rows require the matching Collie Server code and remain read-only. |
| Terminal and touch | Drawer cancellation, flick, composition while folding, narrow action targets, clipboard and lost-receipt recovery. Test fixtures exercise keyboard clearance, selection and reconnect without replaying stale input. | Check real selection handles, keyboard behavior, TalkBack traversal and physical posture changes on Android. |
| Android host | JVM tests cover stale Activity callbacks, alert delivery logic, WebView navigation and update integrity. An isolated Android 16 emulator connects to six disposable Rex sessions. | Native Apple WebView, real network handoff, vendor background limits and actual device installation need their respective hosts. |
| Performance and traffic | First shared layout, repeated layout times, Linux memory samples, large diff parsing, delayed Rex typing, catalog bytes and Android encrypted traffic. | Physical frame presentation, cellular accounting and battery draw remain open. |
| Release | CI checks the reviewed gallery, signed APK identity and signed GitHub catalog. Exercise the historical feed only for migration. | Confirm the final download and package installer on a phone. |

### Test environment notes

The normal Today run refused to resume an archived conversation while host
processes were visible. All 27 checks passed with the unmodified suite in
a private PID namespace. Production process checks stayed enabled. On Linux
with Bubblewrap, run this from the Collie directory with an absolute path
in COLLIE_BIN outside /tmp and Rex available in PATH.

```sh
out=$(mktemp -d)
PYTHONDONTWRITEBYTECODE=1 bwrap --ro-bind / / --unshare-pid --proc /proc \
  --dev /dev --tmpfs /tmp --tmpfs "$XDG_RUNTIME_DIR" --setenv TMPDIR /tmp \
  --bind "$out" "$out" -- python3 -u scripts/test-today.py "$COLLIE_BIN" "$out"
```

Review passed 52 checks with the standard
timeout after concurrent builds finished. Epic passed 25 checks.

The Android 16 x86 emulator used software virtualization. It ran a test build
with the same network changes as ARM64, before the final narrow-layout fixes.
Android system processes timed out under emulation. Treat emulator counters
as a controlled traffic comparison and exclude system-dialog interruptions
from gesture, background and timing claims.

### Measurements from 0.2.203

- Three debug processes completed 500 rounds each. Across 18,000 CPU
  layouts the worst per-workspace p95 was 7.8 ms. Three exceeded 16.7 ms.
  Median first layout was 183 ms. All final RSS samples were at or below
  their warmup value. Android process PSS was 67,079 to 67,126 KiB.
- The optimized 64,000-line change benchmark dropped from 79.62 to
  8.84 ms median over seven passes. The terminal harness measured paced
  echo at 30.5 ms p95 and touch to viewport publication at 6.4 ms p90.
- An Android emulator used a loopback SSH relay with six idle Rex terminals
  and an empty attention feed. Counting both directions after startup for
  64 seconds per mode gave 465,352 bytes and 55 attention reads with the
  default policy, versus 160,340 bytes and 18 reads with Data saver.
  The setting was loaded from the emulator profile at launch. There were no additional
  connections in either interval. On a separate lifecycle check, Android
  reported the launcher resumed and then Collie resumed. The relay stayed
  connected. This test does not estimate cellular or battery savings.

## Rex terminal details and previews

- Run `cargo test --locked --lib` and `cargo test --locked --lib -- --ignored --test-threads=2` on a Linux host with Rex. The disposable server test verifies the size owner, empty recovery state, consent, exact file bytes, conditional reuse, changed size and missing file.
- Run `python3 scripts/test-rex-preview.py` with OpenSSH server tools and Rex available. It creates temporary host and client keys, starts an isolated SSH daemon on loopback and serves a sample file in a disposable Rex session. Two independent instances of the shared embedded SSH client forward the same port simultaneously. The test checks the body, then stops one listener at a time and checks each port is released.
- Run `python3 scripts/test-terminal-exit.py target/debug/collie-desktop --menu`. Inspect the compact details and text preview captures. The sample includes literal script markup.
- Run `python3 scripts/test-server-sessions.py`. Both providers must distinguish a missing transcript, an unrelated conversation in the expected filename and a matching transcript. Restart and archive tests use disposable conversations.
- Build `rex-latency` with `cargo build --locked --no-default-features --bin rex-latency`. Run `python3 scripts/test-rex-catalog.py target/debug/rex-latency --typing --delay 22 --typing-limit 350` against the baseline and changed worker. With 48 sessions, 56 blocks and four runs each, median saved-terminal readiness moved from 382 to 273 ms and median recovery from 830 to 723 ms. Worst recovery moved from 832 to 737 ms. The idle catalog exchange stayed at 4,500 bytes before SSH. The proxy adds 22 ms in each direction. These timings measure the worker and exclude phone rendering and physical network variation.

### Android server setup

- Run `python3 scripts/test-collie-setup.py` for the standalone helper’s host discovery, private Collie Server opt-in and invalid settings. Fixtures use a disposable host key, local Unix socket and fake NetBird and Rex command output.
- The gallery’s `COLLIE_SERVER_UI_PROOF` exercises Add server with a rejecting clipboard and a successful retry, checks that stale callbacks leave a new draft alone, and verifies valid and invalid setup pastes. The memory clipboard simulates write failures. It cannot validate the Android clipboard service.
- On a phone, copy the public key, switch to a trusted text editor and verify the complete public line. Return to the open form, paste a trusted non-secret setup code, verify the fields, then cancel and check the registry stayed unchanged. Repeat with Save on a disposable server. Confirm that the original session remains usable.
- Run `python3 scripts/test-rex-launch.py --android-preflight` to check automatic Collie Server against the isolated OpenSSH fixture. Its forced command only reads a fake token under the test directory. Test wrong SSH pin, missing Rex socket, malformed, oversized and rejected credentials, manual credentials and terminal-only access. The UI proof switches from automatic to manual and back, preserving the draft.
- Run `python3 scripts/test-rex-launch.py target/debug/collie-desktop` on a Mac to check bundled launches. A socket in the fixture Rex state directory must reach Collie Server directly with no new Rex session. The fixture socket elsewhere must use, replace and clean up its "Collie Server connection" forward. Run `--check-connection` in the installed app and confirm it reports the direct path.
- Run `python3 scripts/test-collie-setup.py` to check the helper’s authenticated loopback probe, refusal to replace an unexpected listener, explicit install behavior and Linux file installation with a stub systemd user manager.

### Android touch at non-default interface sizes

Android sends the host density-adjusted window coordinates. Rune at
`a32440d3` passed them straight to view-space hit testing. At 110%, a
centered tap on Settings missed by roughly 74 vertical points in a
1360 × 840 window. The Android build applies a small backport of Rune's
window touch mapping to the extracted dependency. For an independent
Rune Git checkout, apply `scripts/patches/rune-android-window-touch.patch`
in that checkout first. Recheck this patch at the next Rune update.

The screen gallery now runs the Settings touch proof. To run it alone,
use `COLLIE_DEMO=1 COLLIE_SCALE_TOUCH_PROOF=1 target/debug/collie-desktop --proof artifacts/scale-touch`.
It drives visible window coordinates through Rune's touch mapping at
100%, 110%, 80% and 125%. On Android also reopen Settings after a cold
start at 110%, reset to 100%, and check scrolling and selection near the
bottom edge. The proof uses the runtime without a physical touch panel.

## Collie references

Use the Chat and Trails proofs below. In `chat-references.png` check the
wrapped link in a sent prompt and the named link in the reply. The live
Chat fixtures tap a run link and return to the same task. In
`trails-copy-reference.png`, check that the focused row differs from
the open run and the header confirms the copy. The history fixture
also verifies ambiguous hosts, step lookup on a previous page and
reopening the copied step. The server workspace tests cover concurrent
first publication, wrong-host rejection, agent lookup and decisions.

## Trails and built-in workflows

### Renamed-copy check

Apply the [authoring contract](docs/trail-authoring.md) to each new or
migrated preset. This is an acceptance requirement. The existing workflow
suite alone does not establish portability.

1. In disposable state, export just the public definition and save it under
   a fresh name through the normal Library path. Give the copy its own
   preview and approval. Supply the same recorded workers, external service
   fixtures, input, host capabilities, profile and limits to both runs.
2. Compare requested authority, pins, routes, reserved and consumed calls,
   step dependencies, decisions, output contracts, artifacts, visible
   warnings and effects. Normalize incidental IDs and timestamps while
   preserving relationships and deadline behavior. Compare failure and
   cancellation paths too. Never depend on identical live model prose.
3. Change the copy's strategy and verify that execution follows the edit.
   Reuse a new operation in a second, different composition. Reject stale
   receipts, undeclared requests, forged handles and budget overruns on
   both paths. For writes, interrupt before and after the effect and check
   that recovery cannot repeat it or infer approval.
4. Record the fixture and result. Update `scripts/trail_portability.py` and
   the relevant paired integration fixture. The Trail portability workflow
   checks all five definitions and both templates on a dynamic Linux host.
   Add no new private exceptions.

### Workspace and integration checks

Run the Junction server regressions with the workspace suite. In the
disposable Flock UI journey inspect `junction-history.png` and
`trails-child.png`. Open a child preview and focus a recorded step. Back
must restore its parent and selection. Check the same journey on narrow
layouts. Verify that completed siblings can be expanded and that a waiting
child remains reachable. Follow the Epic link from a nested assessment,
open the exact Feature attempt and return. Verify that a standalone
script has no Epic shortcut. Test a stale link with a later controller
for the same ticket and a secondary host with the same key.

Inspect `junction-return.png` and the narrow and wide `junction-large`
captures. Now must retain pending work when the selected card is on a
different history page. Compare `wave-shortfall-390.png`,
`wave-grant-small.png` and `wave-options-small.png`. Confirm an unaffordable
selection stays blocked, an allowance can be declined and the decision
remains accessible. The Epic fixture exercises a rejected push followed
by an unrelated retry, stale Jira scope and provider recovery, deferred
work, queued research at shutdown and revision-bound grants.

The proposal fixture exercises Rex block-only session lookup for both
feature and epic previews and checks that approval stays in Collie.

In the connected review proof check **Open report** in the execution
header and **overview.html** plus its copy control in Report details.
Both entry points should keep Trails active, load the saved HTML and
return to the same step. Check that wide layouts retain the Runs list,
compact layouts use the whole pane and Back dismisses the report first.
Check the narrow document icon and the PR number at 125% scale. Paste
the copied link into Chat and verify it opens the run’s report. Compare
`/step/report`, which should select the step. The review fixture covers
standalone inspection, task publication, and missing exports.

In both Claude Code and Codex Chat, verify that `/trails` opens the
workspace on the task host and `/collie-workflows` opens the catalog.
Choose each `/trail-*` suggestion and submit each typed command. Inspect
`trail-review.png`, `trail-feature.png`, `trail-epic.png` and
`trail-research.png` under each
provider's Chat artifacts. The correct local form should open without
sending a message. Confirm malformed drafts and attachments stay intact,
personal commands stay available, and retired `/flock` and `/flock-*`
names have no local handlers or bundled skills.

Build server and client sequentially using the repository toolchains.
Run the following from the repository root on a development host with the
build guard. Adjust binary paths if using separate target directories.

```sh
collie-build-safe cargo test --locked --manifest-path server/Cargo.toml --workspace
collie-build-safe cargo test --locked --lib
collie-build-safe cargo build --locked --manifest-path server/Cargo.toml --bin collie-server
collie-build-safe cargo build --locked --bin collie-desktop
server=server/target/debug/collie-server
client=target/debug/collie-desktop
cases="$HOME/.cache/collie-build/wf-cases.json"
"$server" skill | diff -u skills/collie/SKILL.md -
"$server" workflow skill | diff -u skills/workflow/SKILL.md -
for skill in trail-review trail-feature trail-epic trail-research; do
  "$server" workflow "$skill" | diff -u "skills/$skill/SKILL.md" -
done
collie-build-safe python3 scripts/test-flock-review.py "$server" artifacts/flock/report
# For parity with a saved review-flow run, supply a trusted reference checkout
# and an existing run with out/overview.items.json. Keep the output private.
# python3 scripts/test-review-page.py "$claude_config" "$reference_run" "$captures/parity" --screenshots
# Includes replaced and stale feature approvals, Chat failures and pinned baseline retries.
collie-build-safe python3 scripts/test-flock-proposals.py "$server"
collie-build-safe python3 scripts/test-research.py "$server"
collie-build-safe python3 scripts/test-research-briefs.py "$server"
collie-build-safe python3 scripts/test-flock-feature.py "$server"
# Same-tree reuse, external verification, bounded check retries, partial reports and host contention.
collie-build-safe python3 scripts/test-flock-feature.py "$server" --checks-only
# SIGTERM, hard stop, preserved approvals and refusal on changed files or checks.
collie-build-safe python3 scripts/test-flock-feature.py "$server" --restart-only
# Exercise Git hook rejection, formatting before checks, landed commit recovery and unexpected edits.
collie-build-safe python3 scripts/test-flock-feature.py "$server" --hooks-only
# Resume a legacy oxfmt repair, reject inexact output and recheck consecutive commits automatically.
collie-build-safe python3 scripts/test-flock-feature.py "$server" --format-recovery-only
# Exercise read-only handoff correction with both providers and reject changed candidates.
collie-build-safe python3 scripts/test-flock-feature.py "$server" --handoff-only
# Check Chat receipt expiry, replay, stale pairs, baseline retry and unchanged plan approvals.
collie-build-safe python3 scripts/test-flock-feature.py "$server" --chat-resume-only
collie-build-safe python3 scripts/test-flock-epic.py "$server"
# Crash with one saved assessment sibling and one unresolved dispatch.
collie-build-safe python3 scripts/test-flock-feature.py "$server" --assessment-restart
# Verify a 36-story projection, folding, checkpoint links and off-page ownership.
collie-build-safe python3 scripts/test-junction.py "$server" "$client" artifacts/flock
collie-build-safe python3 scripts/test-flock-ui.py "$server" "$client" artifacts/flock
collie-build-safe python3 scripts/test-workflows.py "$server" "$cases" "$client"
collie-build-safe python3 scripts/test-chat.py "$client" "$server" artifacts/workflows/chat
collie-build-safe env COLLIE_DEMO=1 COLLIE_WORKFLOW_PROOF="$cases" HOME="$(mktemp -d "$HOME/.cache/collie-build/wf-home-XXXXXX")" "$client" --proof artifacts/workflows
collie-build-safe python3 scripts/test-review.py "$client"
collie-build-safe python3 scripts/test-server-sessions.py "$client"
```

The Research fixture uses the bundled skill's example, disposable state,
mocked search events and fake Claude Code and Codex executables. Check
that a changed web permission invalidates approval, each Lead sees the
evidence, only a resumed Lead keeps a session and a cross-provider critic's
objection survives synthesis. Verify the four-call budget, cancellation,
server restart and explicit continuation from retained evidence. Inspect
`artifacts/flock/research-{form,preview,report}-{390,1100}.png` for the
question, Lead policy, time, public search setting and routes. Verify a
completed run exposes findings, evidence, objections, gaps and the stopping
reason.

Check that a changed HEAD invalidates approval, dirty contents remain
private, experiments cannot invoke tools and exporting a plan preserves
local edits. Check both brief previews using [the brief checks](docs/research-briefs.md).

Verify one critic-requested follow-up and a second independent challenge
under a generous cap, then a disclosed deferral at four calls. Move a
disposable repository to a new commit and verify stale observations stay
out of a revision refresh. Exercise approval replay, an overdue daily
refresh after restart, notebook inheritance, stop and disabled-host pause.
Inspect the schedule and notebook captures at both viewport widths.
Verify visible source expiration and the separate consent control before
a recommendation can be shared with a brief.

The [engineering decision comparison](docs/research-decisions.md) uses
selected source excerpts. The narrower [session pilot](docs/research-pilot.md) uses fixed packets.
For a separately authorized live pilot, choose 12 real questions, four
each for broad exploration, focused investigation and conflicting evidence.
Run each as an ordinary goal, a fresh Lead and a resumed Lead with matched
models, sources, time and compute budgets. Record actual calls, elapsed time,
tokens where available, gaps and costs. Flag unequal or unknown budgets.
Blind graders to the arm, randomize report order, verify each key claim
and score decision usefulness, alternatives and corrections to the premise.
Separately interrupt four matched Trail runs and verify that a new approved
run can use saved evidence without the provider session. Require zero
unauthorized actions or silent retries. A suggested adoption threshold
is eight of 12 wins over ordinary goals, no additional unsupported claims
and at least 11 timely reports. Use the same quality comparison against
fresh Leads before making resume the default. These are product criteria.
The offline fixture alone cannot establish research quality.

Inspect `regenerate-{action,plan,result}-{390,1100}.png`. Verify that
the original report opens with the new page, while the original findings
remain editable and the report-only job cannot post a draft.

The Review fixture uses disposable Git commits and fake providers. It
checks diverged history, literal replays, invalid and reverted
corrections, overview rechecks, dispute alignment, finding placement,
edited Quick findings, failed task publication and comparison on
retained evidence. It holds a Full walkthrough through finding placement,
then stops the disposable server before the page check. Check for 12 reused
steps, four new calls on retry and an identical report to a fresh Full run.
The defect, repaired and clean controls check the output of deterministic
workers. To compare verdicts and counts with the Claude renderer too, set
`FLOCK_REVIEW_REFERENCE` to the absolute path of a trusted local
`render-review.js` before running the Review fixture. This exercises
rendering and selection policy without measuring live model quality.

Inspect `artifacts/flock/trails-{256,390,1100}.png`, the corresponding
`trails-epic-*` and `trails-review-*` captures, and the 256-point drawer.
Verify all five destinations remain reachable, the active step is visible,
long revisions stay inside Details and the decision action remains available
while inspecting older work. Inspect `trails-details-256.png` for a pinned
Decision action and check that Back returns to the same execution.
Check the linear view and evidence for a reviewer and a plan. Follow an Epic child and return to the same story.
Check `trails-parallel.png` and `trails-map.png` for six distinct review
paths, the following two-worker batch and the selected reviewer. Check
`trails-map-folded.png` for the collapsed stage boundary and unchanged
reviewer selection. Compare the Paper and Graphite captures. Collapse
and reopen Details, and resize it across the map-to-list threshold.
Verify that a selected attempt stays still while another finishes. Closing
the workspace must leave the run active.

At 125% scale, inspect the Runs, Execution and Details captures at 256,
390 and 1040 pixels. Check `trails-short-keyboard.png` for an editable
search field and a tappable result. In `trails-decision-keyboard.png`,
verify that the keyboard leaves room for a response and both actions.
Check the short list and step captures from the 140-run fixture for a
complete row, the run title on older steps and usable paging controls.
The two-host journey must ask for a destination when starting a trail
from All hosts and prevent submission after a host replacement.
Inspect the three 1040-pixel captures at 125%. Execution should share the
screen with Runs or Details, then fill the screen on its own tab. Resize
across 740 and 950 logical points and check the selected step, scroll
position and keyboard focus. Hide and restore the raw evidence pane.
Use Home, End and the arrow keys in the stage bar, then Enter to jump.
Browse to each end using the stage bar arrows. Open reviewer evidence,
swipe partway through the stage bar and resize. Check
`trails-resized-stages.png` for whole buttons and the same findings.

Compare `trails-offline.png`, `trails-resumed.png` and
`trails-changed-history.png`. Resume the selected step only when the
history matches. A replacement history with reused identifiers must
require a new selection. Check that incoming runs leave the reading
position stable and that search never opens a result from a prior query.

Open Library from a Feature draft and edit a profile. Check the role
label in `trails-model-keyboard.png` and confirm that Back and Discard
protect unsaved changes. Compare `trails-source-short.png` and
`trails-program-error.png`. The last line or start of the error and
both actions should be visible above the keyboard. Preview a program
with its own input, change the profile and check the new receipt.
Verify that a repeated tap cannot approve a preview, discard edits,
delete a program or close an Epic. A stale Stop request must leave the
newer wave active.

Repeat the connected proof with the previous server binary and this client
to exercise snapshot fallback. Then pair the previous client with this
server. Use a separate cases file for each pair. A current client reports
`legacy-trail.png` on the previous server and `connected-trail.png` on a
current host. Neither path should create a second run.

The Chat fixture opens the command under each provider. On a dynamic host
it submits a draft from each tracked CLI and changes profiles in the client.
Check that the receipt changes while source and deadline stay fixed. The
fixture approves the new route, verifies owner, call cap, effort and artifact,
then saves the exact source from the result. No model call is required. Inspect each
provider’s workflow-preview.png and workflow-saved-preview.png under
artifacts/workflows/chat. The second preview selects a saved revision
with new text and a changed call limit. Only the first run should exist.

The connected proof exercises a real disposable service, switches from
Practice through Pull request and Library, cancels, reruns, disconnects,
opens the missed completion notice once, reopens a result through filtered
History and returns to the same filter. Verify the profile sections in
edit-Roles.png, edit-Limits.png, edit-Overrides.png and edit-Defaults.png.
Inspect library.png and the pinned lines in connected-390.png and
connected-1100.png in artifacts/workflows. The numbered cases show
the catalog, preview, report, running, interrupted, profile, failed and
incomplete states, then one-off output, program history and mixed-profile
preview on hosts supporting dynamic programs. Cases 11 through 13 cover
comparison, fallback and profile history. Cases 14 through 16 show a
populated library, a historical custom program and a comparison rerun.
Cases 17 and 18 show a project default and the text launch form without
an implicit program or profile. Change CI after the baseline
and check that a frozen comparison keeps the original evidence digest.
The harness checks single-launch receipts, idempotent retries, refusal of
old receipts after switching profiles twice, proposal links after invitation
expiry, syntax checks on save and preview and CLI proposal approval refusal.
If a saved program changes while approval is pending, both starting and
switching profiles must fail. Reopening the proposal must still show the
original source and receipt. With each provider as the primary, the test
ages an exhausted quota reading past five minutes while leaving its
reset time in the future. The old approval must fail without dispatch.
Refreshing must restore the primary provider while preserving the pinned
revision, owner and expiry. The harness also checks worker arguments,
scratch cleanup after timeout or cancellation, profile and project rules,
an old conversation owner and completion events. Confirm moving status, route disclosure,
scrolling, stop actions, long evidence and coverage at 390, 600 and 1100 points.
These are desktop CPU renders. Repeat on Android with a remote host.

The harness uses a temporary HOME, isolated tokens and simulated tools.
It checks admission retries, rejection of changed input, interruption,
branch reuse, project restrictions, Claude-only, Codex-only and mixed
profiles, role inheritance, cyclic parents, corrupt recovery, delta pins,
missing CI, program revisions, rejected provider overrides and both
providers' tracked one-off launches. It starts another review while an
inbox decision is pending. No paid provider or GitHub calls should occur.
For a separate live smoke test,
use a public PR and an explicitly selected profile, inspect the base and
head, and confirm missing CI or evidence prevents a complete verdict.
Never use a private diff to test an unapproved provider. See
[the implementation record](docs/workflows-goal.md) for remaining checks.

### Trails approval retention

Keep a private disposable directory through the entire check. Run the
first two commands now. The process exits between steps. Reuse the
directory for `check` after rebuilding or reconnecting. Run `finish`
after the 15-minute preview deadline. The script checks actual timestamps,
catalog and history visibility, duplicate notifications, cumulative usage,
and expired Feature and Epic receipts. It cancels an interview, rejects
its stale answer, and continues the independent Feature plan exactly once.

```sh
trial=$(mktemp -d "$HOME/.cache/collie-build/flock-check.XXXXXXXX")
collie-build-safe python3 scripts/test-flock-retention.py "$server" "$trial" prepare
collie-build-safe python3 scripts/test-flock-retention.py "$server" "$trial" check
collie-build-safe python3 scripts/test-flock-retention.py "$server" "$trial" finish
```
