# Measuring Collie connections

Run these checks from the Collie repository root after bootstrapping the pinned toolchain.
All server endpoints in these checks are disposable and local. No phone, Mac
credentials or running workspace is required.

## Separate the sources of delay

```sh
cargo build --locked --no-default-features --bin rex-latency
python3 scripts/test-rex-catalog.py "${CARGO_TARGET_DIR:-target}/debug/rex-latency" --typing --limit 1500
python3 scripts/measure-client.py --feeds
cargo test --locked --lib --features embedded-ssh ssh::benchmark::compare_transports -- --ignored --exact --nocapture
python3 scripts/test-rex-launch.py --android-preflight
python3 scripts/test-rex-preview.py
```

The preview fixture runs a loopback HTTP server inside a disposable Rex
terminal. It forwards the same app through two embedded SSH connections, switches
focus to a second Rex server mid-request and checks each original listener
with another request. Stopping one preview leaves the other usable. Losing
the originating Rex connection closes the remaining listener. Open a new
preview after reconnecting so Collie can verify terminal ownership again.

The catalog fixture adds 8 ms each way to a real Rex connection. It checks
ordered input and recovery on the same terminal, including rejection of stale
input and close commands. The feed fixture compares conditional and full HTTP
reads for a minute of foreground checks on stable data. Both exclude SSH.

The SSH fixture times 100 ordered single-byte echoes on a Unix socket channel
while a second channel receives 16 KiB chunks over forwarded TCP. Both use
Collie's embedded SSH client. Each trial creates a fresh loopback SSH server
and records actual authentications, time to open the first Rex channel,
encrypted setup bytes, downloaded payload and echo latency. A shared transport
uses one authentication and separate transports use two. The test reverses
the order and repeats with TCP_NODELAY on and off at the server. It checks
delivery and overlap, without imposing a machine-specific latency threshold.

The Android preflight uses OpenSSH as the disposable server. It exercises host pinning,
Rex socket selection and automatic and manual token handling. A successful
check leaves the original Rex session list intact.

## Recovery over embedded SSH

Run the `--server-preflight` command in the [migration checks](#rust-collie-server-migration)
with a built Rust server. Two independent loopback relays reach one disposable
sshd. The test interrupts the Collie Server SSH connection, types into an
existing Rex terminal and creates a question while the feed is unavailable.
It checks that a network return retrieves the missed question before the
four-second fallback timer and that Today and Review resume streaming
within three seconds of recovering the missed question.
It then interrupts the Rex SSH connection, receives and resolves a question,
and reconnects the same terminal. A raw terminal with echo disabled lets
the test count delivered input and detect a stale command from the previous
connection. A separate native Rex client checks the original session and
block directly over the Unix socket.

The pinned desktop profile test also checks that saving a verified connection
reuses its Collie Server forward. After restarting the client it removes
the feed, adds it again and replaces its credential. It compares the Rex
catalog channel before and after each edit so a fast reconnect cannot pass
as an uninterrupted terminal. A rejected registry write must leave the
previous forward and token in place and discard the staged credential.

The handoff check starts a 16 MiB HTTP download from the selected Rex
terminal. It verifies that keystrokes reach the terminal during the download,
then stops forwarding both existing TCP connections without closing them.
The Rex relay delivers one final byte after wake. Fresh connections still
reach the same host. The missed alert and the original terminal must return
within six seconds. The test checks that old input is discarded, new input
arrives once, the old preview closes, and reopening the preview reuses the
restored Rex transport. A wake on healthy paths must keep both connections.

On resume, the embedded SSH client sends a keepalive per authenticated
transport and a follow-up 750 ms later. While awaiting a reply, it checks read
progress every 250 ms. Three seconds without inbound traffic interrupts
the socket even if a write is blocked. A transfer or key exchange can delay
a reply, so each read extends the deadline. A final fragment on a stalled
connection cannot satisfy the probe by itself. Each transport decides
independently. The ordinary ten-second SSH keepalive schedule is unchanged.

After a failed SSH handshake, forwards normally wait one second before
retrying. A foreground or network return advances a shared counter before
waking the readers. A failed handshake only suppresses retries if it began
after the most recent wake. Healthy connections remain open and idle
forwards wait for a request. The first successful HTTP read restores
attention. If the lost WebSocket had confirmed attention state, the client
can restore subscriptions on that same read. A failed upgrade or a second
drop in the next 15 seconds keeps the client on HTTP during cooldown.

On Linux loopback, a refresh that landed inside the SSH cooldown took
4.12 and 4.13 seconds to show a question created during the outage.
With the wake counter, three runs took 113–128 ms from the resume request.
The fixed WebSocket cooldown then delayed workspace subscriptions by
another 14.1 seconds. With one fast retry, two runs recovered the question
in 81 and 129 ms and restored both subscriptions another 49 and 33 ms
later. With the Rex path blocked, the client received a new question in
about 146 ms and observed its resolution in 16 ms.

When both TCP paths stalled silently, the original reader missed the
six-second deadline. In two runs with resume probes, the missed question
appeared in 3.12 seconds and the original terminal returned in 3.54–3.57
seconds. The second run also verified the next keystrokes and checked that
a wake on healthy connections caused no additional SSH handshakes. These
timings exclude mobile radio handoff and wide-area authentication delays.

With the active preview and a late fragment, the original probe missed the
six-second terminal deadline even though attention recovered in 3.12 seconds.
In two Linux runs with the quiet-period check, the terminal returned in
4.05 and 4.22 seconds and the alert arrived in 3.15 and 3.18 seconds.
Input during the download appeared on screen in 32–34 ms. The second test
version also reopened the preview without another SSH handshake.

## Initial Linux observations

In the December 19 baseline with 48 sessions, the saved terminal was ready
after 108 ms and recovered after 553 ms. Key-to-frame p95 was 22.8 ms.
The live attention fixture transferred 56,004 HTTP bytes over 60 checks with
59 unchanged responses, compared with 1,746,000 bytes for 60 full responses.

Use these results for like-for-like local comparisons. A phone moving between
Wi-Fi and cellular adds network and OS lifecycle delays that these tests do
not model. Verify those transitions separately before changing transport
defaults. Include a busy preview, foreground and background alerts, permission
revocation, and recovery with one service unavailable.

The initial SSH experiment measured the following p95 ranges in milliseconds
across two trials of each configuration on Linux, in the Rust test profile.

| Server TCP_NODELAY | Separate connections | Shared connection |
| --- | ---: | ---: |
| Enabled | 1.53–1.60 | 1.35–1.42 |
| Disabled | 1.41–1.44 | 50.61–50.78 |

The shared case used 2,224–2,348 setup bytes versus 4,048–4,244 for separate
connections. The timing sensitivity to the server TCP setting warrants
checking real sshd hosts before choosing a default. The benchmark counts
echoes, so a slower trial runs longer and receives more download bytes.

A repeat after moving the remaining Review work into Rust measured
1.09–1.14 ms for separate transports and 1.12–1.13 ms for a shared transport
with TCP_NODELAY. With it disabled the results were 1.04–1.08 ms and
45.20–45.26 ms respectively. Keep separate transports so a busy workspace
connection cannot delay interactive input on the same SSH stream.

With the resume monitor installed, the same download benchmark measured
1.11–1.23 ms p95 for separate connections across the four trials. A shared
connection measured 1.17–1.22 ms with server TCP_NODELAY enabled and
45.29–45.42 ms with it disabled.

## Handoff recovery

The 0.2.251 phone trace (two switches each way) showed fresh TCP at 6.58
and 7.55 seconds after cellular callbacks. Both Wi-Fi callbacks produced
an SSH reply and fresh TCP within 86 ms, followed by 6.64 and 6.79 seconds
without Rex replies. On cellular the first interactive sample came another
3.67 and 3.60 seconds after the first Rex reply. These samples alone cannot
identify the cause of the delay or the time of the first rendered response.

The worker's interactive flag describes terminal size ownership. The
`rex-latency` fixture observes the first input echo on the restored pane
without taking size ownership. With 8, 60 and 120 ms of simulated latency
each way, the first restored frame took 556, 1067 and 1915 ms. The echo
arrived after 597, 1375 and 2403 ms with size ownership still false in
each run. These single local trials exclude SSH, Android and NetBird.

The server preflight stalls a real SSH relay immediately after the resume
ping succeeds. Before the follow-up check, the terminal missed the five
second deadline on both runs. Every resumed transport now probes once more
750 ms after the first reply. Traffic still extends the three second quiet
deadline, protecting downloads. A new resume supersedes a pending recheck.
The fixture requires the original terminal frame to return after the stall
and verifies that a healthy path retains its connection.

Android 0.2.253 tried an extra SSH login during a handoff test. In the
local relay fixture this restored a terminal frame in 1.71 s when the
original path stalled and the new one stayed healthy. On the phone none
of the four attempts authenticated within 2.9 s. The average time from
the network callback to the first sampled terminal draw was 8.12 s on
cellular and 7.03 s on Wi-Fi, compared with 8.24 s and 6.98 s on 0.2.252.
Each direction had just two samples per version.

Starting with 0.2.254 the test observes ordinary recovery and issues no
extra login. The relay fixture counts connections so a healthy switch
adds only the diagnostic TCP check. The server and report reader still
recognize the four candidate event labels in reports from 0.2.253.

The authenticated `POST /v1/diagnostics/handoffs` accepts a timing report
only on explicit request. Its body uses the existing 64 KiB command limit.
The server validates the timing schema and fixed event vocabulary before
atomically replacing a private `handoff-latest.json` under its state root.
The client needs no SSH command permission. The server exposes no download
route. See the [phone instructions](../android/README.md#measure-a-wi-fi-and-cellular-handoff).

## Android notification checks on the Rust server

On a phone running 0.2.254, a foreground question appeared in Collie.
Tapping a background question opened its originating Rex shell. A separate
Codex completion also displayed an Android banner while Collie was open.

On the same phone running 0.2.255, the foreground completion retry showed
no banner. In the background, one completion notification arrived and
tapping it reopened the originating Codex conversation. The server logs
show Firebase accepted completions during the test. The phone observations
confirm what was displayed. Permission changes and fallback delivery still
need separate checks.

## Device checks

Use a test account and disposable Rex sessions. Record the app and server versions, OS version,
network transition, time to the first successful keystroke and time to fresh
attention. Keep tokens, keys, user content and setup codes out of test logs.

- On a Mac, install the release with the [server installer](../README.md#install-collie-server).
  Verify launchd starts it at login. Connect with a pinned Collie SSH profile
  or a local Rex socket. Open a terminal, a forwarded web preview
  and Review. Sleep and wake the Mac, then confirm the same terminal accepts
  input, the preview reloads and Review catches up. Check notification clicks
  with Collie focused and hidden. Verify a changed host key stops the connection.
- On an Android phone, switch from Wi-Fi to cellular and back during output
  and a large preview download. Scroll inside a running Codex session and
  compare it with scrolling through plain shell history. Run the
  [Android handoff test](../android/README.md#measure-a-wi-fi-and-cellular-handoff)
  to compare the old SSH connection with a new TCP connection. Time the first
  visible response from the remote program in each direction. Typing in the
  local composer alone cannot confirm recovery. Compare the **Last interruption**
  count in connection details before and after the switch. A stalled connection
  can recover without a disconnect. Repeat after locking the device. Check that
  input reaches the original pane exactly once and no stale command is sent
  to a different session. Follow the [push checks](../android/PUSH.md) for
  foreground, background, permission changes and fallback delivery. Check
  for duplicate alerts when the live stream resumes.
- On each client, stop only Collie Server. Keep typing through Rex, then
  restore the server and verify questions and dismissals converge. Repeat
  with only the Rex endpoint unavailable. Confirm an independent Rex client
  can attach directly to the original terminal after recovery.
- On the Mac, start an agent before upgrading, then trigger its hooks after
  upgrade and again after rollback. Check that launchd runs a single workspace
  service and existing questions, credentials and review sessions survive.

The Linux fixtures exercise transport loss, recovery, preview forwarding,
hook continuity and service rollback. Cross-compilation and generated launchd
configuration checks leave actual OS lifecycle and notification delivery open.

## Rust Collie Server migration

From the Collie repository root, run the following isolated checks. The integration
fixtures use local Rex. The final check also needs Linux, sshd and
ssh-keygen. It starts disposable services with private keys, a database
and home directories. On a Linux host with other running agents, use the
[isolated process checks](#conversation-links-in-today) for Archive and
Today conversation tests.

```sh
cargo build --manifest-path server/Cargo.toml --locked
cargo test --manifest-path server/Cargo.toml --workspace --locked
cargo test --locked --lib
cargo build --release --manifest-path server/Cargo.toml --locked
python3 scripts/test-install-server.py "${CARGO_TARGET_DIR:-server/target}/release/collie-server"
python3 scripts/test-collie-setup.py
server="$(cd "${CARGO_TARGET_DIR:-server/target}/debug" && pwd)/collie-server"
cargo build --locked --bin collie
COLLIE_TEST_SERVER="$server" python3 scripts/test-hq-push.py
COLLIE_TEST_SERVER="$server" python3 scripts/test-usage.py "${CARGO_TARGET_DIR:-target}/debug/collie" "$(mktemp -d)"
COLLIE_TEST_SERVER="$server" python3 scripts/test-reports.py
COLLIE_TEST_SERVER="$server" COLLIE_TEST_BLOCK_ONLY=1 python3 scripts/test-reports.py
COLLIE_TEST_SERVER="$server" python3 scripts/test-hq-sessions.py
COLLIE_TEST_SERVER="$server" COLLIE_TEST_CLIPBOARD_IMAGE=1 python3 scripts/test-hq-sessions.py "${CARGO_TARGET_DIR:-target}/debug/collie"
COLLIE_TEST_SERVER="$server" python3 scripts/test-dismissals.py
COLLIE_TEST_SERVER="$server" python3 scripts/test-task-cleanup.py
COLLIE_TEST_SERVER="$server" COLLIE_TEST_TODAY_CONVERSATIONS=1 python3 scripts/test-today.py
COLLIE_TEST_SERVER="$server" COLLIE_TEST_TODAY_EDITOR=1 python3 scripts/test-today.py "${CARGO_TARGET_DIR:-target}/debug/collie" "$(mktemp -d)"
COLLIE_TEST_SERVER="$server" python3 scripts/test-brief.py "${CARGO_TARGET_DIR:-target}/debug/collie" "$(mktemp -d)"
COLLIE_TEST_SERVER="$server" COLLIE_TEST_STANDUP_FOCUS=both python3 scripts/test-brief.py "${CARGO_TARGET_DIR:-target}/debug/collie" "$(mktemp -d)"
python3 scripts/test-rex-launch.py --server-preflight "${CARGO_TARGET_DIR:-server/target}/debug/collie-server"
```

### Packaged desktop connections

Build both executables and exercise the pinned package against disposable Rex,
Collie Server and sshd processes. Run these commands from the Collie repository root.

```sh
cargo build --locked --bin collie
cargo build --locked --manifest-path server/Cargo.toml --bin collie-server
server_bin="${CARGO_TARGET_DIR:-server/target}/debug/collie-server"
desktop_bin="${CARGO_TARGET_DIR:-target}/debug/collie"
python3 scripts/test-rex-launch.py --pinned-bundle "$server_bin" "$desktop_bin"
COLLIE_TEST_SSH_PANES=1 COLLIE_TEST_SSH_REPORT=1 python3 scripts/test-rex-launch.py "$desktop_bin"
```

The second command exercises the local Rex socket with a test HTTP server.
It interrupts the Rex CLI forward and checks that the cached workspace and
live terminal survive. On Linux with sshd and ssh-keygen, it also checks that
the selected split pane and a report survive an embedded SSH reconnect.

The pinned check also runs `scripts/run-mac.sh --collie-ssh` against the
prebuilt desktop binary. It substitutes only the bootstrap and build steps
in the source launcher. It starts with stale demo, socket and URL settings,
restores a missing token file and uses **Retry now** to load attention
without changing the Rex connection.

The Linux check passed with a release server and debug desktop build.
It upgraded the app, dropped the SSH relay and verified input on the
original terminal after recovery. The pinned package rejected a private
setup code and a mismatched fingerprint, kept the token outside the app,
and opened separate SSH connections for Rex and Collie Server despite
stale socket, URL and token paths in the launch environment. Linux substitutes
the platform and signing commands during assembly. Verify signing, Finder
launch and the real login environment separately on macOS.

For a separate development server, use a disposable state directory and a
free loopback port when trying it alongside a running installation.

```sh
state=$(mktemp -d)
env -u COLLIE_FCM_CREDENTIALS -u RUNE_REX_FCM_CREDENTIALS \
  HOME="$state" COLLIE_HQ_STATE="$state" \
  "${CARGO_TARGET_DIR:-server/target}/debug/collie-server" serve --port 0
```

The listener reports its port at startup. Rust handles all public HTTP
routes and returns 404 for unknown paths. It runs the monitors and provider
refreshes directly. Rust can initialize, upgrade and serve workspace data
with an empty PATH. Only hooks saved with an explicit Python interpreter
still need that interpreter to launch the Rust command. Keep the original
installation available for rollback. Rex terminal traffic stays on its own
connection. Stop the development instance before switching back to the
original service so two sets of monitors never share the same database.

### Pairing a desktop or Android client

`python3 scripts/collie-setup.py --install-server` checks for an authenticated
local service before printing the setup code. When offline, the installer
uses the upgrade lock to inspect existing commands and service files. A
stopped service keeps its release and rollback history. A new host gets the
Rust service. Pairing stops on incomplete installs, conflicting services or
custom state paths. Use the [installer](../README.md#install-collie-server)
for explicit upgrades. The `--install-hq` option remains available for Python.

### Workspace and command compatibility

The installer, Rust server and standalone Python HQ select the
first nonempty workspace path in this order - `COLLIE_HQ_STATE`,
`RUNE_HQ_STATE`, then `RUNE_REX_HQ_STATE`. Keep the same workspace path
in the service manager and in shells running hooks or upgrades. A custom
path still requires manual pairing. Rust accepts older `RUNE_REX_` settings
for the project directory, notes, Epic runs, Jira and push credentials.
The corresponding `COLLIE_` setting takes precedence, including an empty
value that disables inherited push credentials.

Rust initializes empty databases at schema 11 and creates the host token
without replacing an existing credential. Snapshot readers open SQLite
read-only. The installer requires an existing database to be current before
activation so rollback keeps working. Direct startup and offline commands
upgrade older HQ schemas under one SQLite write lock. A competing hook
rechecks the version after taking that lock. A failed upgrade rolls back
the schema and data together.

Before switching a host, use the built binary to rehearse the migration.

```sh
"${CARGO_TARGET_DIR:-server/target}/debug/collie-server" check-upgrade \
  "$HOME/.local/state/collie-hq/attention.sqlite3"
```

Supply the actual database path for a custom state directory. This command
opens the source read-only and uses SQLite backup to include committed WAL
changes. Allow enough memory for a copy of the database. The preview and
service startup check for required tables, columns, indexes, views, triggers
and the archive revision. The preview also checks integrity, foreign keys
and existing table counts without printing workspace rows.
The installer runs this check on an existing, version-compatible workspace
with the staged binary before it stops the service or changes the active
release. Keep a separate backup before making changes.

After changing the Python migrations, run `python3 scripts/export-server-schema.py`
and update `server/src/database.rs` and `server/src/database/migration.rs`.
Run `cargo test --locked --test bootstrap` in `server/`. The fixtures compare
versions 0 through 10 with legacy upgrades, including question ownership,
Codex turns, archive revisions and cleanup history. They also exercise
concurrent first use, retry after a failed migration and WAL snapshots.

Rust reads live and combined attention and both archive formats from SQLite.
It handles marking agents seen, naming them, resolving questions, recording
dismissal examples with bounded transcript excerpts, clearing waits, dismissing
notifications, editing task and pull request links and changing archive
visibility. Native attention updates check the schema inside an immediate
transaction and wake the feed after commit.

`collie-server` runs `ask`, `answer`, `pins`, `update-task`, `decided`, `fyi`, `wait`, `wait-pr`,
`show-wait`, `clear-wait`, `rename`, `link`, `links`, `link-pr`, `dismissals`,
`session`, `publish-report`, `report-patch-link` and `report-dir` locally even
while the service is offline.

`session` reads the same standing as the Inspector in a SQLite snapshot.
It releases that snapshot before scanning local provider transcripts and
epic records. Conflicting transcript origins leave the file list empty.
Only a unique live holder can claim an epic. Run `cargo test --test live
session_handoffs` in `server/` to compare JSON and Markdown to the Python
command in a disposable home.

`report-patch-link` can run outside a terminal session without creating
host state. Committed links pin the unique Git merge base and HEAD with
object replacement disabled. The `report_patch_links` integration test
compares the encoded URLs, HTML escaping and rejection cases with Python.

Commands given only a Rex block ID ask Rex to resolve the session. The server checks
a report's registration and opens its file before honoring a cached revision.
Interactive HTML retains a sandbox separate from the static report page.

The Rust usage endpoint shares concurrent checks, keeps the last good
reading on failure and filters expired or malformed windows. Codex limits
come from the Codex app server; a business plan's credits are priced from
ChatGPT's per-thread usage estimate, cached in memory for six hours.
Claude limits come from Claude's account usage API with Claude Code's own
login, which Collie reads and never refreshes. Provider replies are
projected to meter fields only. `collie-server setup-claude-usage` removes
the Claude status line earlier releases installed. The hidden
`record-claude` command stays as a silent no-op for status lines that
still call it.

### Agent launches

The Rust project picker scans the configured projects directory up to
three levels deep. It skips nested symlinks and stops at repository roots,
including Git worktrees. During refresh it serves the last paths with
`scanning` set. Review launches and PR diffs use the same index as
the picker. Folder verification checks
read and search access independently of the discovery list.

Rust handles authenticated new spaces and windows through `POST /v1/agents`
and right splits through `POST /v1/agents/split`. A split requires a running
anchor pane and leaves focus there. Rust also handles Archive resume and
restart, including conversations opened from Today.

Rust resolves review checkouts locally. It tries same-name projects
first, prefers a matching GitHub origin over upstream and verifies the
selected directory before launch. With `reuse_review` enabled, the host
serializes launches with the existing advisory lock. The routing signature
covers the PR, provider, review depth, resolved directory, requested
session and prompt. A matching route must still have a live Rex block in
the exact worktree. A registered agent also needs a current PR link.
The signature and SQLite rows work across upgrade and rollback while a
terminal is waiting for hook trust.

The Rust worktree editor checks the current checkout, rejects symlinks
along the relative path and compares the selected line with the patch
before opening a tab. The editor reopens the path itself, so changes
after this check can still reach the editor. The lazygit action opens
a right split at the current checkout root.

Rex starts `collie-server launch-interactive` in the host login shell.
The layout includes only a ticket ID for the first message. The terminal
atomically claims the private file, removes the directory entry, checks
its age and size, and passes the message as one argument after `--`.
This prevents two terminals from consuming the same ticket. A repeated
HTTP launch request can still create another terminal. Once a launch
starts, disconnecting the client leaves the Rex operation and ticket
cleanup running.

The same Rust settings generator supplies `claude-settings`, `codex-hooks`,
interactive `claude` inside Rex and the launch stamp used to flag outdated
sessions. To check a local server build with disposable providers and Rex,
run these from the Collie directory. The typed Claude test sources the real
zsh integration from `~/.dotfiles/config/zsh/aliases.zsh`. Set
`COLLIE_TEST_DOTFILES` to the dotfiles checkout if it lives elsewhere.

```sh
export COLLIE_TEST_SERVER="$PWD/server/target/debug/collie-server"
python3 scripts/test-terminal-claude.py
COLLIE_TEST_AGENT_LAUNCH=1 python3 scripts/test-hq-sessions.py
python3 scripts/test-hq-sessions.py
COLLIE_TEST_REVIEW_LAUNCH=1 python3 scripts/test-review.py
python3 scripts/test-git-inspector.py
GIT_ALLOW_PROTOCOL=file python3 scripts/test-hq-diff-context.py
```

### Archive resume and restart

A resume reserves the archived conversation for 30 seconds under the SQLite
write lock. A retry after successful registration returns the active Rex
address. A stale Archive generation or an outstanding cleanup blocks a new
reservation. The terminal receives a single-use `resume-ticket`, the state
directory and the provider configuration path, even when Rex has different
login defaults. It checks the provider and folder again before transferring
ownership to the new pane. Failed claims release only their own ticket.

On Linux, Collie Server reads same-user process metadata and checks open
transcripts against the Rex foreground process. It refuses a new launch if
it cannot rule out an outside copy, including when a provider's process
metadata is inaccessible. The checks neither log nor persist process
arguments or environment contents. A recently closed terminal gets up to
three seconds to exit if its Rex address matches. On macOS, Archive relies
on the registry and cannot detect untracked outside copies. Claude viewers
must still identify the exact background job and directory when claiming.

Resume checks the saved Git checkout identity, worktree stamp and task
assignment before reusing a folder. If the worktree has been replaced, it
tries the original main checkout and finally the user's home directory.
When the original space survives, Rex restores the saved window position.

The desktop Actions menu and `restart --conversation ID` queue a single
restart. The server waits for two consecutive idle checks before closing
the terminal. Use `--cancel` to withdraw the request. Older clients using
the synchronous `/restart` endpoint still receive a target or an error.

Both paths check for a working
turn, unresolved approvals, provider prompts and active cleanup before
closing. Background viewers cannot restart. The synchronous command cannot restart its own terminal. When Claude lists
an interactive session, Collie requires a single idle match whose PID belongs
to the terminal being restarted. Busy agents and background shells must
finish first. Restarting restores the conversation and its saved links.
It cannot restore running child processes. A successful
close reserves the replacement and waits up to ten seconds for the old
processes to exit. If launch fails, the task remains in Archive.

### Conversation links in Today

`POST /v1/today/conversation` accepts the full conversation UUID from the
brief. A unique live registration wins. Collie checks its Rex block and
routes a closed or archived task through the same resume path as Archive.
Ambiguous provider matches require the exact Archive entry.

For untracked conversations, Rust checks transcript headers and active
Claude jobs. It can focus an exact running Rex process, attach to the
matching background job or resume a dormant transcript in its original
directory. These checks use the same process and job evidence as Archive.
Without Linux process evidence, Collie refuses to
start an untracked transcript. A missing original directory also blocks
the import. A matching anchor terminal or existing task in that folder
lets Rex open a window in the same space.

The service stores a 30-second reservation in `conversation_opens`. Only
the opaque ticket and state path go to the `conversation-ticket` command.
The terminal rechecks the original folder, provider and live evidence.
It consumes the ticket and registers the new task under one write lock,
including background viewers that never issue a SessionStart hook.
A replay cannot claim another terminal. Older and newer binaries share
the same ticket table and command syntax during an upgrade.

To exercise the process checks on Linux with real Rex and disposable
providers, run the following from the Collie repository root with Bubblewrap installed.
The PID namespace isolates the fixtures from unrelated provider processes.
Use an absolute path for the server binary.

```sh
(
  export COLLIE_TEST_SERVER="$PWD/server/target/debug/collie-server"
  export COLLIE_TEST_ARCHIVE_CONFIG=1 COLLIE_TEST_RESUME_SETTLING=1
  export COLLIE_TEST_TODAY_CONVERSATIONS=1 GIT_ALLOW_PROTOCOL=file
  export HOME="$(mktemp -d)" PYTHONDONTWRITEBYTECODE=1
  export ZDOTDIR="$HOME/login" MISE_DATA_DIR="$HOME/mise"
  for suite in hq-sessions today task-cleanup
  do
    bwrap --unshare-pid --die-with-parent --ro-bind / / \
      --tmpfs "/run/user/$(id -u)" --proc /proc --dev /dev --bind /tmp /tmp \
      -- python3 "scripts/test-$suite.py" || exit 1
  done
)
```

### Live attention and reconciliation

HTTP and WebSocket readers share the same native snapshot code. Rust reads
the SQLite projection in one transaction, then fills in launch status,
older checkout roots and current background activity. The launch stamp
uses the same generator as new provider terminals. A Claude job must have
a unique job ID and conversation ID, and must match the tracked directory
unless the terminal is a dedicated viewer. Jobs refresh every four seconds
for viewers or twelve seconds for ordinary Claude terminals. Results expire
after sixteen seconds. Changed jobs wake subscribed clients.

Reads schedule independent maintenance at most once every four seconds.
They can return while the Rex catalog, Claude inventory or Review refresh
is still busy. A newly closed pane can appear live until reconciliation
commits. Rust checks up to six Rex sessions concurrently, then resolves
missing blocks by ID in groups of 32. Only a confirmed missing block can
archive a conversation. Moved blocks keep their attention, review links
and approval markers. Each write rechecks the recorded address, archive
generation and active cleanup claims.

Rust also checks quiet Claude transcripts for missed Stop hooks. The tail
must show a completed or interrupted turn after the current turn began,
and both the end and file modification must be at least 15 seconds old.
The server rechecks ownership, revision and file metadata before committing
the result. A WebSocket integration test stalls the tuicr reader while a
missed completion and an external question reach the client.

### Task cleanup and restart recovery

Collie Server owns cleanup previews, confirmation, execution, progress and
archived results. The client uses the same HTTP routes on desktop and Android.
Preview reads the selected Rex window, terminal processes, waits, review
registry and Git evidence. A signed receipt expires after two minutes and
binds that evidence to the conversation and archive generation. Confirmation
recalculates the plan. A changed plan requires a new preview. Incomplete
Claude or local process checks need explicit confirmation. Unverified Rex
usage blocks removal. Linux checks process start times and signals detached
descendants using pidfds. macOS lacks the Linux process inventory.

The server commits an SQLite claim before returning a run ID. Exact retries
on the same server return that ID for 15 minutes. After a restart, poll the
original ID or look up the archived conversation's history. Only one cleanup
can run on a host. A mutating child process inherits the file lock, so a new
server waits for it to exit before resolving an interrupted run. Recovery
marks uncertain steps failed and pending steps skipped. It never repeats a
mutation. Wait text and confirmation receipts stay out of archive history.

Git removal moves the linked worktree into a private sibling folder first.
The journal records that path before the move. Collie checks for new users,
changed files including ignored files, private Git history and unfinished
Git operations before ordinary Git removal. It preserves the branch. If
verification fails, Collie tries to move the worktree back and reports the
holding folder if it cannot restore the original path.

Run `scripts/test-task-cleanup.py` with `COLLIE_TEST_SERVER` set to the
absolute server binary path. Pass the desktop binary and an output directory
as arguments to include client checks. The fixture uses real Rex and Git,
disposable repositories and simulated providers.

### Terminal close, recovery and clipboard

The Rust close handler verifies the expected owner and background viewer
under the same SQLite write lock as registration and cleanup. It checks
the Rex window and pane type, then stages a new archive generation,
window position and approval retirement before calling Rex. A failed
write leaves the pane open. A failed Rex call rolls back the transaction.
A crash between the Rex close and SQLite commit still requires archive
reconciliation. Plain shells support verification alone for Rex Undo Close.

The recovery check reads bounded local transcript headers for the recorded
provider. A conflicting folder or unreadable transcript yields `unknown`.
Only the status leaves the host.

Clipboard uploads require a live Rex pane. Collie Server checks the PNG
header and dimensions, limits uploads to 16 MiB and stores files with
mode 0600 in a private directory. The folder holds up to 128 images or
64 MiB and reserves another 64 MiB of free space. Every five minutes and
before saving, the server removes expired Collie and Rune images older
than 24 hours. Symlinks and unrelated files are left alone.

### Review terminals and patches

Rust serializes review terminal lookup and creation. A saved block must
still exist in the recorded session with a running process. A failed
SQLite write closes only the block created by that request. Restoring a
pinned review additionally checks the registry, exact base and head IDs,
and the expected terminal address. The host checks the inclusive start
and end of a saved tuicr comment session against the pinned Git history
before loading notes. Rust reads the GitHub feed, individual PR details
and discussions directly.

The Git inspector reads the selected Rex process directory on each
request. Rust uses Git porcelain status with optional index locks disabled.
Search includes both names of a rename and runs before the 120-file limit.
Counts cover the whole checkout. Branches, sibling checkouts, line totals
and merge checks run on demand. A close assessment requires a live process
and reports unknown merge status when no base can be resolved.

A PR diff uses a matching local clone when possible. Missing commits are
fetched into private refs under `refs/collie/review/` without updating the
worktree, public branches, tags or `FETCH_HEAD`. When local history is
unavailable the GitHub patch is readable without expandable context.
For local changes Rust records old blob IDs in the same Git invocation as
the patch. New working-copy edits and index changes cannot replace the
old-side context of an already open patch.

The server keeps up to 128 context tickets in memory. Each ticket grants
access to changed paths in its commit range or to the recorded old blobs
for working-copy changes. The client must authenticate every context
request. Restarting the server expires tickets. Refreshing the patch
obtains a new ticket with a stable revision for the same source objects.

### Today sources and editors

Rust resolves `GET /v1/today/source` and `POST /v1/today/editor` using the
configured notes directory and the scope from the current Today snapshot.
An inbox item ID still refers to the first matching open checkbox. Moving
the line, retagging it or appending an update preserves its identity. The
preview includes up to four surrounding lines on either side. Wiki paths
come from the current item and each path component is opened without
following symbolic links. Linked notes have a 1 MiB read limit and a
100,000-character preview limit.

An editor opens in a split only if the anchor terminal is still running
inside the notes directory. With no anchor, Rex creates a notes space.
Brief editing prefers the dated JSON file, even when the JSON needs repair,
then tries Markdown. The optional `notes_editor` argument list requires
one `{line}` and one `{file}`. The server passes the resulting arguments
directly to the program, preserving literal braces in filenames.

### Today triage and inbox saves

Rust serves conditional reads and authenticated edits at `/v1/today`.
The server freezes up to seven ranked tasks per host day after brief
ingestion. A decision holds its slot until midnight. A background refresh
updates attention counts once a minute without claiming interrupted saves.
After a directory change,
attention hides counts tied to the previous notes folder until the new
counts arrive. The directory identity stays out of the attention payload.

With inbox commits enabled, the request revision covers the repository,
branch, inbox bytes and brief items. A temporary index builds the commit.
Configured hooks run in a separate worktree. The server records the pending
edit in SQLite before merging the inbox change under a Git reference lock.
A later interactive read can reconcile a staged or landed commit. An
unmatched hand edit stops recovery. Undo makes a new commit on the original
branch and preserves unrelated staged and unstaged files.

Run `COLLIE_TEST_INBOX_COMMITS=1 COLLIE_TEST_SERVER="$server" python3 scripts/test-today.py`
to check rejection, concurrency, branch changes, rollback and recovery.
Pass the desktop binary and an empty artifacts directory as arguments to
exercise the same flow through the UI. Use `COLLIE_TEST_SLOW_TODAY=1`
instead of the inbox flag to test navigation during a delayed historical read.

### Today brief scheduling and publication

Rust owns the automatic scheduler and authenticated `POST /v1/today/brief`.
Both launch paths claim one run per notes directory and local date under a
SQLite write lock. Automatic runs start on weekdays from 07:30 until 16:00
and skip any date with an existing file or run. Manual requests return the
existing terminal if a run is active. A new request can retry a finished
run one minute after its start.

Rust scans recent raw notes for uncited files, stages the prompt in a
private single-use ticket, and asks Rex for a new window in the last
surviving standup session or a new session. The terminal uses the same
Rust launch command as other agents. Only standalone legacy HQ runs the
Python scheduler.

`brief-example` and `check-brief` work without host state. The validator
checks the submitted JSON before publication, including duplicate fields,
timezones, reference types and duplicate actions. It reads up to 1 MiB
from a regular file and retains the original bytes.

`publish-brief` requires a registered standup run. It waits up to five
seconds for Rex to report the terminal, then rechecks the notes directory
scope, day, session, block, run state and timeout under the write lock.
The timeout includes five minutes per note to ingest. The command writes
a private temporary file in the briefs directory, syncs and renames it,
then marks the run ready and records the notification in one transaction.
The filesystem and SQLite have separate commit points. On startup and
every minute, Rust checks whether a run left a readable new brief before
marking a missing, closed or expired terminal as failed. Both completion
and failure dismiss the matching progress notice, leaving it in history.

`server/tests/brief.py` races two publishers and verifies a single ready
event. `server/tests/scheduler.py` holds a launch while four more requests
arrive and checks recovery across service restarts. The Rex fixtures open
the notification from the desktop client and check that the published
brief appears without switching terminals.

### Local command discovery

Run `collie-server --help` to list commands, or append `--help` to a
command such as `serve`, `ask` or `report-patch-link`. Rust prints usage
before opening state or starting the service. `collie-server claude` passes
every following argument to Claude Code, including `--help`. The installed
aliases also transfer `serve` directly to Rust before importing HQ modules.

### Agent hooks during an upgrade

Newly launched agents use a short shell command to select the current
Rust binary. After rollback to a legacy installation the same command
selects the original Python entry point. Selection happens before reading
standard input. Changing the hook command changes the launch stamp, so
an older session may offer to restart for updated hooks.

The installed `collie-hq` and `rune-hq` aliases use a shell launcher that
resolves the release and executes its Rust binary. Older agents can still
pass the same path to an explicit Python interpreter. That entry point
executes the same binary. The installer checks
that the staged binary selects the pinned Python interpreter for rollback.
It restores the old command paths before removing the current release link
so both kinds of hook can run between replacements.

Each new release stores the absolute interpreter path in a non-executable
`rollback-python` file. No Python HQ worker or modules are staged. Keep
previous installations intact for rollback, including any Python modules
referenced by their launchers. Rust parses command arguments once. Unknown
commands and invalid options return a usage error without starting Python.
Direct `collie-server codex-hook` and `collie-server claude-hook` calls accept
JSON on standard input even when the service is offline.

The Rust hooks check the terminal owner under the SQLite write lock. An
early question stays hidden until registration supplies the matching
conversation. Tool completions match the original approval signature and
never grant permission. Codex child turns have separate keys so their
completion cannot dismiss a sibling's question. A matching turn completion
updates the activity revision, excerpt, questions, optional preview and
brief job together. The service observes the commit through SQLite.

Rust handles SessionStart and implicit Codex switches back to a parent.
It discovers the Git checkout before taking the write lock, then rechecks
ownership and cleanup guards before transferring state or retiring approvals.
Returning from an archived fork requires matching local transcript metadata.
Review prompts use waits and the configured GitHub feed cache to identify a
unique pull request. Ambiguous references stay unlinked.
`server/tests/registration.py` compares these transitions with the Python
implementation in disposable Git worktrees.

Rust preserves Python’s floating-point spelling in approval identities so
that an agent can request permission before an upgrade and complete the tool
afterwards. For Codex Bash and patch approvals, only the command contributes
to the tool input identity. When a number could have lost precision, Rust
uses the original JSON integer digits to distinguish adjacent IDs and
normalizes integer `-0` to `0`. Outside Rex, Codex hooks drain stdin and
acknowledge the event without opening workspace state. Inside Rex, Rust reads
one complete event into memory, including tool output larger than 8 MiB.
Memory use scales with the provider’s event size. Malformed JSON and numbers
outside the parser's range return a generic error before opening the workspace.
The hook never logs its input or retries an event through another interpreter.
A session start requires a valid identity. Both providers ignore missing IDs
on later events. Codex rejects a malformed ID string and Claude ignores it.

The native turn brief monitor reads `turn-briefs.json` every two seconds.
Generation requires both `"decision_inbox": false` and `"enabled": true`.
Claude is the default source.
Codex replies require an explicit source selection and a Codex writer also
requires a model. Claude excerpts include recent prompts, agent text and
short tool descriptions. The monitor excludes tool results, hidden notes and
sidechains. Codex excerpts come from the exact Stop reply. The configured
writer receives the excerpt over stdin with tools disabled for Claude or
an ephemeral read-only scratch directory for Codex.

No SQLite lock is held while a provider runs. Success and failure both check
the queued generation. A newer prompt prevents publication of an obsolete
summary. Enrichment keeps existing question IDs and dispositions, and only
new questions can trigger a notification. Failed jobs wait ten minutes before
retrying. Standalone Python uses the same queue after rollback.

`server/tests/turn_briefs.py` runs both writer paths with disposable provider
commands. It checks prompt and schema parity, transcript filtering, same-second
job replacement, failure recovery and the resulting question cards.

`server/tests/hooks.py` runs through the server test suite. It removes
Python from the native command's search path, exercises both provider
directions across an upgrade, and compares completion records with the
Python implementation. The installer suite uses a saved hook command
before, during and after a release switch.

Run the hook comparison with a release build and a Python installation
that can run the legacy hooks.

```sh
python3 scripts/benchmark-hooks.py "${CARGO_TARGET_DIR:-server/target}/release/collie-server"
```

One Linux run measured 20 Codex turns per path after a warmup. Each event
started a new process with a disposable home, an existing conversation and
both Rex IDs in the environment. Times are median / p95 in milliseconds.
They cover local execution through SQLite commit and process exit. Session
registration, provider generation, SSH and device notification delivery
are outside this measurement.

| Event | Python HQ | Existing agent after upgrade | New agent after upgrade | Rust binary directly |
| --- | ---: | ---: | ---: | ---: |
| Prompt | 127.65 / 135.65 | 52.99 / 56.93 | 4.04 / 4.68 | 3.25 / 4.10 |
| Approval notice | 125.93 / 142.25 | 51.17 / 57.12 | 3.77 / 4.23 | 3.16 / 3.96 |
| Tool completion | 124.31 / 137.21 | 51.11 / 59.10 | 3.91 / 4.40 | 3.38 / 4.76 |
| Reply completion | 122.83 / 139.52 | 52.88 / 58.27 | 6.11 / 7.28 | 5.38 / 6.73 |

### Waits and alerts

The CLI and HTTP endpoints share wait validation and persistence. The host
interprets calendar expressions in its own time zone and rejects skipped
times. When the clock repeats an hour it chooses the next occurrence. Elapsed
durations use absolute seconds. An editor can retain a saved deadline only
when the wait ID still matches. Saving a link and updating the wait happen
in the same transaction.

Rust owns both monitors. Timers check
once per second, including while no client is connected. Pull request checks
run separately in batches of eight every 30 seconds and on HTTP saves.
GitHub queries run outside the database transaction. Results apply only to
the original active wait ID. A successful completion stores the result and
notification together and wakes live subscribers. Restarting reuses the
baseline and history. Standalone Python still runs its monitors on rollback.

The server integration suite blocks a disposable GitHub command while a
local timer fires, returns partial provider data, restarts the service and
checks that approval and merge notifications are recorded once. A separate
WebSocket test compares live and reconnected notification IDs.

For a desktop routing check, run `scripts/test-review.py <desktop-binary>
<artifact-directory>` with `COLLIE_TEST_NOTIFICATION_ROUTE=1` and
`COLLIE_TEST_SERVER` pointing to the Rust executable. Two disposable Rex
sessions receive timed alerts. The test follows a live terminal, resumes
an archived conversation, queues a click across a reconnect and falls back
to history for an unknown event. The Linux run injects the activation at
the UI boundary. macOS permission and banner handling require the Mac check.

### Android background delivery

With a configured service account, Rust handles registration and encrypted
delivery. A standalone
Python rollback reads the same device registry. Keep the Python push
dependencies installed while rollback is supported.

The server takes a baseline on startup, then checks SQLite for local changes
once per second. New completions, grouped questions and targeted waits use
the same identifiers as live attention. Delivery retries stay in memory for
up to ten minutes and stop when the event disappears. Restarting drops the
queue and skips existing history. Each attempt looks up the current binding
so queued messages follow token rotation and respect removal. A provider
outage can delay registration while an attempt finishes. It leaves the
attention stream and native Rex sessions independent.

The live listener and Firebase share a visibility check. When an Activity
is foregrounded, Android 0.2.255 and later suppress system notifications
for requests, waits and completions across all servers. In-app Activity
continues to update. The Firebase callback can run on a worker thread before
an Activity attaches. Its visibility check works without a live SSH reader.

Run `scripts/test-android-push.sh` with Cargo, Kotlin, Java and the legacy
Python push dependencies available. It decrypts both senders' messages
using the Android implementation and rejects changed bindings and damaged
messages. The server suite uses a disposable service account and simulated
delivery results. These checks leave actual Firebase delivery, notification
permissions and tapping through an alert to the [device checks](../android/PUSH.md).

### Live attention

1. The client gets the normal authenticated live attention snapshot. Only
   servers advertising `Collie-Events: collie.events.v1` enable the stream.
2. The client upgrades `/v1/events` on the same forwarded loopback address,
   presenting the bearer token and the `collie.events.v1` subprotocol. The
   server rejects browser origins. The host cannot choose a new destination.
3. The client sends `subscribe_attention` with the revision it decoded.
   The server confirms a match with `current` or sends an `attention` snapshot.
   Each update replaces the whole snapshot. Slow readers can skip superseded
   states and still converge. Commands remain on HTTP.
4. A single read-only observer checks SQLite's data version every 200 ms
   while subscribed. A commit schedules a new snapshot. A four-second
   reconciliation covers time, filesystem and background state changes and
   keeps review and archive maintenance running during the migration.
   Unchanged snapshots stay on the host. A refresh request explicitly asks
   for confirmation. The server pings every 15 seconds.
5. On stream failure the client discards its old HTTP validator. After a
   confirmed subscription drops, it requests a full snapshot immediately,
   including for a hidden alert listener. It can upgrade again as soon as
   the host advertises support on a successful read. This fast retry is
   available once per 15 seconds. Unconfirmed subscriptions and repeated
   drops require a 15-second cooldown before another upgrade. Older hosts
   keep conditional HTTP reads.
6. A hidden Android window keeps the attention subscription while the live
   listener has permission and push is unavailable. It drops Review, Today,
   Engineering and Epic subscriptions and stops starting archive reads.
   If push takes over or permission is revoked, the hidden reader closes
   its socket and waits for a change in demand without a polling timer.
   HTTP fallback uses the existing background backoff.
7. While the Activity is stopped, the attached Android alert service can
   wake disconnected Rex workers and request a fresh attention snapshot
   after a network handoff. The Activity handles foreground changes. Only
   the Activity updates metering. Both callbacks ignore the initial network
   and reject stale notifications after replacement. Run
   `scripts/test-android-host.sh` for simulated transitions and JNI checks.

Run the lifecycle checks from the Collie repository root with the release server built.
The first command simulates screen and permission changes on a local socket.
The second uses the real server, command-line question and answer, and
Android notification tracking code with disposable state and an empty PATH.

```sh
cargo test --locked --lib hq::events::tests::lifecycle
COLLIE_TEST_SERVER="${CARGO_TARGET_DIR:-server/target}/release/collie-server" \
  cargo test --locked --lib native_background_question_posts_once_and_clears_on_answer -- --ignored
```

These tests stop at the Android delivery boundary. Use the device checks
above for notification display, tap handling and OS background limits.

### Engineering Brief

The authenticated Rust endpoint `POST /v1/today/engineering` owns editions,
saved stories, recommendations and votes. Only Generate starts research.
SQLite records the run before the provider starts, so clients presenting
the same previous run ID cannot start two jobs. A newer run supersedes an
interrupted one after 16 minutes. Only the latest run can publish.

The host runs Codex with web search enabled, shell access disabled and a
read-only sandbox in a temporary directory. The prompt includes recent
edition history, topic preferences, configured public interests and sources,
and validated Rex and Rune version identifiers. The checkout path stays on
the host. Each proposed URL must match a completed search result before
the server groups alternate links to the same paper, video or podcast.
The provider supplies a lesson identifier, news or discovery classification,
and integer excerpt offsets. The server checks the date window and excerpt
bounds before resolving recommendations. It prefixes media summaries with
the excerpt range, keeping the original URL and full duration. The lesson
identifier stays in the stored story JSON for two-edition comparisons.
Existing rows without it contribute their summaries to the comparison.
Publication and its notification commit together. A failed search leaves
the previous edition available.

The event handshake advertises `Collie-Engineering: v1` separately from
`Collie-Workspaces: v1`. With both capabilities, the open reader watches
`engineering` on the attention socket. Generation, completion and story
edits invalidate the page across clients. A covered mobile reader waits
until visible to reload. During generation, the reader also checks progress
every 60 seconds on a healthy subscription or every 12 seconds on older
servers and during fallback. Closing the reader drops its subscription.

Run `cargo test --manifest-path server/Cargo.toml --locked engineering`
to exercise the native service with fake Rex and Codex commands, legacy
editions and WebSocket subscribers. The client negotiation test runs
with `cargo test --locked --lib engineering_requires_negotiation`.
Neither test sends a live research request.

### Epic subscriptions and source recovery

Rust serves the run index and graph at `/v1/epics` and `/v1/epics/detail`.
The index and selected graph have independent requests and error states.
The client keeps the last successful graph during a failed refresh. A
`Collie-Epic: v1` upgrade enables `watch` for `epic`. While a view is open,
a shared observer checks local ledger metadata, cached source results and
Review revisions every two seconds. Observation never starts provider
requests. Clients retain conditional reads every 60 seconds, retry pending
sources after six seconds and fall back to ordinary polling on disconnect.

Each progress file is limited to 2 MiB, 500 stories and 4,000 dependencies.
GitHub checks run in batches of 20 with a 90-second cache. Jira uses HTTPS
credentials or an explicitly enabled ACLI reader. Issue results expire after
120 seconds and titles after an hour. Background readers preserve prior
results during outages. Epic reads the shared Review snapshot.
Rust and Python share the on-disk caches across upgrades and rollback.

Run `cargo test --manifest-path server/Cargo.toml --locked epic` to check
source parity, cache reuse, external writes and reconnects. With
`COLLIE_TEST_SERVER` pointing to the server binary, run
`scripts/test-epic.py <desktop-binary> <artifact-directory>` with one of
`COLLIE_TEST_EPIC_TRANSPORT=1`, `COLLIE_TEST_EPIC_SCALE=1` or
`COLLIE_TEST_EPIC_INDEX_SCALE=1`. A Linux debug run mounted 104 of 500
stories (9.79 ms median, 10.34 ms p95) and 26 of 320 runs (6.03 ms median,
6.76 ms p95). Rune flagged extra commits during scripted scrolling. These
measurements cover the desktop fixture only.

### Review and Today subscriptions

The WebSocket upgrade response advertises `Collie-Workspaces: v1`.
Clients that see it send `watch` requests with `workspace` set to `review`
or `today` and an `enabled` boolean. The first `workspace_changed` event
confirms observation and closes the gap after the initial HTTP read. A
new revision prompts a conditional GET of that workspace. Independent
workers keep reads off the socket thread. A null revision or a disconnect
resumes ordinary HTTP timing. Explicit actions keep their full receipts.
Older servers and older clients can continue using attention alone.

Only active views subscribe. The server shares one observer per Review or
Today workspace and checks inputs every two seconds while subscribed. Successful workspace
commands also wake the corresponding observer. Review reads provider
generation and refresh status plus local snoozes, seen markers and terminals.
Rust handles Review feed assembly, seen markers, snoozes and local registry
actions. Approval and removal recheck the selected revision before invoking
`tuicr-reviews`, then request a refresh of the provider cache.

Collie Server checks saved and agent reviews independently at one-minute
intervals. GitHub refreshes run every five minutes during configured work
hours, with up to four repositories in flight. Manual refresh can run outside
those hours. Readers keep the last successful snapshot for a failed source.
The feed returns up to 3,000 rows and reports truncated searches. The server
also checks up to 60 linked PRs outside the feed in batches of 20. An
incomplete reply preserves the last known result. Confirmed merges and
closures remove the PR. The version 1 cache in `review-feed.json` is limited
to 16 MiB and remains readable by Python after rollback.

Run `cargo test --locked --manifest-path server/Cargo.toml --test live review_state`
to compare the feed with Python, verify which process invokes each provider,
and check registry recovery and linked PRs. For the desktop workflow set
`COLLIE_TEST_SERVER` to the absolute Rust executable path when running
`scripts/test-review.py`. Check for `Review fixture started Collie Server`.

Rust also resolves authoring agents and branch PR suggestions. A match
requires the exact head repository and branch. Authoring checks use live
Rex directories and exclude archived sessions and background viewers.
They inspect at most six terminals concurrently with a five-second deadline.
Branch lookup checks origin and upstream, honors the configured push remote,
rejects ambiguous push URLs and rechecks the terminal and Git checkout
after GitHub replies. A changed checkout returns HTTP 409. Partial results
and lists longer than 12 candidates carry a warning. Run
`scripts/test-review.py <desktop-binary> <artifact-directory>` with
`COLLIE_TEST_SERVER` and either `COLLIE_TEST_REVIEW_AUTHORING_AGENTS=1` or
`COLLIE_TEST_PR_INSPECTOR=1` for the fork and branch-switch scenarios.

Rust loads PR facts and discussion concurrently at `/v1/review/pull`.
Up to three reads can run concurrently. A 128-entry cache retains results
for two minutes. `/v1/review/pull/refresh` bypasses the cache. A slow read
cannot replace a newer cached result. Discussion failures leave the PR
facts available. The server fills missing replies with up to four pages
of 30 comments per thread. If a page fails or the count disagrees, it
keeps the original sample and suppresses unread claims until a successful
refresh. The copy budget is 4 KiB per comment and 128 KiB per discussion.
Run `cargo test --manifest-path server/Cargo.toml --locked review_state`
for the full response comparison with Python. The desktop inspector
fixture also exercises a failed page and overlapping refreshes.

Today observes the host clock, current brief and inbox metadata, SQLite
triage, brief runs and agent references. It never invokes an interactive
Today read to probe for changes because that could consume a recovery
receipt. Historical dates retain the earlier HTTP cadence. Both workspaces
reconcile at least once a minute on a healthy active stream to catch
changes such as a notes repository switching branches. Hidden Android
views suspend passive requests. Workspace events never confirm attention
health or wake an unrelated server.

The Linux SSH preflight opens both views, writes a new brief in the
disposable notes folder and requires it to appear within six seconds
with the normal HTTP intervals set to fifteen seconds.

### Host read benchmark

Build the release server and run the comparison from the Collie repository root.

```sh
cargo build --manifest-path server/Cargo.toml --release --locked
python3 scripts/benchmark-server.py "${CARGO_TARGET_DIR:-server/target}/release/collie-server"
```

The benchmark starts each server separately on the same disposable workspace
and checks decoded responses for equality. A Linux run with 30 live tasks,
1,505 archived tasks, 512 tasks on the first archive page and 50 fresh
loopback HTTP connections per case measured the following times in ms.

| Read | Python median | Python p95 | Collie Server median | Collie Server p95 |
| --- | ---: | ---: | ---: | ---: |
| Live | 3.00 | 3.45 | 0.90 | 1.26 |
| Live unchanged | 2.72 | 3.27 | 0.82 | 1.09 |
| Archive | 10.01 | 11.97 | 5.42 | 6.52 |
| Archive unchanged | 10.16 | 12.87 | 5.24 | 5.70 |

An earlier Rust build measured 3.63 ms for the median live read. Reusing
SQLite readers and prepared statements brought it to 2.35 ms. Each reader
starts a fresh transaction and verifies the database version. No complete HTTP response
is cached. The fixture uses synthetic Codex rows with known checkout roots.
These are local HTTP measurements. They exclude SSH, client rendering,
provider processes and mobile network conditions.
