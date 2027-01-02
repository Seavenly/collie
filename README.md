# Collie

See [GitHub releases](docs/releases.md) for prebuilt downloads, local Mac
signing, updates and rollback. [Cut a release](docs/releases.md#cut-a-release)
with `./scripts/release.sh`. Add `--dry-run` to see affected components or `--help` for overrides.

A native workspace for managing Rex terminals, responding to agents, and
reading task reports. The interface and terminal grid run on the client. Rex keeps the
sessions and processes on the server. Collie draws its interface with the
[Rune](https://github.com/anomalyco/rune) UI framework.

Collie Server supplies agent tracking, alerts, reports, Today and Review.
Rex handles terminals independently. See [connectivity and migration](docs/connectivity.md)
for transport measurements, installation and rollback.

## One command

Use `collie` from the shell or an agent. The [server installer](#install-collie-server)
sets up `~/.local/bin/collie`. Include that directory on your PATH.
To register an installed desktop app, run the matching command once from its final location.

```sh
# Linux, from the unpacked desktop directory
./collie install-desktop
# macOS
"$HOME/Applications/Collie.app/Contents/Resources/collie" install-desktop
```

`collie open` starts the local desktop. Use `collie open --host dev` to show
a saved server by its unique name, or `collie open 'collie://k7m2/epic/COL-123'`
to follow a reference. In SSH and Rex terminals the latter prints a clickable
link so you can choose where to open it. A bare `collie` opens a registered
desktop locally and shows help on a server-only host.

Server commands such as `collie serve`, `collie ask` and `collie update-task`
always use the server installation on the machine running the command.
Desktop updates never replace that executable. Android uses the shared client
library and needs no shell launcher.

## Server health

Open **Servers → a connected server → Health** to see CPU, memory, disk
space and build memory when available. Choose 1h, 6h, 24h, 7d or 30d.
Tap or drag horizontally to compare readings at the same time, or focus a
plot and use Left and Right. Choose Latest or press End to resume live
readings. The line shows the average and the lighter vertical strokes show
the spread. Open Events for restarts, server version changes, pressure and
recovery. Select an event to inspect its time. Times use the device clock zone.

The server samples every five seconds even when the phone is disconnected.
The private health.sqlite3 file in the Collie state directory retains five-second
samples for one hour, 30-second summaries for one day, one-minute summaries
for seven days and five-minute summaries for 30 days. Each summary preserves
the lowest, highest and weighted mean reading. The newest half-minute can
be lost on shutdown. Gaps include downtime. An older server needs an update
for this view. Data Saver uses manual refresh after the first read.

Open **Top processes** for the five busiest processes belonging to the
server user. The first reading ranks by resident memory until CPU deltas
are available. A fully busy core is 100% for a process. Names stay out of
stored history, alerts and copied diagnostics. **Host details** shows live
connection state and additional counters. Linux reports available memory.
On macOS the graph shows free plus inactive memory, which has different
semantics. Host memory and a Linux build group's limits can differ.

The disk graph uses the filesystem containing Collie Server state. A separate
local build volume appears when the build cache is on another device. The
default cache is ~/.cache/collie-build. Set COLLIE_HEALTH_BUILD_DIR in the
server environment to use another local directory. COLLIE_HEALTH_RESERVE_MIB
overrides the default 10 GiB reserve detected with ~/.local/bin/collie-build-safe.
The reserve is advisory. The build guard still checks every build path.
Linux also checks the user's colliebuild.slice on cgroup v2. Set
COLLIE_HEALTH_BUILD_GROUP to the local group directory for a different setup.

On Android with active push, enable **Resource alerts** separately for each
server in Health. The setting starts off. The server reports sustained low
disk space, Linux memory stalls with low available memory, persistent build
throttling and observed build group memory kills. Normal high CPU use does
not trigger alerts. Open a warning to return to the corresponding server.

Disk warnings start below the smaller of 5% free or 2 GiB, or when build
space falls below 120% of its reserve. Linux memory warnings require both
less than 5% available memory and at least 5% memory stall time. These
conditions and repeated build throttling must persist for one minute.
Two minutes of recovery rearm the warning and cancel pending retries.
Build group memory kills are reported immediately. Delivery is best effort.
A stopped server cannot send an outage alert.

## Check for updates

Open **Settings → Updates** or search Commands for **Check for updates**.
Stable is the default. Preview includes prereleases. Collie remembers your
choice per profile. It checks shortly after startup and every six hours
while open. Automatic checks wait while Android is in the background or
Data saver is active. A dot beside Settings signals a Collie update.
You can still check manually at any time. Downloads and restarts require
your approval. Collie
uses public GitHub Releases without a GitHub login or an SSH connection to
a particular update host. Only packages with a matching signed manifest
and platform are eligible.

For a single host use **Servers → your server → Updates**. Collie shows
the running Rex version and checks the upstream stable version. It never
installs or restarts Rex. Collie Server upgrades require a managed install,
Python 3.10+, access to public GitHub downloads on the host and permission
to execute the update helper over pinned Collie SSH or a local installation.
Terminal-only and explicitly disconnected hosts are left alone. If the
Collie Server check fails, the row shows a red ×. Open **…** for
diagnostics or use the refresh icon beside the host to retry just that check.
The time above the list is the last successful
release catalog check in UTC.

Use **Settings → Servers** to manage connections. **Settings → Updates**
shows installed versions for this device and each server. A checkmark
means the installed version matches the selected release. A build from a
checkout shows **Local build** with its commit instead. See
[local development builds](docs/releases.md#local-development-builds). Rex always uses
its stable channel. See [GitHub Releases](https://github.com/Seavenly/collie/releases)
for release notes and earlier versions.

Each host becomes actionable as soon as its status and package are ready.
When at least two servers have updates, **Update all** lists the
eligible hosts and exact version changes for confirmation. The review also
explains exclusions, including hosts still checking. Collie restarts one
server at a time and verifies its running version before continuing. A
failed check, lost connection or changed profile stops the queue. Completed
upgrades remain installed. The panel keeps per-host results, including
skipped servers, until the next server operation or client exit. Closing the
dialog keeps the queue running. Keep the client running for the whole batch.
A server already updating can finish if the client exits.

Review the version and confirm the service restart. If the client
disconnects, reopen Updates to see the outcome. The managed installer checks
compatibility and service health and attempts to restore the previous
version on failure. Open the server’s **…** menu in Updates to roll back
using the saved recovery record. If the service is down, available recovery actions appear
directly on the host. Keep previous release directories while existing hooks
refer to them.

For the first manual installation and recovery, see [releases](docs/releases.md).

## Run on Android

Build the same Collie client for Android and connect over SSH through NetBird.
Follow [Android setup and build instructions](android/README.md).
Publish Android with `./scripts/release.sh android`. GitHub Actions builds,
verifies, signs and publishes the APK. See [releases](docs/releases.md) for
previews, explicit local builds and recovery.

## Connect several Rex servers

Open **Settings** in the Flock sidebar and choose **Servers**, then **Add server**.
The connection indicator also opens **Servers** directly.
On a phone the indicator is in **Details**. Give each server a short name.
Once you save a second server the indicator shows how many are online.
With multiple servers, the same name and color appear in Sessions and the
terminal header. Choose a server and select **Edit server** to change its
name, device icon or color. These preferences stay on this device.
Choose a server to inspect connection details, disconnect, rename or remove it.
Opening its controls keeps the current task in place. Choose **Open workspace**
to switch to a connected server.
The original connection stays available and can be disconnected.

- On desktop, **Collie SSH** uses a separate Ed25519 key for this installation.
  Choose **Copy SSH public key** and authorize that public key on the host.
  Paste a setup code from `scripts/collie-setup.py` or enter the connection
  details. Verify the host fingerprint against a trusted copy before saving.
  **Auto-connect Collie Server** reads the token over SSH. For terminals alone, turn it off
  and leave both Collie Server fields blank. Collie checks the connection before saving.
- Choose **Local socket** for a local Unix socket. Enter the absolute Rex
  socket path. For agent features, use a Collie Server URL such as
  `http://127.0.0.1:8765`. Specify the absolute path to the token file on
  the client. Both Collie Server fields can stay blank for terminal access.
- Android uses the phone's SSH key and the host's fingerprint. Follow
  [Android setup](android/README.md#connect-another-server). New Android connections
  retrieve Collie Server credentials over verified SSH by default. On the Rex server, run
  `python3 scripts/collie-setup.py --install-server` to start the existing
  service or install [Rust Collie Server](#install-collie-server) on a new host.
  The setup code contains no credentials. For background alerts, use
  [direct push](android/PUSH.md#add-push-to-another-rex-server) or opt
  personal hosts into the [private relay](docs/personal-push-relay.md).
  Pairing alone does not configure the sender.

Collie keeps one list of agents, spaces, pinned tasks, alerts and archived
conversations. Finder, Archive and Notifications show the server name.
Combine a server name with a search term to narrow the list. For example,
search for `office release` to find release tasks on the Office server.
Selecting a task switches the live terminal. Other servers continue
to supply catalog and alert updates. **New** defaults to the current server.
Choosing a different server clears the inherited directory and destination
space. A split stays with its original terminal. Running processes stay
on the server that created them.

Use **Make primary** in the server's settings to choose the
primary Collie Server. Today, Review and Epic use that source. Disconnecting it leaves
those feeds unavailable until you reconnect or choose another primary.
An alert for a daily brief on another server stays in Notifications.
Make its server primary to open the brief.
In **Usage**, **All hosts** adds the servers together and counts an account
seen from several of them once; each server also has its own tab.

The original socket, SSH bundle or Android profile and existing task keys stay
in place. Collie remembers enabled connections and the selected terminal on
this device. A network outage triggers retries. **Disconnect** stops retries
until you explicitly reconnect and leaves the remote processes running.
Desktop stores the extra server settings in `servers.json` under the Collie
configuration folder for the current profile. It records token file paths only.
With Collie SSH, changing the Collie Server port or token, adding agent
features or switching back to terminal-only access keeps the current Rex
terminal connected. A failed save leaves the previous connection in place.
To change a server's endpoint or host key, remove it and add it again. The new
connection gets its own identity and cannot inherit the old host's drafts.

## Run on your MacBook

Prerequisites: Apple's Command Line Tools (`xcode-select --install`),
[Rustup](https://rustup.rs), and access to the Rex host.
No Rex installation is needed on the Mac. To run the Rex server on the Mac
itself instead, see [Run Rex on the same Mac](#run-rex-on-the-same-mac).

### Set up a second Mac

From the repository root, launch `./scripts/run-mac.sh --demo`. Under
**Servers → Add server**, copy the Mac's SSH public key and authorize it
on the Rex host. Run `python3 scripts/collie-setup.py` on the host, verify
the fingerprint independently and save the public setup line as
`~/.config/collie/setup.txt` on the Mac.

For agent features, copy the server token over a trusted connection.
The example uses the default state directory and assumes you have
SSH access to your server account for the copy.

```sh
REX_HOST='your-rex-ssh-host'
SERVER_TOKEN="$HOME/.config/collie/server.token"
mkdir -p -m 700 "$HOME/.config/collie"
(umask 077; scp "$REX_HOST:.local/state/collie/server/token" "$SERVER_TOKEN")
chmod 600 "$SERVER_TOKEN"
COLLIE_APP="$HOME/Applications/Collie Work.app"
./scripts/package-mac.sh --collie-ssh "$HOME/.config/collie/setup.txt" \
  --server-token "$SERVER_TOKEN" --output "$COLLIE_APP"
```

Omit `--server-token` if you only need terminals. The first build downloads the
pinned dependencies and may take several minutes. After packaging, check the
connection, then open the app.

```sh
"$COLLIE_APP/Contents/MacOS/collie-desktop" --check-connection
open -na "$COLLIE_APP"
```

The check reports the Rex version, Collie Server status, and counts of tracked live Claude
and Codex conversations. A zero count can mean there are no tracked sessions
running. Launch an agent from **New agent** in Collie and send its first prompt
to verify registration. For Codex, review the hooks in `/hooks` first.

### Run Rex on the same Mac

When Rex.app runs its server on the Mac, Collie connects to that server's
local socket and Collie Server runs on the Mac as well, with no SSH. Start Rex.app
first so the server is running, then confirm its socket:

```sh
REX_SOCKET="$HOME/Library/Application Support/rex/server.sock"
test -S "$REX_SOCKET" && echo "Rex server is running"
```

Install [Rust Collie Server](#install-collie-server) from this directory.
Back up an existing workspace first and check its schema as described below.
Use Python 3.10 or newer for the installer and have Cargo on your PATH.
The installer keeps an existing executable at `~/.local/bin/rex` or links
the CLI inside Rex.app. Set `REX_CLI` if the CLI lives elsewhere.

```sh
python3 scripts/install-server.py
```

The user LaunchAgent is named `local.collie.server`. On a fresh install
it starts `~/.local/bin/collie serve` at login. Collie Server creates
its token in `~/.local/state/collie/server` on first start, so the
app reads it there and nothing is copied. Package the app against the local
socket:

```sh
COLLIE_APP="$HOME/Applications/Collie.app"
./scripts/package-mac.sh --socket "$REX_SOCKET" --output "$COLLIE_APP" \
  --server-token "$HOME/.local/state/collie/server/token" --rex-cli "$HOME/.local/bin/rex"
"$COLLIE_APP/Contents/MacOS/collie-desktop" --check-connection
open -na "$COLLIE_APP"
```

Without `--output`, the bundle is named after its version, such as
`Collie 0.508.0.app`, so several versions can sit side by side.

For a server upgrade, rerun `python3 scripts/install-server.py` after the
backup and schema checks. For a client upgrade, quit Collie and build to an
unused destination with the existing settings. Keep the previous bundle
until the connection check and Finder launch both succeed.

```sh
NEXT_APP="$HOME/Applications/Collie Next.app"
./scripts/package-mac.sh --from-app "$COLLIE_APP" --output "$NEXT_APP" &&
  "$NEXT_APP/Contents/MacOS/collie-desktop" --check-connection &&
  open -na "$NEXT_APP"
```

The default log is `~/Library/Logs/collie.log`. To undo the most recent
server installation, use the [rollback instructions](#install-collie-server).
On a fresh install this unloads the agent and removes its managed files.

Collie Server uses Linux procfs to detect live conversations.
On macOS, [Archive resume](docs/connectivity.md#archive-resume-and-restart)
uses the registry of tracked sessions and can't detect an untracked
conversation that is already running.

To move a Claude conversation that's running in Herdr, use `collie-adopt` from
the dotfiles `bin/`. `collie-adopt --list` shows Herdr terminals that run Claude.
`collie-adopt t78` quits that conversation in Herdr, resumes it in a Rex tab with
Collie Server's Claude hooks so Collie tracks it, and removes the Herdr terminal once the
Rex copy is running. The tab opens in the Rex session named after the
conversation's Herdr space, which is created if it's missing. Run with no
argument inside a Herdr terminal to move that conversation. Inside Claude,
`! collie-adopt` moves the current session once its turn ends. A working
conversation is moved only with `--wait`, after its turn ends. If any step
fails before Claude resumes in Rex, the Herdr terminal stays as it was.

The conversation keeps the name Herdr lists it under, and a later Claude title
won't replace it. A Herdr wait on the tab, until a time or until cleared, becomes
the same wait in Collie. The pull requests Herdr shows for it are
linked in Collie, less any you hid in Herdr. An epic it drives needs nothing
copied: Collie reads the same epic run, which names the conversation.

### Run directly from source

The launcher fetches the pinned Rune source and Zig toolchain and builds the
app. The first build takes several minutes. When the Rune pin changes, the
launcher preserves the old downloaded source under `.deps/` and installs the
new snapshot.

For **Collie SSH**, choose **Servers → Add server → Copy SSH public key**
on the Mac. Authorize that key on the Rex host. Run
`python3 scripts/collie-setup.py` on the host and save the public setup
line to a file on the Mac. Verify
the fingerprint over a trusted channel before connecting. Use a separate
local token file for Collie Server.

```sh
./scripts/run-mac.sh --collie-ssh "$HOME/.config/collie/setup.txt" \
  --server-token "$HOME/.config/collie/server.token"
```

This uses the same embedded SSH client as Android. Rex and Collie Server
reconnect independently. Omit the token option for terminal access alone.
With a token, Collie Server defaults to port 8765. Use `--server-port` for a
different port. Append `-- --check-connection` for a connection test.
If the token file is unavailable, Rex still opens. Restore the file and
choose **Retry now** in the server settings.

Other modes:

```sh
# Try the native interface without a server (clearly labeled demo data).
./scripts/run-mac.sh --demo

# Connect to a Rex server already available on a local Unix socket.
./scripts/run-mac.sh --local /absolute/path/server.sock

# Render a deterministic demo screenshot and element tree, without a window.
./scripts/run-mac.sh --demo -- --snap demo.png --tree demo-tree.json
```

For direct execution, set `COLLIE_SOCKET` and run `target/debug/collie-desktop`.
`COLLIE_DEMO=1` selects the fixture scene and does not connect to Rex.

To open Collie from Finder, build a versioned `.app` in `~/Applications` on the
Mac. Connect to the host in Rex first, then pass its Unix socket. An optional
Collie Server token and Rex CLI enable agent, Review, Today, and Epic features.

```sh
./scripts/package-mac.sh --socket /absolute/path/to/rex.sock \
  --server-token /absolute/path/to/server.token --rex-cli /absolute/path/to/rex
```

Run `./scripts/signing-identity-mac.sh` once per Mac before packaging. It adds
a self-signed code-signing certificate, "Collie Local Signing", to the login
keychain, and the packager signs each bundle with it. macOS keeps grants such
as microphone access against that signature, so they last across builds.
Without it the packager signs ad hoc, with a warning, and each build must be
allowed again.

Pass `--binary /absolute/path/to/collie-desktop` to package a native build of this
source version. The packager checks the executable before creating the bundle.
Every bundle gets `assets/Collie.icns` for the Dock and Finder. Run
`./scripts/make-icon.sh` on a Mac after updating `assets/icon.png`. The source
is a 1024 × 1024 RGBA PNG with an 824-pixel tile centered on it. Commit the
source alongside the regenerated icon and `assets/logo.png`.
Run `target/debug/collie-desktop --version` to identify a build without opening it.
From a Mac terminal, `open -na "/absolute/path/to/Collie VERSION.app"`
launches that version in a new window even if an older version is open.
Add `--args --profile preview` to open it with separate local Flock
settings, including the panel sizes, selected terminal, and repository pins.
The profile name appears beside Collie. Both windows connect to the same
server, so terminals and actions such as archiving a task are shared.
The app bundle points to the token file on your Mac. To package the demo,
use `--demo` in place of the connection options.
To build a new version with the same connection settings as an existing
packaged app, use `./scripts/package-mac.sh --from-app "/path/to/old.app"`.
The new bundle uses the version in the new source. The original stays in
place, and the server token file stays at its configured path.
When the socket belongs to a Rex server on this Mac, Collie connects to
Collie Server on `127.0.0.1` directly. It checks that Rex reports Collie's own
process as the socket peer and that Rex's host ID sits beside the socket, as
it does in Rex's state directory. Any other socket, such as one forwarded from
another machine, uses a Rex port forward held in a temporary
"Collie Server connection" session. If that forward ends, Collie tries to reopen
it through the configured Rex socket and keeps displaying the last loaded
workspace data. `--check-connection` reports which path it used.

To open a pinned **Collie SSH** connection from Finder or the Dock, first
authorize the desktop public key from **Servers → Add server → Copy SSH
public key** on the Rex host. Run `python3 scripts/collie-setup.py` on
that host. Transfer the single public setup line to a file on your Mac
and verify its fingerprint against the host's Ed25519 key over a trusted
channel. Package it with the same embedded SSH client used on Android.

```sh
./scripts/package-mac.sh --collie-ssh "$HOME/.config/collie/setup.txt" \
  --server-token "$HOME/.config/collie/server.token"
```

The bundle stores the public endpoint and the path to your token file.
The device key stays in the local Collie configuration directory. A setup
code generated with `--include-server` is rejected. Omit `--server-token` for a
terminal-only bundle. The desktop app opens separate SSH transports for
Rex and Collie Server. Run the bundled executable with `--check-connection`
to verify host trust and both endpoints. `--from-app` preserves the pin
even after you remove the original setup file. When you launch a pinned app
from a shell, it uses the bundled Rex and Collie Server settings even if
the shell still has `COLLIE_SOCKET`, `COLLIE_SERVER_URL` or a token file set.
To use a local socket instead, run `scripts/run-mac.sh --local PATH`.

If the app cannot read its connection settings, the original connection
stays offline. Restore the app from a known good copy or rebuild it with
the verified setup file, then reopen it. Both the app and `--from-app` look
for the older `rune-rex.json` only when the `collie.json` entry is absent.

Older bundles configured with a system SSH alias must be repackaged with
`--collie-ssh`. Collie does not import aliases or system SSH credentials.

## Try it

The connection indicator distinguishes a terminal-only profile from a Collie Server
interruption. If Collie Server is recovering while Rex stays connected, the workspace
tabs remain available and connection details show the age of cached attention.
Once Collie Server is connected, its background reads can miss one check without changing
the connection indicator. Repeated failures show **Collie Server recovering**.

1. In **Flock**, choose a task under **Agents**. Open **All spaces**
   to show one or more kinds of work together, such as Design and Android
   in the same repository. Each space is a Rex session. Its count shows live
   agents. A diamond marks work needing attention. Choose **Done** to keep
   the selection, or **All spaces** to clear it. Filtering keeps the current
   terminal open. The notice above Agents reveals requests outside the filter.
   Flock starts with all spaces on each launch.
   Open **…** beside a Space in the picker, right-click it or hold it on touch.
   Choose **Rename space**, change its color for this profile, reorder it on
   Rex or choose **Set as default space**.
   At startup, Collie Server creates an empty **default** Space or reuses
   an existing **default** or **Default** Space. It remembers the Rex
   ID through renames and reordering. Existing agents and shells stay put.
   Each profile can override the host default. Older profiles adopt the host
   default on upgrade because they saved automatic and manual choices alike.
   Use **Set as default space** again to keep a previous preference.
   Other Spaces get small colored labels before task titles, except under
   Space headings.
   Changing the default keeps every task in place. If an archived agent’s
   original Space is gone, an updated Collie Server uses the default Space on
   that server when resuming it.
   Choose **Remove space…** and review the counts before confirming. To
   remove the default Space, choose another default first. If the host's
   original Space is gone, the next server startup provisions it again.
   Move any untracked agent or background viewer elsewhere first.
   Collie archives tracked agents
   before stopping plain terminals. Running commands are interrupted. If a
   step fails, completed steps remain in effect and you can review the
   remaining panes before retrying. Removal leaves project files alone.
   **+ New space** creates a named space. Turn on **Open a shell** if you want one.
   With one Space selected, **New agent** and **New shell** default to it.
   With all or multiple Spaces selected, **New agent** uses the destination
   host’s default Space, even when you are viewing an agent in another Space.
   Choose a different destination in the launch dialog if needed.
   **Sidebar options** groups the filtered agents by space or by status.
   The same action is available in the command palette.
   **Terminals** below Agents lists shells in the selected spaces. Both
   sections scroll independently and remember their disclosure state.
   With a sidebar row focused, use the arrow keys to move, **Tab** to switch
   sections, and **Escape** to focus the terminal. In a shell-only workspace,
   **Return** on a space folds or unfolds its shells.
   Use **Shift-Up** or **Shift-Down** to move the focused space, shell tab,
   or agent. In Sessions, drag an agent across other rows in its group. On
   touch, hold until the row lifts, then drag. Release at the insertion line.
   A quick swipe scrolls. Release a hold in place or right-click for **Move up**
   or **Move down** to reorder within its group. Only available directions
   appear. Use **Pin to top** to keep agents together across status changes.
   Space and shell tab moves update the order shared by Rex
   clients. Their right-click menus also offer move and rename actions.
   With Rex API revision 24 or later, click the colored space name on a
   desktop row or open the agent or terminal context menu to move the whole
   tab, including its split panes, to another space on the same server.
   Choose **New space…** to name a destination as you move. The command
   palette also offers **Move tab to Space…**. Reports and PR links follow
   the task. **Open shell here** on an agent opens a shell beside it in its
   working directory. **Undo terminal close** in the palette restores a
   recently closed ordinary terminal with its process still running, while Rex
   holds it for about a minute. Archive and resume handles tracked agent tasks.
   **Left** folds Settled or Archived. **Right** opens the section, then moves to its first row.
   Use **Right** on an agent without linked PRs to preview its terminal and
   keep the sidebar cursor. Press **Enter** to focus the terminal.
   Wide layouts keep shells in the sidebar and leave the top of Flock clear.
   Tracked Claude and Codex tasks move to **Working** after a prompt. An open
   inbox decision or asynchronous Codex question keeps its solid reply bubble
   beside the working ring. Hover for the question count or select the bubble
   to open the oldest question. The red diamond returns when the turn ends
   if a question or decision is still open.
   Terminal prompts and approvals still take priority. Otherwise a completed reply
   appears under **Done** until you open the task or click its terminal.
   The time beside a tracked task shows how long it has been working or how
   long its newest reply has been unread. Idle tasks with confirmed open PRs
   stay visible under **Waiting on**. An eye beside a note means a background
   shell is watching for changes. An hourglass marks an explicit wait.
   Hover over either icon for the full description. The task row
   surfaces changes requested, failing checks or conflicts, and unread feedback
   ahead of routine PRs when several are linked. **Shift-R** on a focused agent
   opens its review with that same agent alongside the patch.
   Reorder a focused task row with **Option-Up** and **Option-Down** (**Alt**
   on Linux). In **By status**, untimed
   holds use this order and timed holds follow in deadline order. Hover a timed
   hold for its deadline in the Rex host's timezone.
   Pin a task you want to keep in view with **Shift-P** on its focused row,
   **Pin to top** in its right-click menu, or **Pin this task to the top** in
   the command palette. In **By status**, pinned tasks gather under **Pinned**
   above every other group and stay there whatever their state. Each row's mark
   and second line still show whether it needs you, works, or waits. In
   **By space**, pinned tasks lead their space and show a pin. Pinned tasks keep
   your Option-Up and Option-Down order and take the first shortcut numbers.
   Pins are saved with your Flock settings.
2. Select a terminal and start typing after it opens. A click inside the
   terminal requests size control when no other client owns it. If another Rex
   client sets the size, you can still type and paste. Choose **Resize here** to
   transfer size control. For a shared grid that's larger than the window,
   swipe sideways to pan across it, or hold **Option** (**Alt** on Linux)
   while scrolling to pan vertically. Typing brings the live cursor into view.
   Open the connection indicator to see the current terminal grid size.
   The terminal's scrollbar shows where you are in its history. Drag the
   thumb or click the track to navigate long output. With the scrollbar
   focused, use **Page Up**, **Page Down**, **Home**, or **End**.
   **Escape** returns focus to the terminal.
   Terminal apps that request mouse reporting receive clicks and drags.
   Switching spaces mid-drag releases the pointer in the original terminal.
   Hold **Shift** to select and copy text in those apps.
3. Use **Find** to search open terminals and archived conversations by task,
   provider, space, folder, wait note, or status. Use the arrow keys to pick a
   match and Return to open it or resume the same archived conversation.
   Matches show their provider, workspace or archived checkout, and any wait
   note. Archived matches also show when the conversation was closed.
   With the search empty and **All** selected, the most recent other live
   terminal comes first, marked **Previous**. Open Finder and press Return
   to switch back. Typing a query or choosing a filter restores the usual
   ranking. Finder also accepts short subsequences of task, space, or folder names.
   Choose **Commands** to search actions and **Tasks** to return to Finder.
   Both searches keep their own text until you leave search. Use **Page Up**
   or **Page Down** to move through tasks or commands one page at a time.
   Page keys stop at the ends of the list. Arrow keys wrap around.
   On Mac, **Command-K** opens Finder, **Command-1** through **Command-9** select
   tabs in the current space, and **Command-I** toggles the inspector. On
   Linux use **Control-Shift** in place of **Command**.
   With an inspector tab focused, use **Left** or **Right** to change tabs,
   and **Home** or **End** to jump to the first or last tab. Collie remembers
   the tab you choose in each profile.
   **Command-Option-1** through **Command-Option-9** open numbered agents from
   any layout. **Command-Backslash** cycles focus among the panes of the current workspace. Open
   **Shortcuts** or press **Command-/** to see the keys for your current view.
   Switch between **Flock**, **Trails**, **Today**, **Review** and **Epic** in the
   top bar. In compact windows, open the left drawer to find the same tabs.
   **Command-Shift-L** cycles through the workspaces in tab order
   (**Ctrl-Shift-PageDown** on Linux).
   With the workspace tabs focused, use **Left** and **Right** to choose a tab
   and **Return** to open it.
   **Command-Shift-P** opens the command palette (**Ctrl-Shift-Space** on
   Linux). In Review, search for **Native diff**, **Open tuicr**, or
   **PR details**. In Today, search for **Copy brief**, **Edit brief**, or
   **Refresh brief**.
   Type an action or key combination to filter the list, and press **Escape**
   to return to the pane you were using.
   Open **Settings** in Shortcuts to toggle **Panel hints** for this profile.
   Choose **Shortcuts** to return to your filtered list.
   Use **Size** there or **Command-Option-Minus**, **Command-Option-Equals**,
   and **Command-Option-0** to adjust or reset the interface size for this profile.
   Open **Theme** in Shortcuts Settings or search **Interface theme** in the
   command palette. Choose **Rosé Pine Moon** (the default), **Graphite**,
   **Warm Charcoal**, **Paper**, **Rex Dark**, **Moshi Dark**, **Kanagawa Wave**,
   **Midnight** (navy and cyan), **Ember** (plum and coral), or **Porcelain**
   (cool white and teal). The choice is saved per profile.
   Collie immediately repaints open terminals, including scrollback, using the
   theme's background, text, cursor, selection and standard ANSI colors. The
   theme also covers space icons, status indicators, code syntax and diffs.
   Collie adjusts low-contrast text on themed surfaces. Programs that set
   their own terminal defaults keep them. Authored reports keep their own colors.
   Turn on **Journal** under **Settings** to keep a local record of workspace focus,
   agent waiting times, Ctrl-A shortcuts and consumed unbound keys. It records
   outcomes for Finder, Shortcuts, launch forms, Repos and Park task, and each
   control you choose by pointer or keyboard: buttons, chips, menu items, rows
   and cards, command palette commands, and terminal links opened inside Collie
   or in the browser. A control is recorded by its name alone (`wait-save`,
   `sidebar-task`), never the ID, PR, path or title it acts on.
   Terminal input, dialog text and workspace names stay out of the journal.
   Each profile writes its own daily JSONL files
   under `~/Library/Application Support/Collie` on Mac or
   `${XDG_STATE_HOME:-~/.local/state}/collie` on Linux.
   Run `python3 scripts/journal-summary.py` for the last seven days of
   completed focus intervals, quick pane switches, shortcut use, the controls
   chosen most, and agent waits. Use `--days` to change the window, `--profile` to select a named
   profile, or `--json` for aggregate data. The summary stays local and omits
   task identities.
   In a tracked session use [`/collie-retro --days 7`](#session-retrospectives)
   for the journal summary and the last two profile notes. From a source
   checkout you can still use the [journal workflow](skills/collie-retro/SKILL.md)
   and save explicit choices with `scripts/retro-notes.py`.
   Enable **Ctrl-A prefix** under **Settings** to use two-key shortcuts from any focus in
   every view: a terminal, the sidebar, Epic, Review, a text field.
   Pause after **Ctrl-A** to see what you can do from there, in layers from
   the most specific: the focused item (an agent row, a story, a pull
   request), the panel it's in, then the prefix's own keys.
   They stay up until you press a shortcut, or **Esc** to close them.
   Away from a terminal, **Ctrl-A** then **Left** or **Right** moves between
   the view's panes. In Trails, press **Ctrl-A** then **Left** from the graph
   to focus the selected run, then **Y** to copy its reference. Use **Ctrl-A**
   then **Right** to return to the graph or move on to step details.
   Press **Ctrl-A** then **S** for Finder, **F** for Repos, or **?** for help.
   Press **Ctrl-A** then **I** for the decision inbox, **Shift-I** for notifications,
   or **U** to catch up in Flock.
   Press **Ctrl-A** then **N** or **P** to move between agents in sidebar order.
   Press **Ctrl-A** then **A** for Flock, **Shift-T** for Trails, **T** for Today,
   **R** for Review, or **E** for Epic.
   Press **Ctrl-A** then **O** to focus the Flock sidebar, the selected PR in
   Review, or Triage in Today. Repeat in the Flock sidebar to switch between
   Agents and Terminals, or in Today to move between Triage and Brief.
   **Ctrl-A** then **R** opens the PR being reviewed by the active Claude or
   Codex task. From other terminals it opens the Review workspace.
   **Ctrl-A** then **E** from a linked terminal in Review opens the Epic that
   agent drives. Use **Back** in Epic to resume the review.
   In Flock and Today, use the prefix before an **arrow** or **H/J/K/L**
   to focus a split pane, **%** to split right, **"** to split down, or **Z**
   to zoom. Use **Ctrl-A** then **/** to search the focused terminal's output.
   Use **Ctrl-A** then **Shift-arrow** to swap with the neighboring pane while
   keeping focus on the same terminal. On Mac, **Command-Option-Shift-arrow**
   also swaps panes.
   In a tiled split, drag the active pane's header grip to another pane's
   center to swap or to an edge to dock there. **Esc** cancels the drag.
   Press **Ctrl-A** then **Ctrl-L** to return to the last view or **Ctrl-P** for
   the last space. **Esc** or **Ctrl-G** cancels the prefix.
   Press **Ctrl-A** twice to send it to the shell, or to a text field.
   On a Mac with the dotfiles recorder installed, **Ctrl-A** then **Shift-R**
   runs `rec full`, as the tmux prefix does: the first press starts a meeting
   recording, and the next stops it and transcribes it into your notes. The
   command palette offers the same as **Start a meeting recording** or **Stop
   and transcribe the recording**. Collie shows when the recording starts or
   stops. macOS counts the recording as Collie's, so the first recording asks
   for Collie's microphone access before `rec` starts. If the recorder fails,
   or the access is denied, a card says why and stays until it's dismissed, with
   **Microphone settings** to open the right System Settings pane.
   **Sidebar** (**Command-Option-S**) hides or restores Agents and Terminals.
   Its visibility and width are saved independently of the inspector. On a
   narrower sidebar, Agents and Terminals become a compact rail. Drag the divider
   inward to use it and select **Expand** to restore the usual width. Flock
   tucks away the inspector when both panels would leave fewer than 80 terminal
   columns. Open it on demand with **Inspector** or **Command-I**. The saved
   inspector layout returns when the window has room. On a task with open
   requests, the terminal header shows their count while the
   inspector is hidden. Select the count to open the oldest request in Activity.
   On a narrow Flock window, **Actions** reveals Split, Pin, and Zoom controls.
   Choose **Hide side panels** there or in the terminal's context menu to give
   the terminal the full width. **Show panels** brings back the previous layout.
   **Command-Option-Backslash** switches between the two.
   **Command-Option-L** returns to the last layout and terminal, and
   **Command-Option-P** returns to the most recently used other space. Both skip
   closed terminals. Press either shortcut again to return where you started.
4. **Command-N** creates a named space. In a shell-only workspace,
   **+ Space** and **Command-N** open a new space with a shell. **+ Terminal**
   (**Command-T**) adds a shell in the current space, using the active
   terminal's working directory when available. New shells focus their input
   as soon as the view opens. Choose **New agent…** from **+ New** to launch a tracked Claude or Codex session when
   Collie Server is connected. **Close** asks before ending a terminal and its process.
   In **New task**, use **Choose repo** to reuse a workspace or start one in a
   project folder. You can compose an optional multiline first message for
   either provider. **Command-Return** starts the task. If Codex opens at an
   empty prompt, it can defer saving the conversation until the first message.
   When Rex identifies the idle Collie launcher, you can send that first
   message directly in Chat. The conversation and Archive controls become
   available once Codex registers the task.
   Choose **Shell** or press **Ctrl-T** in the dialog to open a plain terminal
   in the selected folder. With the terminal prefix enabled, **Ctrl-A** then
   **Shift-C** opens the terminal dialog directly.
   To keep a new task alongside the current pane, use **New agent in a split**
   in the Command palette or press **Ctrl-A** then **Shift-A**. The launcher
   shows **Right split** as the destination and accepts Claude, Codex, or a
   plain shell. Tracked splits require the matching Collie Server version on the Rex host.
   Use **Check checkout** in the close confirmation to inspect local changes
   and linked worktree status. **Close task and clean up** previews the exact
   terminals, waiting notes, local tuicr reviews, and linked worktrees on the
   Rex host. Press **Shift-X** from a focused task row, or **Ctrl-A** then
   **Shift-X** in the terminal with the prefix enabled, to open that preview.
   Use **Up/Down** to move between optional steps and **Return** or **Space** to
   toggle the focused step. Tab to **Close task** to confirm from the keyboard.
   On Linux, the preview also lists identified detached descendants of those
   terminals. If one stays alive after a graceful stop, its checkout stays in place.
   The preview keeps protected worktrees and gives a reason for each one,
   including Git refs, local commits, or Git settings stored only in that worktree.
   When the host can only inspect some local processes, press **Y** after
   selecting a worktree to confirm that step. A linked GitHub PR can verify a
   squash or rebase merge when the head commit and the default branch's
   configured remote repository match the checkout. Cleanup keeps Git branches
   and archives the conversation so Claude or Codex can resume later in the
   original space or an open space for the exact remaining checkout.
   Use **Cleanup results** on the archived conversation to check which steps
   completed and which items were kept. A retained worktree offers **Copy path**
   and **Open shell**. Collie Server verifies any separate holding folder before offering
   to open a shell there. **Recovery folder** stays available from Activity
   after Resume and from Archive after another close. **Recheck remaining
   work** opens a fresh preview from a partial result. Use **Older result**
   and **Newer result** to read earlier attempts.
   If the conversation was already archived, **Clean up worktree** previews its
   recorded checkout and local review. This uses the same Git and usage checks.
   Cleanup keeps checkouts assigned to a later conversation or switched to a
   different branch. Resume falls back to the verified main checkout in those cases.
   **Hide older** previews the matching conversations closed at least seven
   days ago. The search and provider filters also apply to this list.
   Restore any of these conversations from **Hidden**.
5. Use the right pane icon to toggle the Inspector. It returns focus to the
   terminal when hidden. Use **Left/Right** on the Inspector heading or its
   **⋯** picker to switch panels. **From agents** shows questions, waits and recent
   replies on one flat surface, with a request's **Terminal** and **Resolve**
   buttons showing only while it is pointed at or focused (Return and X do the
   same). One quiet line under them opens the rest: closed requests, the task
   **Report**, the task's PRs, and **Details** for the working directory and raw
   program reports. The sidebar and terminal header name the task, so the
   inspector doesn't repeat its title in **This task**.
   Use **Link PR** in the PR view to add a link; for a task with no PRs, the
   footer's **Link PR** opens it ready. Select a PR in the **Task** scope of the
   PR inspector to unlink it.
   **PRs** shows the current task’s links, checks, and open feedback. **Space**
   includes other tasks in the same space and lists all owners of a shared PR.
   Use **J/K** to select a PR, **Enter** to open it in Review, **D** to mark new
   feedback on your PR seen, **O** for GitHub, and **G** to refresh its details.
   The shown agent lists up to four open PRs in the sidebar. Press **Right**
   on the agent, then **Up/Down** to preview each PR in the inspector.
   **Enter** or **Right** moves keyboard focus into that PR's inspector.
   **P** opens it in Review, **O** opens GitHub,
   and **Left** returns to the agent and the previous Inspector tab.
   Other agents show up to three open PR marks, with new feedback or checks
   on the left and the review verdict on the right. Hover for the details or
   click the marks to see that agent’s PR inspector.
   Press **P** on a sidebar task to open its only PR or focus its PR list.
   **Git** shows the active checkout, branch, and staged, unstaged, untracked,
   or conflicted files from the terminal's working directory. Select a changed
   tracked file to compare only its staged or unstaged patch in Review.
   **All staged** and **All unstaged** open the corresponding checkout-wide patch.
   Select an untracked file to review its contents as a new file.
   Select a conflicted file to compare the working copy with **Base**, **Ours**,
   or **Theirs** while resolving a merge in your terminal. For a missing
   version, Review shows the working file as an addition against that side.
   In an unstaged, untracked, or conflict patch, select a working-copy line
   and press **E** or choose **Open in editor**. Collie Server verifies that the line
   still matches and opens it in a new editor tab in the same Rex space.
   When the patch comes from a tracked Claude or Codex terminal, **Agent**
   shows that conversation beside or below the patch. The open patch follows
   the conversation when it moves to another terminal in the same checkout.
   Press **?** to copy the
   selected line with its Git context, or **!** to copy its hunk. Either
   shortcut focuses the agent when one is available.
   **Patch options** includes context and refresh controls. Context cycles
   through Git's default, 12, and 40 unchanged lines. **G** refreshes the
   focused patch. Refreshing or changing context keeps your file and line in view.
   The Git inspector remembers the last patch for each task and checkout.
   **Resume patch** restores the file and context after a restart, follows a
   unique matching line, and stays with a tracked conversation when it moves
   between terminals. Hover over it to see the saved file and any pinned
   branch comparison commits.
   Use **Compare branch** to choose a local or remote-tracking branch and review
   the commits on the current HEAD since the shared branch point. The comparison
   uses the local Git history and leaves the checkout and index alone.
   **Review two branches** lets you choose both the topic and base.
   The picker labels local and remote branches when their names match.
   **Native diff** opens the topic's committed changes from the shared branch
   point in Review and keeps the current checkout in place. Both native
   comparisons keep the displayed commits when you change context or resume
   the patch. **G** resolves the branches again. **tuicr** opens a Rex
   tab in the current space at the resolved commits and reuses the tab when
   that pair is still open. If you enabled the terminal prefix, press
   **Ctrl-A** then **B** from a Flock terminal to open the picker.
   **Open lazygit in a split** in the Command palette, or **Ctrl-A** then **G**,
   opens lazygit beside the active terminal in its Git checkout. Install
   lazygit on the Rex host and use the matching Collie Server version.
   **Line counts** shows staged and unstaged additions, deletions, and
   binary changes for the checkout and its tracked files.
   **Find files** searches paths and rename sources across the host's change
   list. Use **Up/Down** to select a match, **Page Up** and **Page Down**
   to move by a page, and **Return** to open the selected patch. On a phone,
   tap **×** inside the field to clear the filter or **Done** to leave search.
   A focused file or branch search stays open when you fold or unfold the phone.
   **Other worktrees** lists sibling checkouts on the Rex host. **Switch**
   reuses a terminal at that path on the same server. **Open** creates a new
   workspace. A locked worktree can still be opened.
   **Archive** filters archived Claude and Codex sessions by provider, task
   title, checkout, saved update, or parked note. With search focused, use
   **Up** and **Down** to choose a session, **Page Up** and **Page Down**
   to move a page at a time, and **Enter** to resume that conversation.
   Visibility, grouping, and fold preferences are saved on this
   device. Drag either Flock divider to resize its pane. On a focused
   divider, the arrow keys adjust its width and Home restores the default.
   Rename a space from **Activity**, or open **Actions** above the active
   terminal to rename its shell or agent. You can also rename an agent from
   **Archive**. Task names carry over when you resume Claude or Codex. A task
   that nobody named (its name is still "Claude · folder") takes the name Claude
   gives the conversation, or Codex's thread name, and follows it as it
   changes. A name you choose stays: a rename in Collie or with
   `collie rename`, or `/rename` in Claude, whichever is latest. So does a
   name the launch gave. Codex's `/rename` names an unnamed task, but doesn't
   replace one you chose, since Codex records its own titles the same way.
   Collie remembers the last terminal for the next launch.
   **Pin terminal** (**Command-Option-J**) keeps its output visible when you switch
   to another shell. Scroll its shell history independently. **Make active**
   swaps the pinned and active terminals.
   **Split right** (**Command-D**) and **Split down** (**Command-Shift-D**)
   create a shell beside or below the current pane in the same Rex tab. Click
   a pane or use **Command-Option-arrow** to focus it. The shortcut tries the
   current tiled or floating group first, then panes in nearby layers. **Zoom pane**
   (**Command-Option-Return**) enlarges it in Collie until you restore the split.
   Where compact shell tabs are visible, **Z** marks a zoomed pane.
   The other visible panes keep showing their output while you type in the
   focused terminal. Collie remembers the focused pane when you switch tabs.
   Use **Rename tab** in Activity to name a split as a group.
   In compact layouts with a shell strip, double-click a tab to rename it, or right-click it for rename and
   move actions. With a tab focused,
   **F2** renames it and **Option-Left/Right** changes its saved Rex order.
   Drag a shell tab to reorder it within its Rex space.
   When shells are available in other Rex spaces, **Terminals** defaults to
   all spaces. Use **Command-Option-T**, terminal **Actions**, or the command
   palette to switch between the current space and all spaces.
   On wide screens, open **Terminals** below Agents to switch shells.
   In compact **Sessions**, the shell strip can appear when a shell is active
   and there is enough room.
   When that view has no shell tabs, **+ Terminal** moves into the active
   header. You can still show shells from other spaces when they exist.
   Agent-only tabs are available in the **Agents** list.
   Numbered tab shortcuts follow the visible order.
   Scroll vertically over the tab strip to switch tabs. Swipe
   horizontally to reveal more tab labels.
   Drag between terminals to resize their saved Rex split. On a focused
   divider, use the appropriate arrow keys or **Home** to divide the space evenly.
   Confirming a close returns input to the neighboring pane or tab when one
   is available in the same space.
   **Control-Tab** and **Control-Shift-Tab** move through shell tabs.
   On Mac, **Command-Shift-]** and **Command-Shift-[** also work.
   **Command-Option-[** and **Command-Option-]** move through spaces.
   Use **Command-Option-N** and **Command-Option-B** to step through visible
   agents. **Command-Option-U** goes to the next agent who needs input, and
   **Command-Option-O** goes to the next new reply or finished wait. From the
   focused sidebar, use **1-9** for numbered agents, **/** for Finder,
   **V** for grouping, and **R** to rename the focused space or task. Use **C**
   to start an agent from that workspace, **T** for a shell, **W** to park,
   **U** to clear its wait, **P** for a linked PR, and **X** to confirm closing.
6. Scroll inside a terminal to read its history or scroll a full-screen program.
   **Back to live** returns from scrollback to the current terminal output.
   In a split or pinned preview, it returns that pane to live while the active
   terminal keeps the keyboard.
   **Command-Plus**, **Command-Minus**, and **Command-0** adjust or reset the
   terminal text size. Collie saves the size on this device.
   Collie uses the cursor shape and blink mode set by the terminal program. Only
   the focused terminal in the active window blinks.
   Choose **Find output** from terminal **Actions** or press **Command-F** on
   Mac to search the active terminal's scrollback. Reopening Find in the
   same terminal restores its last query for this app session. Use **↑** or
   **Return** for older matches and **↓** or **Shift-Return** for newer ones.
   **Escape** returns focus to the terminal. On touch screens the search
   field takes the composer’s place. **Done** brings back your unsent draft.
   Click the connection status in the toolbar to see the Rex host, Collie Server status,
   and the IDs of the selected session and terminal.
   Drag to select output or double-click a word. Copy with **Command-C** on
   Mac or **Control-Shift-C** on Linux. Right-click for **Copy selection**,
   **Paste**, or **Find output**. Use **Attach image** to select one or more
   PNG or JPEG images, or **Attach file** in Flock for other files. Collie
   pastes the paths in picker order and
   leaves submission to you. Right-click an underlined terminal web link
   to copy its address or open the displayed host in your browser.
   With Collie Server connected, **Control-V** saves a clipboard image on the Rex host
   and pastes its file path into the focused terminal. With no image,
   **Control-V** goes to the terminal program. Collie Server keeps these PNG files
   private and removes them after a day.
   Click the connection status and choose **Reconnect** after a connection
   failure. Collie reopens the last selected terminal when it is still available. Input with uncertain delivery is never
   replayed.
7. Choose **Browse repositories** in **Sidebar options** or press
   **Command-P** to open a project folder on the Rex host.
   Pick an existing workspace or create a new one with a shell in that folder.
   Use **Page Up** and **Page Down** to browse a page at a time. **Clear search**
   returns to the top of the list and keeps the field focused.
   **Pin** keeps a folder at the top of Repos. Recently opened folders follow.
   You can type an absolute host path. With Collie Server connected, Collie searches for
   checkouts and linked worktrees under `$COLLIE_PROJECTS_DIR`, `$PROJECTS_DIR`,
   or `~/dev` on the host, in that order. **Rescan** refreshes the inventory.

Collie retries automatically after a Rex interruption. Choose **Retry now**
in the terminal or under **Servers** to skip the wait for that server. A
late retry leaves a recovered session intact. **Reconnect** in connection
details deliberately restarts the connection. **Catalog delayed** means
Collie is retrying the session list. An attached terminal stays usable while its Rex control connection is
healthy.

## Agent usage

On wide desktop windows, choose **Usage** beside the connection status.
At any width, search Commands for **Agent usage**. On Android open
**Details → Usage**. When several Collie servers are connected, switch between
their account limits inside the dialog without switching terminals.
Use **Home**, **End**, **Page Up** and **Page Down** to read long lists in
Usage and Settings. If a refresh fails, Collie shows the error above the
last available reading. Choose **Refresh** to try again.

Opening the dialog can reuse the last reading for 45 seconds. With
the matching server installed, **Refresh** requests a fresh reading. Codex
limits come from the Codex app server on that host. Claude limits come
from the account usage API that Claude Code's `/usage` reads, using
Claude Code's own sign-in on the host. If the access token expires or
the API rejects it, Collie Server runs `claude auth status --json` on that host
to let Claude Code renew it. If Claude Code reports a login but the token
is still expired, the server starts Claude Code once in safe mode with
empty input. It sends no model prompt and saves no session. Usage keeps
the last reading during temporary failures and asks you to sign in if
Claude Code confirms you're signed out.

Plans with a monthly allowance
show **Monthly spend**: the amount spent of the amount allowed, in dollars
and, for Codex, credits, and where the month ends at its current pace.
Plans without one show their rolling **Limits** instead. See
[Android account limits](android/README.md#account-limits) for details.

### Usage history

Below the limits, Usage shows a month at a time: tokens by day, tokens
by kind, use by model and effort, and the top Collie tasks. Use the
arrows beside the month to go back. **Spend by month** charts each
account's billed spend.

Spend and limits come from each provider's account. Collie Server
checks usage every 15 minutes and on **Refresh**. Today's totals can
change as providers process usage. Session details cover tasks Collie
started, counted since collection began on each host.

- **Codex** reports daily and monthly totals for the whole account,
  including activity before Collie started collecting. **All hosts**
  counts a shared account once. When Codex provides thread estimates,
  Collie also shows token kinds, models and effort for its sessions.
  On personal plans, Collie can show task totals from the read-only
  token counter in Codex's local thread index. If the index is missing
  or incompatible, the account chart still works. Collie doesn't open
  conversations or read their messages to collect Codex usage.
- **Claude** reports no account total. Collie reads the model, effort
  and token counts of each reply in its sessions' logs, including
  subagents, and counts each reply once.

Input counts uncached input; cached input and cache writes are listed
separately. On accounts billed by spend, model and task costs are
estimates in dollars: Codex credits at the account's own credit price,
and Claude's public list prices, scaled down to the month's spend when
they add up to more. Other accounts show each model's and task's share
of the month's cost. The history keeps numbers only, in `usage.sqlite3`
beside the server's database: never prompts, replies or credentials.

When a host can't collect a provider's sessions, for example after its
session format changes, Usage says from when its data is missing and
the **Usage** button shows a small amber mark. Spend and limits stay
current meanwhile.

<a id="collie-server-preview"></a>

## Install Collie Server

On a Linux systemd host or a Mac running Rex, run the installer under the
same user as Rex. Back up the state directory including the token first.
Existing databases must already use schema 11. Check older workspaces on
a backup with `python3 scripts/test-server-schema.py --check-copy FILE` first.
Keep the service and shell state directory settings in sync if you use
`COLLIE_SERVER_STATE` or `XDG_STATE_HOME`.

```sh
python3 scripts/install-server.py
```

This builds the Rust server with Cargo. Use Python 3.10+ for installation.
The installer stages the private server executable and the public launcher
together. To test a workspace upgrade, run `collie check-upgrade FILE`.
This reads the workspace into memory and leaves its schema and rows unchanged.
The installer requires schema 11 so the previous release can resume. It runs
the same check before stopping the existing service. Allow enough memory
for an in-memory copy of the database.

The server, CLI and provider hooks run in Rust. To use
a binary built from this checkout, pass
`--binary /path/to/collie-server`. Rerun the installer for upgrades. It
stages each release under `~/.local/lib/collie/server/releases`, checks it
against disposable state, then restarts the workspace service and checks
authenticated live attention. Rex stays running on its own endpoint.
The installer moves the default workspace, including credentials and host
identity, to `~/.local/state/collie/server`. It refuses to merge workspaces.
Finish active work before the first switch and resume agents afterward to
refresh saved hooks. The installer removes managed command aliases. Keep
previous releases available until you have verified the migration.

Linux uses `collie.service` and macOS uses `local.collie.server`. Use the
installer for updates. Check any custom absolute paths in service settings,
shell profiles and locally packaged apps when moving the workspace.

If activation fails the installer attempts to restore the previous service.
For an interrupted switch or to undo the most recent file change, run
`python3 scripts/install-server.py --rollback`. This restores the service and
commands and leaves the database, token and newer agent activity in place.
On a fresh installation rollback removes the service. The Linux tests use
disposable processes. The local Mac server and Android completion alerts have
also been exercised on real devices. See
[connectivity checks](docs/connectivity.md) for verification and migration coverage.

### Prebuilt Linux servers

For a low-memory VM, run `./scripts/package-server.sh` on a compatible
Linux builder from the Collie directory. It packages the committed HEAD,
runs the installer tests against the bundle, then prints the SHA-256 and
archive path. The default output directory is `~/.cache/collie-build/releases`.
The package includes the server, installer, systemd unit, matching hook
helpers and installer tests. Keep the target's own state and credentials.

Use the same CPU architecture and a builder with a compatible glibc.
Check `uname -m` and `getconf GNU_LIBC_VERSION` on both hosts. For an older
target, build in a matching Linux environment. The target needs Python
3.10+ and user systemd. Cargo and a repository checkout are unnecessary.

On the target as the Rex user, set `BUILDER` to the trusted SSH destination,
`ARCHIVE` to the absolute path printed by the builder, and `SHA256` to
the digest from that trusted build. After the backup and schema checks
above, fetch and verify the package in a fresh directory.

```sh
(
  set -eu
  umask 077
  mkdir -p "$HOME/.cache"
  cd "$(mktemp -d "$HOME/.cache/collie-install.XXXXXXXX")"
  scp "${BUILDER:?}:${ARCHIVE:?}" release.tar.gz
  printf '%s  release.tar.gz\n' "${SHA256:?}" | sha256sum -c -
  tar -xzf release.tar.gz
  cd "$(basename "$ARCHIVE" .tar.gz)"
  cat REVISION
  python3 scripts/install-server.py --binary ./collie-server
  echo "Keep this directory for rollback: $PWD"
)
```

The installer runs its normal checks before switching the service. For
rollback, run `python3 scripts/install-server.py --rollback` from the extracted
directory. See the [second host checklist](docs/migration-handoff.md#second-host-rollout)
for preflight and verification.

## Agent questions, waits, and reports

For new installations and Rust upgrades, use [Install Collie Server](#install-collie-server).
Run it under the same account as Rex.

### Agent service and credentials

Rex preview.25 and 1.0.1 supply the block ID in new terminals. Update older
Collie Server installations before upgrading Rex so agent hooks and report publishing
can resolve the session from that block.

The service listens on `127.0.0.1:8765`. State and the private API token live
in `${XDG_STATE_HOME:-$HOME/.local/state}/collie/server`.
Use an authenticated SSH connection to copy the token to a user-only file
on the Mac. Point the app to it when starting the port forward.

```sh
export COLLIE_SERVER_TOKEN_FILE="$HOME/.config/collie/server.token"
./scripts/run-mac.sh --collie-ssh "$HOME/.config/collie/setup.txt" --server-port 8765
```

If you already have a local Rex socket, `scripts/run-with-rex.sh`
can reuse it and bring up the Collie Server port with the Rex CLI. Set
`COLLIE_SOCKET` to the socket and, when running from a source tree, set
`COLLIE_CLIENT` and `COLLIE_BINARY` to the two executable paths.
Each launch picks a free local Collie Server port. Set `COLLIE_LOCAL_SERVER_PORT` to use a
specific local port.

Run these commands inside a Rex terminal to associate them with that task.

```sh
collie ask --key review-request-1 "Should this PR include the migration?"
collie ask --notify "Please review the migration plan."
collie ask --context "The rollout is reversible." \
  --option "canary=Release to a small group" --option "all=Release to everyone" \
  --recommend canary "Which rollout should we use?"
collie decided "Keep the old API route available during rollout."
collie fyi --key test-run "The migration tests passed."
collie pins
collie answer last --answer "Start with the canary group."
collie pins --all --json
collie wait --seconds 600 "Check the review in ten minutes"
collie wait --until "tomorrow 9am" "Check after standup"
collie wait --until-cleared "External handoff"
collie wait --until-cleared --link 'https://example.slack.com/archives/C0123/p1764600000123456' "API sign-off"
collie wait-pr owner/repository#42 --for approval --note "Check the API changes"
collie show-wait
collie clear-wait
collie update-task "The migration passed its tests. Ready for review." \
  --decision "Keep the old API route available during rollout"
collie publish-report /path/to/overview.html
```

**Pins** lists the current conversation's open questions and approvals first,
followed by decisions and FYIs. Add `--all` for resolved questions or
`--limit` for a longer history. Reply or approve in the provider terminal. Use
`collie answer` with the question ID or `last` to record a reply in Collie Server.

Switch **From agents** between **All** and **This task** in the Flock
inspector. Press **Down** on Activity to enter the list. **Up/Down** or
**J/K** move between questions, waits, and **Catch up**. **Return** shows the
focused terminal and keeps a parked wait in place. **X** resolves a focused
question, and **Escape** returns to the sidebar.
Collapse **Parked waits** to see their count and the next timed deadline.
Ready waits appear above **Catch up** in either state. Collie remembers this
choice for the profile.
Options included by Claude or Codex appear on the question.
Use the provider's terminal to answer its prompt.
New questions from the provider hooks also appear under **Notifications**.
Choose **Open notifications** or **Search notifications** in the command
palette from any workspace. Search matches loaded titles, messages and
sources. Turn on **History** to include dismissed alerts.
Choose **More** on a shortened notification to read the full title and message
without leaving the list or marking it read. **Less** restores the preview.
On Mac, enable **Mac alerts** in Notifications to receive banners for agent
requests and ready waits while Collie is in the background. Choosing a banner
follows the same request or wait as opening it inside Collie.
Use `--notify` on a handwritten ask to send the same alert. Opening it
reveals the question in Activity. Press **Y** on a request to copy its text,
context, and choices. Resolve a question from Activity after you have answered it.

A final Claude or Codex reply can open question cards from its trailing prose,
a ❓ marker, or a heading such as **Decisions for you** or **Open questions**.
Collie Server keeps the latest six, along with question labels and explicit recommendations.
The next prompt in that conversation clears those reply cards. Questions
from provider dialogs and handwritten asks have their own lifecycle.

**Where it stands** shows the summary and decisions published with
`collie update-task`. When no summary has been published, it shows a
short excerpt from the provider's latest completed reply. The host keeps at
most 60 reply excerpts.

### Chat with a running agent

Open a tracked Claude Code or Codex task in Flock and choose **Chat**.
On the cover screen, use the speech bubble or **Terminal actions → Open chat**.
The command palette also offers **Open chat**. Choose **Terminal** to return
to the same Rex block. Switching views keeps your draft and the terminal size.

A solid amber dot on **Terminal** means to check that session. Hover for
the reason. It appears for a native question or approval that needs Terminal.
Collie also checks for a delayed provider start or a submitted inbox message
still queued after 15 seconds. A fresh Codex chat can wait for its first
message without warning. Saved decisions, background questions and ordinary
inactivity do not trigger the dot. The indicator uses lifecycle and delivery
events and never reads terminal text. A delay alone cannot identify a specific
prompt or tell you whether to trust a hook.

Collie remembers the view and reading position per task on this device.
Choose **Start new tasks in Chat** in the palette or Chat menu to change
the default. Opening a completion notification takes you to the latest
reply. In Archive, **Read chat** opens the retained log without resuming it.

On Android, opening Collie directly or switching tasks clears phone alerts
for the task you see in Chat or Terminal. Alerts for other tasks stay on
your phone. Visiting a task leaves Activity entries and pending decisions
unchanged.

- **Model and effort** is in the Chat menu for a registered task. Open it
  there or send `/model` by itself. The dropdown lists the models the
  provider reports to Collie Server, with **Default** first to follow the
  provider’s own settings. The dialog names the model the conversation last
  reported. Use the segments below to set effort. Select **Apply** when the
  task is idle and no message is on its way. Collie restarts the conversation
  with that model and effort, and keeps the choice for later restarts and
  restores of this task. Your draft moves to the restarted conversation.
  Collie never types into or reads the provider’s own picker in the terminal.
- **Command suggestions** open when you start a draft with `/` in Chat or
  the terminal composer for a tracked task. In Codex, type `$` at the start
  of any word to mention a skill. Keep typing to filter, then tap a suggestion
  or use ↑/↓ and Return or Tab. Selection edits the draft. Add arguments
  and send when ready. Escape dismisses the menu. Some commands open a
  picker in Terminal or run without adding a message to Chat.
- **Find** (Ctrl+Shift+F or ⌘F) shows a timeline of prompts. Type to search
  messages, tool names and output. Clear the query to return to prompts.
  Continue the search in batches on long sessions.
  Tap a result or use ↑/↓ and Return to jump there. Escape closes Find.
  The floating person button jumps to your last message. The up arrow
  aligns the start of the latest response with the top of the conversation.
  The down arrow (**Latest**) returns to the live end.
  Chat remembers the message and scroll
  offset when you leave. A divider marks new messages since your last visit
  to the live end. A replaced transcript starts a fresh reading history.
- The line above the desktop composer shows the model and effort of the
  latest reply, with the share of the context limit in use. Select the model
  to change it. After you change it, the line shows your choice until the
  next reply. On a phone the same details sit to the right of the draft
  handle. Codex records its context limit. For Claude, Collie Server asks
  Claude Code for the model’s limit without sending a prompt. The Chat menu
  also shows the remaining tokens. When the limit is unknown, Collie shows
  the token count alone. A **Context compacted** divider
  marks where the provider condensed earlier context.
- On Android, share text, links or up to eight files totaling 16 MiB into
  Collie. Choose a connected task to append to its draft. Files upload to
  that task’s server when you choose it. Review the draft before sending.
  Shared HTML documents still open in the document reader.
- Long-press or right-click a message or selection and choose **Ask another
  agent**. Review the excerpt and session reference in a new task for the
  other provider or an existing task on the same server.
- Two or more adjacent calls with results can share a row such as
  **2 reads · 1 search**. Counts refer to calls, including repeated reads.
  Tap the stacked layers row to see each tool, then tap a tool for its input and output.
  Chat requests short previews for successful tool output. Opening a tool
  fetches the rest automatically when it fits the normal inline limit.
  Reported errors and patches keep their usual detail.
  For long results and patches, use the section arrows. **Load full detail**
  retrieves the longer version of an abbreviated tool record on demand.
  Edits, reported failures, images and calls awaiting a result stay separate.
  Choose **Hide tools**
  in the Chat menu to keep only failures visible. Choose **Activity** for
  elapsed time, running tools and delegated work. **Changes** groups
  recorded edits by file. Use Review for the current staged or unstaged
  diff and comments. Recorded edits may have failed or been reverted.
  Chat also shows reads, searches and directory listings that Codex reports
  for completed nested commands. Expand a group to inspect the underlying
  calls. Collie never infers edits by interpreting a script.
- Long-press or right-click a message to copy or save it. **Quote** adds
  the message or selected text to the draft. On touchscreens, choose
  **Select text**, drag the handles and tap Quote or Copy. With a mouse,
  drag over the passage and right-click. **Saved messages** loads visible
  excerpts from the transcript on demand. Tap a bookmark to remove it.
  Code blocks have a copy control.
  Tap a thumbnail above the draft to preview it or use its × to remove it.
  Collie includes the uploaded file path only when sending. Tap an image
  in conversation history to open it full screen. Use the arrows to browse
  other images from the same message. Left and Right work on a keyboard.
  Download saves the original PNG or JPEG, including when the preview is
  scaled down. Sent images use the same thumbnails as tool results. When
  you reopen Chat, Collie can reload previews of private uploads for up to
  24 hours while they remain on the host. Data Saver skips automatic
  thumbnail requests. Use the pencil
  in an image preview to draw arrows, boxes or ellipses. The checkmark saves
  a PNG at preview resolution to the draft, leaving the original untouched.
  When a report is available, choose
  **Task report** from the Chat menu to preview it.
- Delivery to Rex and a matching prompt in the provider log are separate
  confirmations. A terminal glyph means Rex has the message. The check
  mark means the provider recorded it. Chat keeps your draft and attachments
  until that check mark appears. If you leave Chat first or confirmation
  takes longer than 30 seconds, check Terminal before retrying. Some
  commands open a picker or leave no transcript entry. On Android, the
  unconfirmed draft stays on this device. Retry lets you keep it, clear
  it or send again. Collie never resends automatically.
- With an updated server, you can send a message
  while a Codex background question is open. A synchronous prompt or
  permission request still intercepts Send and preserves your draft.
  A ring at the end of the conversation shows work in progress. With an
  empty draft, Send becomes **Stop**. Tap it to interrupt the working agent
  with Escape. This leaves the sent message in the conversation. Typing or
  attaching an image restores Send. The context meter turns amber at 90%.
  Open the Chat menu for counts.
- Tap a Collie decision above the composer to open the decision editor.
  Choose an option or write an answer, then review it before sending. Prompts without a reliable reply channel
  still open in Terminal. **Answer approvals
  in Chat** opts this task into one-time approval or denial while Chat is
  open. Start a fresh provider session with updated hooks for this feature.
  A matching hook waits up to 24 seconds. Choose **Use Terminal** for other
  choices. Unsupported, expired and unmatched prompts use Terminal.

Chat requires a matching Collie Server with transcript support on that host.
It reads completed records from the agent’s local conversation log while the
view is active. A reply can appear after it finishes streaming in Terminal.
Hooks supply activity and requests. Rex delivers your input. Opening Chat
does not launch a second agent or call a model.

On the first request for suggestions or models, Collie Server can start a
short-lived provider process in the verified task directory. It requests
Claude Code's commands and models, or Codex's skills and models, without
sending a prompt. Results are cached briefly and filtered on the device. Common built-ins supplement discovery.
Commands that depend on the live session, including MCP commands, may be missing.

Claude discovery disables hooks for that invocation, isolates MCP servers
and skips session persistence. Managed hooks can override this setting.
The server uses local file names instead when it detects managed Claude
settings, unless each managed settings file holds only `env`, `permissions`
and hooks for tool events (`PreToolUse`, `PostToolUse`, `PostToolUseFailure`
and `PermissionRequest`). The probe uses no tools, so those hooks never run.
Managed MCP servers or a managed preferences profile always disable the probe.
For hosts where policy may be delivered remotely, set
`COLLIE_SERVER_COMPLETION_PROBES=0` in the server environment to prevent either
provider from being started for suggestions or models. This fallback lists
conventional project and user commands and skills and may differ from the CLI
menu. Without the probe, **Model and effort** says that the provider didn’t
list its models, and Claude context use shows without its limit.

Conversation text, tool output and images can contain private information.
The server accepts a tracked agent ID and checks the provider session and
working directory. It serves bounded pages over the authenticated connection.
Chat keeps up to three recent conversation windows and their small thumbnails
in memory. Returning to the latest messages checks the transcript identity
and position before displaying cached content. Compatible Linux servers
notify Chat of writes to the verified log. Other servers and connections that
cannot hold a request open use periodic reads. Quoted text follows the usual draft storage
rules. If the log is missing, ambiguous or unsupported, use Terminal.
Very large records may be skipped and long outputs shortened.

### Catch up on demand

In Flock, choose **Catch up on this session** in the command palette
(**Command-Shift-P** on Mac). With the optional Ctrl-A prefix enabled, press
**Ctrl-A** then **U**. The dialog sits above the terminal. Use Page Up,
Page Down, Home or End to scroll and Escape to return. Opening it reads
the current session snapshot and costs no model tokens.

The dialog shows a published handoff, a newer turn brief when available,
or a last-reply excerpt. It includes recent notes and explicit questions
or approvals, excluding questions inferred from prose. **Command-Shift-U**
on Mac also opens it directly. When you return to a session, the dialog
highlights changes since you left it in this window. Visit times stay in
memory. Open a linked PR or related live session directly from the dialog.

The decision inbox enables agent-written handoffs by default. To keep
handoffs with the inbox off, add `"agent_handoffs": true` alongside
`"decision_inbox": false` in the Rex host's `turn-briefs.json` (see below). This option is independent of the
background writer's `enabled` flag. On the next tracked Claude or Codex
start or resume, Collie asks the primary agent to use `collie update-task`
at meaningful milestones. Each call replaces the prior summary and its
decisions. Existing conversations can publish immediately with the same
command. With the inbox off, remove the handoff flag to stop adding that instruction.

### Collie agent skill

The [Collie skill](skills/collie/SKILL.md) describes the agent-facing CLI.
Run `collie skill` to read the copy built into the installed server.
This works from any project without a checkout, network request or MCP server.
For native skill discovery, you can also link the repository's
`skills/collie` directory into `~/.claude/skills/collie` and
`~/.agents/skills/collie` on a development machine.

Collie sends the short rules for enabled features to the primary agent on
startup, resume, clear and compaction. Restart sessions launched with the
old hook matcher once to receive future compaction events. Compaction checks
the current conversation and terminal without registering a new session.
Pending reminders include up to 20 unresolved decision IDs with states and
revisions. The full skill is available on demand. Ordinary turns with no
pending decisions incur no extra prompt reminder.

With the inbox enabled, publish each independent request for user judgment
or missing information before asking in chat, even in a status update.
`update-task --decision` records a settled choice. Only `ask --decision`
starts an interactive inbox thread. Native prompts are captured separately.
To check adherence, compare genuine requests in the conversation with
`collie pins --all --json` in that terminal. Count native prompts once
and exclude approvals and optional offers. Delivery of instructions alone
does not establish that an agent published every question.

When changing the agent workflow, update the skill, hook text, examples
and tests together. See [repository guidance](AGENTS.md#agent-facing-behavior).

### Decision inbox

Choose **Decision inbox** from the palette, press **Command-Shift-I** on
Mac or use the optional **Ctrl-A** then **I** prefix. The inbox spans
connected hosts. Ready requests from the focused session come first, followed
by other ready requests, then items waiting on agents. Within each group,
blocking requests come first, then the oldest requests. **This session** and
**Other session** identify where each request belongs, including in **All decisions**.
The position counter includes requests waiting on agents. **J** and **K** switch
requests outside the editor. The **All decisions** list icon shows the full queue.
A star marks the agent’s recommendation. A checkmark marks your selection.
Tap a choice again to clear it. Switching or clearing choices keeps your text.
**Answer** sends the choice with any context you type, or just your text
when nothing is selected. **Ask** sends only your written follow-up. The question and choices appear together, followed by
context. For longer context or replies, start each point on a new line
with `- `. Keep paths and lists of IDs on their own lines. **Ask follow-up** saves immediately and moves the request
behind ready items while keeping the conversation in view. **Discussion**
uses Chat’s prompt bubbles and Markdown rendering for replies, including lists,
tables and copyable code blocks. Each reply identifies any changed fields. **Choices** shows the
current question, context, options and recommendation. Both views share
one draft. A revision change prevents sending an outdated choice. **Close** dismisses the inbox.
For several decisions from one agent, **Save & next** keeps the answer on
the server and advances within that session. Reopen a saved item to edit it
from any connected client. **Send N answers** submits all saved answers with
the last answer. **Send now** submits just the answers so far, including the
current answer if entered. A follow-up sends only its text. A decision
awaiting clarification stays in the group. A changed or dismissed decision
discards its previous saved answer. You can still submit the other answers.
A single decision uses **Send answer**. Older servers retain individual
submission. Unsaved typing stays in this window and belongs to the exact
request revision. In Chat, tap the reply bubble above the
composer to open the pending question. A Collie decision opens directly
in the decision inbox. Closing the editor returns to the conversation.
For a Codex background question, send from the opened question to resolve
it once the reply appears in the transcript. A regular message leaves it
open. Provider prompts that require terminal input still open in Terminal.
**Dismiss** closes an explicit decision without recording an answer.

The decision inbox is on by default for tracked Claude and Codex sessions.
Set `"decision_inbox": false` in `~/.config/collie/turn-briefs.json` on a
Rex host to opt out. With the inbox on, Collie enables agent handoffs, replaces
the sidebar summaries with shortcuts, and skips both inference from replies
and the background brief writer. No extra model runs on opening or switching.
Primary agents receive full instructions at start, resume and compaction,
and a short reminder on the next user prompt. For choices and missing
input they use Collie decisions in preference to provider question tools.
Permissions and required provider prompts stay native. It handles the dialogue in the existing
conversation. The host batches new follow-ups and submitted answers for each
agent. Submitting an answer or follow-up wakes delivery immediately, even
during an active turn or background work. The harness controls when it reads
the new message. Collie verifies session ownership and an empty input, then
submits a short reference as a bracketed paste followed by Enter in one Rex
`terminal.write` call. Collie marks the batch notified only when Rex confirms
the full byte count. A single follow-up links to its decision. For answers,
the agent runs `collie inspect 'collie://HOST/inbox/ID'` and reads the
group together. In the owning session, `collie ack-inbox 'URL'` acknowledges
all answers at the referenced revisions in one transaction. Follow-ups
still need individual replies. A link carries no permission to act.
User text stays in the decision store until the agent reads it. Native
approvals, drafts and unverified prompts defer delivery. The inbox shows
the reason and retries every two seconds. Restart safety checks and the
idle grace period for Trail notices are unchanged. An ambiguous
write is never replayed automatically. If delivery is unconfirmed, ask the
agent to check Collie in its session. Notifications can start a billable turn.

```sh
collie ask --decision --key alert-window --blocking \
  --context 'Retries last a day. Two hours gives us time to intervene.' \
  --option 'A=Alert after two hours' --option 'B=Wait a day' --recommend A \
  'When should we alert on continuous failures?'
collie decision ID
```

The agent reads the returned state and revision. If closed, stop. For
`follow_up`, use `collie decision ID --revision N --reply TEXT`. The inbox
renders the Markdown passed to `--reply`. Include the explanation and keep
Chat’s emphasis, inline code and lists. Use literal shell quoting and actual
newlines so the shell preserves the backticks. In the
same reply, change `--question`, `--context` or `--recommend KEY`. Supplying
`--option KEY=TEXT` replaces all options and resets the recommendation,
so provide the full set and preferred key. Use `--free-text` to clear them.
For `answered`, read the answer and run `collie decision ID --revision N --ack`.
When the user answers in chat, use `--answer TEXT` instead. The prompt hook
reminds the agent of pending IDs. Only a deliberate acknowledgement or chat
answer records the choice. Use `--withdraw` or `--supersede` for obsolete
questions. Revision conflicts require a fresh read. The optional
`--wait 600` command remains available for explicit waits. Older saved
responses without a delivery marker still surface on the next user prompt.
For those requests, **Notify agent** queues a single notice for all older
pending responses in that conversation.

Use `collie depends-on SESSION_ID --reason 'Needs migration'` to link
a prerequisite on the same host and `collie depends-on SESSION_ID --remove`
when cleared. Both directions are visible in Catch up. Shared PRs indicate
related sessions without implying a dependency.

### Turn briefs

With turn briefs on, a small model reads each enabled conversation's completed turn and
writes what you need to get back into the session: where it stands, the calls
the agent made on its own that you may want to veto, and what it asks you, each
question with the context, options and recommendation that make it answerable.
Its questions enrich the cards found in the reply's text, and its summary and
decisions show under **Where it stands** until the agent publishes a newer one.
A Claude conversation resumed in Collie can get a brief of the reply it ended on.
Codex briefs use the final reply from each completed turn while enabled.
Turn them on in `turn-briefs.json` in the Rex host's
Collie configuration directory:

```json
{
  "decision_inbox": false,
  "enabled": true,
  "sources": ["claude", "codex"],
  "provider": "claude",
  "model": "claude-haiku-5-5",
  "effort": "low"
}
```

`sources` selects which conversations get briefs and defaults to `["claude"]`.
`provider` selects the writer and is `claude` (the default, Claude Haiku at low effort) or `codex`,
which runs a GPT model through `codex exec` and needs `model`. Briefs run one at
a time on your own Claude Code or Codex login, with no tools, settings files,
hooks or saved session, and a failed brief is tried again after ten minutes.
Collie Server logs each brief. A queued Codex reply excerpt stays in Collie Server's local database
until the brief succeeds or a later turn replaces it.

A request you resolve or dismiss from Collie is kept as an example of one that
wasn't wanted: what it said, whether the reply parser, a turn brief, an agent's
question tool or `collie ask` made it, and for a reply's cards the turn they
were read from (and the brief, with its model). `collie dismissals` lists
the latest, with `--source brief` or `--source reply` to narrow them and
`--json` for data, so you or an agent can see where briefs ask too much and
tune their prompt in `server/src/terminal/hooks/briefs/prompt.txt`. Collie Server keeps the last
300, on this machine. In **All** scope,
**Catch up** shows other live tasks with updates. Updates follow their
Claude or Codex conversation through archive and resume. Use
`collie update-task --clear` to remove the published summary and excerpt.
[Claude Stop hook](https://code.claude.com/docs/en/hooks#stop)
[Codex Stop hook](https://learn.chatgpt.com/docs/hooks#stop)

In **This task**, open **notes** in the footer to read up to six recent notes
from `collie decided` and `collie fyi`. The notes follow the conversation
through archive and resume. **Focus terminal** returns keyboard focus to that
conversation. Use `collie pins` for older notes.
**closed** in the footer shows up to six recently closed requests and any recorded
answers from the same conversation.

For an end-to-end example to give Claude Code or Codex, see the
[task report recipe](examples/task-report-recipe.md).

For a report with relative assets, use `collie report-dir` and put the assets
beside `index.html`. `publish-report` replaces the page while keeping its URL.

Published reports support interactive widgets on Android and on macOS with
an updated server. Put the widget's HTML and inline JavaScript in a sibling
file ending in `.interactive.html` and embed it in the report.

```html
<iframe sandbox="allow-scripts" src="meter.interactive.html" title="Usage meter"></iframe>
```

The frame has its own document and can update its own UI. Use the outer
report for Collie Review links, selections, and comments.

On the Mac, click the **Open task report in Collie** link printed by
`publish-report`, or choose **Open task report** in the task's terminal.
If a terminal app captures clicks, hold **Command** while clicking.
Collie resolves the report against the current terminal and its Collie Server connection.
Use `publish-report --url` to get the portable address for a text handoff.
The report displays its task name and update time. Relative links can open HTML pages
inside the same report directory. **Back** returns to the previous page.
**Command-[** also goes back when the report is open in Flock.
**Reload** or **Command-R** refreshes the current page.
Republishing while a report is open refreshes the page you are reading.
If Rex reconnects while you read, the loaded page stays visible. Review links
resume when Collie verifies the same task.
Press **Command-F** in a report or the Browser to find text on the page.
**Enter** and **Shift-Enter** move between matches. **Focus page** in the
command palette moves the keyboard back to the document. **Escape** closes
Find and puts focus back on the page. **Escape** again or **Terminal** returns
to the task.
A task you leave while its report is open shows the report again when you come
back, on the page you were reading. The last report you left keeps its place on
the page. A task you returned to its terminal opens on the terminal.
Use **Copy report link** in the command palette to copy a portable address for
the page you are reading. Nested HTML pages use
`collie://<host>/report/<report-id>/<encoded-relative-path>`.
Open the address in Collie to return to that page.
Close **Alerts** or **Rex connection** to resume the same report page.
The native WKWebView displays HTML, CSS, and images within the report's origin
and path with JavaScript disabled. Use **Open local HTML** in the command
palette to open a file from the Mac.

**Command-click** an HTTP or HTTPS link in the terminal, or right-click and
choose **Open in Collie**, to preview it in the Mac's Browser view. The preview
can follow links within the page's origin. The same menu offers the system
browser for pages that need scripts or cross-site navigation. The Browser's
command palette also offers **Open page in system browser**. Ordinary web
addresses resolve from the Mac. Use `publish-report` to open an overview on
the Rex host through Collie's existing connection.
On a local Mac session, click a `file:///` link, such as an overview an agent
wrote, to open it in the Browser view, titled by the page. A file page loads
with read access to its own folder, can't navigate to other files, and runs
no scripts. For a page that needs its scripts, right-click the link and choose
**Open in its default app**, or use **Open page in system browser** from the
page's command palette; **Show in Finder** reveals the file.
With the terminal focused, use **Open last terminal link** or
**Copy last terminal link** from the command palette. These use the last
supported link on the current terminal screen, including in scrollback.
Open a task report link from the linked agent terminal to read it within
Review. Ordinary web links still open in the Browser in Flock.

### Share a Collie reference

Highlight a session in Flock or a run in Trails and press **Y**. Paste the
link into Chat alongside your question. Click it in a sent message or an
agent reply, or paste it into Finder and press **Enter**. A live agent opens
in Flock. An archived agent opens for reading without restarting it.
In the execution graph **Y** copies the focused step. The same key copies
an epic in the Epic graph, a request in Activity, or a report in its viewer.
Text fields keep normal typing. A decision option bound to Y takes priority.

References use `collie://<host>/<type>/<id>`. Each server generates a
four-character lowercase alphanumeric tag in its state directory
(`reference-host`). Preserve that file when migrating the same server.
The tag is independent of connection names and carries no credentials.
Collie resolves links against connected servers and refuses ambiguous
matches. A host tag grants no access. Legacy session and report links
remain readable. Older hosts can still supply their original copy formats.

| Type | Path after the host |
| --- | --- |
| Agent conversation | `agent/<full-agent-id>` |
| Rex terminal | `terminal/<session-uuid>/<block-uuid>` |
| Workflow | `trail/<run-id>` |
| Saved review report | `trail/<run-id>/report` |
| Recorded step | `trail/<run-id>/step/<encoded-step-key>` |
| Decision or request | `decision/<question-id>` |
| Submitted inbox responses | `inbox/<batch-id>` |
| Epic | `epic/<issue-key>` |
| Published report | `report/<report-id>[/<page>][#<section>]` |

On the originating server, inspect a link with
`collie inspect 'collie://k7m2/agent/0f3c9a1e5b7d4c2a8e6f1b0d9c4a7e2f'`.
Replace the example URL with the one you copied. The JSON includes
`reference`, `type`, `data` and `related`. Follow a step reference for its
evidence. The CLI reads local state and rejects another host’s tag.

### Inspect a remote terminal

Choose **⋯ → Terminal details** in Flock. Collie asks the selected Rex
server for the current terminal size owner, blocked requests, program recovery
information and listening ports. Use **Refresh** if a client moves or an app
has just started. **Resize here** explicitly transfers control of the shared
grid. This check runs on demand and does not add background polling.

**Preview a running app.** Tap a link like `http://localhost:3000/settings`
on Android, Command-click it on Mac, or choose **Preview from Rex** from
the link menu. You can also pick a listener in Terminal details. Check the
server, port and process, then choose **Open in browser**. For remote hosts,
Collie rechecks the listener, binds a private local port and forwards it over
SSH. The system browser handles scripts and WebSockets. Return to Collie and
choose **Stop** to release the port. Closing the dialog or losing the Rex
connection also stops forwarding. Closing just the browser tab does not.

Choose **Keep open** to return to work with the preview running. **Servers**
then lists each server, remote port and local address. **Open** opens the
root page. Reopen the original terminal link to revisit its path. Use
**Stop** on one entry or **Stop all previews**. You can switch to a different
Rex server while a kept preview is running. Kept previews expire when
their terminal disappears, the connection drops or Collie exits.

Only forward trusted HTTP apps. Other software on the device can connect
to the loopback port while it is open. The first version requires an explicit
port and a TCP listener Rex associates with this terminal on 127.0.0.1 or
0.0.0.0. Public URLs, HTTPS links and ordinary local Mac links keep their
usual behavior. Apps with hard-coded origins or ports may need adjustment.
For static overviews, a task report works without a running server.

**Preview or download a remote file.** Choose a `file:///` link or a recognized absolute
artifact path such as `/tmp/result.png` or `/tmp/review.patch`. In a live Chat,
Markdown links such as `[Preview](artifacts/result.png)` resolve from the
agent's working directory on Rex. Use an absolute file URI for paths with
spaces, unusual characters or parent directory steps. Supported files open in a full-window
reader. Markdown uses Chat formatting, plain text stays selectable and
images fit the available space without cropping. Pinch or use Ctrl + wheel
to zoom around a detail, then drag to move around the image. Double-tap
or double-click to switch between fit and a closer view. The same gestures
work on Chat attachments. Use the download icon to save a copy. Installers,
archives and files Collie cannot preview open a download dialog with the
host, path and size. Choose **Download** and select a destination in the
system file picker. Collie stages the bytes privately before writing the selected file.
Saving an installer never launches it. UTF-8 text previews accept up to
256 KiB. PNG and JPEG previews accept up to 8 MiB and 12 million pixels.
Collie keeps one versioned preview in memory, scoped to this connection,
terminal and path. Reopening checks the version with Rex. Changed previews reload.
If the size changes before saving, choose Download again. A file without a version is discarded on close.
**Copy link address** remains available on older servers.

**Check recovery before closing a task.** Terminal details asks the matching
server to verify a local provider transcript for this conversation. Collie Server
checks the transcript header and working folder and returns a status only.
The provider makes the final decision when you resume from **Archive**.
If verification fails, keep the terminal open while checking the provider's
history. A trusted Rex restart command alone cannot establish conversation
continuity. Collie never runs the command from a restart record.
Update Collie Server on each host for transcript checks. Older hosts can
continue to serve terminals and the normal archive workflow.

### Link to a patch

In a hosted task report, link directly to the native patch for a PR associated
with that task. Use a fragment on a page in the same report directory and
percent-encode the PR coordinate and repository-relative path. In Review,
**Command-[** swaps the report and the native patch in the same pane. The
linked agent stays beside or below that pane. With terminal shortcuts on,
**Ctrl-A then V** opens the report and **Ctrl-A then R** returns to the patch.
The report retains your place while parked. Its code links open the patch at
the linked file and line. The command palette also offers **Back to report**,
**Open agent report**, and **Return to patch** when they apply.
Use **Command-P** from a report in Review to return to the diff and choose
a changed file. **Command-F** searches the report. Choose **Find in patch**
from the command palette to return and search the diff.
Patch search starts at the selected code line and wraps within its search scope.

```html
<a href="#collie-review?pr=owner%2Frepository%2342&amp;file=src%2Fparser.rs&amp;line=81">
  Open parser.rs line 81 in Review
</a>
```

Leave out `line` to open the whole file. A link to a line opens just the hunk
that contains it. A line targets the new side by default.
For a finding that spans several hunks, repeat `--also-hunk FILE LINE SIDE TEXT`
when generating the link. The hunk can be in the primary file or a related
file. Use `old` or `new` for the side and quote a distinctive line of code
to verify it. Pass `''` to use the line number alone. Use `--also-file FILE`
to show a related file in full. Review limits navigation to the named files
and resolves repeated references to the same hunk only once.
The Review queue and agent questions start collapsed when you follow a report link.
A single-file finding also hides the automatic file rail. **J/K** move
between linked hunks, including across files.
Choose **Show full patch** to see all PR files and hunks, then **Show linked
changes** to return to the finding. **L** toggles this scope from the diff.
For a finding with several changes, **Shift-C** copies excerpts from its
linked hunks. **Copy linked changes** is also available in **Patch options**.
On a working-tree report, **Show all hunks** expands the fetched files.
Press **Q** in a diff to show or hide questions from its linked agent.
Selecting a question marker opens that question directly.
Use `&amp;side=old` for a removed or original line. **Back to report** opens
the same task report at your reading position. If the conversation moved,
Collie follows the published report to its current terminal. Collie reloads
the page if the source changed while you were in Review.
Swapping back to the diff also keeps your place in expanded unchanged lines.

In a PR patch, right-click a line number or hunk header and choose **Copy
link for report**. The same action in **Patch options** uses the highlighted
line or hunk. Paste the fragment into the report's HTML `href`. Collie
includes short source lines for verification when the link opens. Longer
lines use the line number.
The action also works in staged, unstaged, untracked, and pinned committed
patches. Paste working-tree links into reports for the same checkout.
Right-click selected code and choose **Copy link for report** to link all
the hunks you selected, including selections across files. Use
**Command-Shift-C** (**Ctrl-Shift-C** on Linux) to link the selection or the
currently highlighted line or hunk.

Run `collie report-patch-link` on the Rex host to generate links for
agents or scripts. `--html` escapes the fragment for an HTML `href` attribute.

```sh
collie report-patch-link 'owner/repository#42' 'src/parser.rs' \
  --line 81 --line-text 'return parser.finish();' \
  --also-hunk 'tests/parser_test.rs' 42 new 'assert!(parsed.is_valid());' --html
```

With verification text, Review checks the code on that side of the patch before
highlighting. If the line moved, it follows a unique match in the same file.
If the text disappeared or matches multiple lines, Review explains what
happened and opens the remaining linked changes. It falls back to the linked
file when the finding has no remaining changes to highlight.

For work without a PR, run the same command from the report task's Git checkout
with `--worktree staged`, `unstaged`, or `untracked` and a path relative to
the repository root.

```sh
collie report-patch-link --worktree unstaged 'src/parser.rs' \
  --line 81 --line-text 'return parser.finish();' --html
```

Review reads the patch from the report's Rex terminal. Add
`--also-file src/parser_test.rs` to include another file from the same patch
scope. **Linked files** lists those changes and identifies any missing files.
If the terminal has moved to another checkout, Review shows a message and
leaves **Back to report** available.

For committed changes before a PR exists, use `--worktree committed` and a
local or remote-tracking base branch. The link records the branch point and
HEAD at creation, so later commits and working-copy changes do not change the
patch behind the report.

```sh
collie report-patch-link --worktree committed --base refs/remotes/origin/main \
  'src/parser.rs' --line 81 --line-text 'return parser.finish();' --html
```

A `claude` you type in a Rex terminal is tracked like the sessions Collie
opens. The dotfiles shell runs it as `collie claude`, which starts Claude
with Collie Server's hooks and launch stamp, so Collie shows its questions, settles it
once its reply is read, and doesn't mark it outdated. Subcommands such as
`claude mcp`, print runs (`-p`), background starts (`--bg`), and a run with its
own `--settings` start as typed. Outside the dotfiles shell, opt in per session:

```sh
claude --settings "$(collie claude-settings)"
```

**From agents** displays open questions. Click another agent’s question to
open its task. The selected question’s **Focus terminal** action moves the
keyboard to the exact Rex terminal so you can answer there.
Claude's hook clears its question when the dialog returns. **Resolve** clears
an individual entry manually. Choose **Park task** from terminal **Actions**
or the command palette to say what the task waits on and when it returns. Its
optional **Link** takes the Slack thread or other page the task waits on, or
one of the links the task keeps, offered as chips below the field. The wait
then shows that link by name, with **Open link**, and the task keeps it after
the wait ends. Under **Return**, **At a time** takes
a duration in minutes,
`2h30m`, or a calendar expression such as `tomorrow 9am`, `Friday 3pm`,
or `at 9`. The preview shows the resolved deadline in the Rex host's timezone as you
edit. **Edit wait** preserves the original deadline when you change the note.
Entering a new relative duration starts it from the new save time.
Timed waits become ready based on host time,
including while the desktop is closed. A ready task keeps saying what it
waited for on its row, such as "Ready · Rollout sign-off". A PR wait Collie Server named
itself reads "Ready to return", since the PR's mark on the row shows how it stands. If
that PR merges or closes before you return, Collie Server clears the wait, since there's nothing
left to return for; a wait for the merge itself stays ready. Viewing a ready task's
terminal clears its wait, the same way viewing a new reply reads it. Use **Return to task** (or **Return now**
before the timer ends) to clear the wait and reopen the same live terminal.
**Edit wait** also offers **Clear wait** for the saved wait.
Choose **Until cleared** when the task has no deadline. **At a time** also
offers one- and two-hour presets and a **Tomorrow 9am** preset. Open
**Calendar…** to choose a day and time using the Rex host's clock.
Use **Tab** and **Return** to choose a mode, preset, or calendar control.
**Return** in a text field saves the wait.

In **Park task**, choose **PR changes** to wait for **Approval**, **Merge**,
or **Any change**. You can use a GitHub URL, `owner/repository#42`, or
`#42` in a tracked agent's GitHub checkout. A single linked PR is prefilled.
**Find by branch** shows open PRs for the task's exact checkout. Choosing
one fills the PR field and selects **Any change**.
The host watches even when Collie is closed and outside the Review feed's
working hours. The first successful read establishes the starting state.
When GitHub is unavailable, the wait stays active and shows its status.

Approval requires a human review. A new request for changes, a new check
failure, or closure can also end an approval wait. A merge wait ends on merge
or closure. An any-change wait watches reviews, comments, pushes, and checks.

Ready waits also appear under **Notifications**. Open the associated PR or
return to the agent from there. Archived agents can be resumed from a
notification. **Hide previews** clears the on-screen cards while keeping them
unread. From a terminal with the optional prefix enabled, **Ctrl-A** then
**D** does the same. Dismissals and the latest 200 notifications survive a host
service restart. Both Claude and Codex use the same host wait commands.
**Command-Option-A** opens or closes the notification center on Mac.
Use **Up/Down** or **J/K** to move through it, **Return** on a card to
open and dismiss it, **D** to dismiss the focused notification,
**Shift-D** to dismiss all from the **All** inbox, or **U** to show dismissed
history. Choose **Needs you**, or press **A**, to focus on agent questions and
approvals.

Review also posts alerts when your PR gets new feedback or when its review
decision changes to approved or changes requested. The first successful read
seeds the queue quietly. A failed feed generates one alert until it recovers.
Team requests stay in the Review queue.
[Claude Code hooks](https://code.claude.com/docs/en/hooks)

## Archive and resume Claude and Codex

Choose **New agent…** from **+ New** to start Claude or Codex. Enter an optional task name and a
working directory on the Rex host. The form defaults to the last provider
launched in this profile. With a session selected, you can start
the agent in a new window there or in a new Rex session. Collie adds only the
hooks for this launch. For Codex, review the Collie hooks in `/hooks` and then
send a prompt to register the conversation. Codex controls hook trust.
[Codex hooks](https://developers.openai.com/codex/hooks)

The solid reply bubble beside a task shows it has open questions. Hover for
the count or click to open the oldest question in Activity. An approval keeps
its own preview below the task name.
Press **A** on a task row to open its latest approval or oldest question.
Claude and Codex approval cards open the terminal by default. With
**Answer approvals in Chat** enabled for a task, a matching live request
can also be answered once in Chat. Unanswered cards clear when the
matching tool finishes or its turn ends.

Collie Server records the conversation ID for tracked interactive agents. To start an
agent yourself from Rex, use the Claude settings above, or run
`collie codex-hooks` and merge the emitted entries into your Codex hooks
configuration. Review the Codex entries in `/hooks`.

Claude and Codex resume in their recorded working directory. If a linked
worktree has been removed, Collie Server uses the main checkout it recorded for that
conversation when available.

Collie Server starts each terminal it opens, such as a task's agent, a review or an editor,
from your login shell, so it has the PATH your own terminals get from your
profile: Homebrew, `~/.local/bin` and mise's shims. Rex alone would start it
with only the system folders.

Claude and Codex read the hooks Collie Server gives them once, when they launch, so a
session started before Collie Server's hooks or its login shell changed misses the newer
ones, such as the hook that links the PRs it opens. Its **Actions** menu then offers **Restart
to update**; other tracked sessions offer **Restart session**. A restart closes
the terminal and resumes the same conversation in a new one at the same tab
position, with the current hooks. The task keeps its PRs, epics, questions,
notes, waits, links and pages.

Both menu actions and `collie restart --conversation ID` queue one restart
on the session’s host. Repeating a request while it is pending keeps the
same queue entry. The CLI returns `{"queued":true}` when accepted. Existing
commands with `--when-idle` still work. A circular arrow beside the session
title marks a queued restart. To withdraw it, choose **Cancel queued restart**
in the Actions menu or run `collie restart --conversation ID --cancel`.

Collie Server checks the queue about every 12 seconds, even when the desktop
app is closed. It requires two consecutive idle observations, a recognizable
empty prompt, and no pending approvals. Open Collie decisions don't hold a
restart. They stay open, and the resumed conversation receives their replies.
A restart waits only while a reply notice is being written to the terminal.
An unknown prompt layout can keep a restart pending. A restart resumes the conversation
with the installed harness version. It does not install upgrades or restore
running processes. Archiving or moving the conversation to another pane
clears the request.

To bring existing Codex CLI conversations into Collie on Linux, run
`collie adopt --dry-run` on the Rex host to preview eligible titles.
Run `collie adopt` to register all matches in a single scan. Collie
only scans for adoption when you run one of these commands.

An idle conversation qualifies when the Rex foreground process holds one
exclusive Codex thread writer lock matching a saved CLI transcript. Shells,
busy agents, ambiguous matches and previously registered conversations are
left alone. Adoption preserves the open terminal and its title. Archive is
available immediately. Provider hooks start on the next Collie launch or resume.

In **Sessions**, right-click or hold a tracked agent and choose **Archive
session…**. You can also choose **Archive task…** from the tracked terminal's
**Actions** menu. Confirm the conversation name to close it. The
current Collie Server service verifies the conversation before closing its Rex pane
and preserves any other panes in the tab. **Undo** becomes available after
Collie Server records the archive. You can also
expand **Archived** below the active Agents list and choose a conversation, or
search the **Archive** tab in the inspector. **Resume** starts the original
provider with the recorded session ID and working directory, then selects its
Rex terminal. If the original space is still open, the terminal returns to
its last recorded tab position. Cleanup records the live position before
closing the task, including a tab that you just moved. The agent keeps its
order in the Flock sidebar. Collie Server preserves the conversation's wait, report
link, and open questions if its terminal closes or starts a different
conversation. With Collie and Collie Server updated together, live questions
and waits arrive while Archive loads its own pages. An in-progress resume
holds the conversation while Collie Server checks
its processes. Repeated clicks reuse the tracked live terminal once it
starts. On Linux, Collie Server briefly waits for the process from the exact previous
terminal if it is still exiting. Archive also checks for
live provider processes and reuses a verified Rex terminal for the same
conversation. A resumed provider uses the same configuration directory Collie Server
checked on the host. **Close viewer** closes Collie's
terminal for an active Claude background job and keeps the job running.
Resume it from Archive to reopen that same job. A detached Claude worker
can inherit the originating terminal's Rex address. Collie ignores its
session start so it cannot take ownership of that terminal. Flock shows when the
background job is working, idle, or needs input in Claude, including for a
tracked Claude conversation moved to the background from its terminal. If Claude no
longer lists the exact active job, Archive asks you to check Claude's agent view.

Choose **Hide** to move an archived conversation out of the main archive and
Find. Open **Hidden** in the Archive inspector and choose **Restore to Archive**
to show it again. Its wait, report and pin history stay with the conversation.

The archive covers tracked interactive sessions on the connected Rex host.
Both agents can leave durable questions with `collie ask`. Claude's
`AskUserQuestion` and Codex's `request_user_input` hooks also record
structured questions automatically and clear them when the tool returns.
Codex's asynchronous questions stay open until your next prompt. Questions
from a delegated Codex turn also clear when that subagent returns. A working
Codex task shows how many subagents it delegated and how many returned during
its current turn. Review the Collie `SubagentStart` and `SubagentStop` entries
in Codex's `/hooks` to enable the full lifecycle. Both providers surface
approval requests as attention cards. Claude clears an
approval when the tool completes or the turn ends. Codex clears it when the
turn stops or is interrupted. Open the request to reach the originating
terminal, where you can answer the question or decide the approval.
Approval cards contain the tool name. Chat prose and tool arguments stay
in the terminal.

## Current scope

Rex owns terminal processes, tiled splits, and their identities. Flock
sends terminal input to the focused pane. Review can show an agent preview beside an independent
tuicr terminal or a native patch. Passive views leave server focus,
ownership, and terminal dimensions untouched. The terminal data connection restores a
Ghostty snapshot and then renders live output, including scrollback and
ordered resize. The view accepts snapshots up to 64 MiB and grids up to
500 columns by 250 rows. Agent status metadata refreshes on its own
connection. The host service stores questions, waits, and report links.

Flock shows existing Rex floating layers at their server bounds with
independent terminal input and split resizing. Open **Panes** to minimize or
restore a layer, or move a live pane between tiled and floating layouts.
Drag the top grip to move a floating layer or its bottom-right corner to
resize it. With either grip focused, use the arrow keys and press **Escape**
to return to the terminal.
See [Check for updates](#check-for-updates) for release discovery and installation.
The macOS packaging script produces a locally installable app.

## Compatibility and verification

See [the Collie design system](DESIGN.md) for interaction patterns, semantic
colors, and the steps to rebuild the component board from Rune captures.

- Rust **1.99.1**; Rune pinned to
  `a32440d3cf787e90bb9eafcf6618ea1b67eadfac`.
- The graphics crates are pinned in `Cargo.lock` to Rune's own **30.0.1**
  wgpu set. Keep the lockfile and use `--locked`.
- Linux desktop builds load xkbcommon at runtime. Install `libxkbcommon0`
  on Debian or Ubuntu, and `libxkbcommon-x11-0` when running under X11.
- Rex control API **revisions 19–24**, exercised against **0.1.0-preview.22**,
  **0.1.0-preview.25**, and **1.0.1**. Rex 1.0.1 advertises revision 31 and
  negotiates a compatible revision with Collie. Native terminal close undo
  and tab transfer use revision 24.
- The separate shell creation connection can negotiate revision 31. If
  it drops right after opening a space, tab, or split, Collie can retry
  once with the same request key on the same running server instance.
  Rex returns the existing terminal if it already created it.
- Real Rex smoke checks exercise snapshot decoding, live output, input, resize,
  scrollback on reattachment, agent progress, and cleanup.
- The worker latency harness also drops its private transport and tests
  reconnecting to the selected terminal. Pass a delay in milliseconds per
  direction to model a slower link.
- Zig builds the pinned Ghostty library. If Zig cannot access its package
  mirrors, set `GHOSTTY_ZIG_SYSTEM_DIR` to a directory of the unpacked packages
  for the Ghostty revision locked in Cargo.
- The current Rune pin can render `--snap` captures on this server's llvmpipe
  Vulkan adapter. The `--proof` harness still uses Rune's CPU renderer to
  exercise layout and input routing without a GPU. macOS Metal and WebKit
  checks require a native Mac build.

Run the backend check against a socket you can already access:

```sh
./scripts/smoke.sh /absolute/path/server.sock
```

It creates a disposable session, exercises the same backend the app uses,
and destroys only that session when finished. No model or agent is invoked.
It reads session metadata from the server to verify discovery.

The UI harness drives the real Collie buttons, terminal input routing, and worker
against Rex, then removes its disposable session. Screenshots stay in the
ignored `artifacts/` directory. Build the desktop binary first, then run:

```sh
# Fast offline Collie Server fixtures with an isolated home.
python3 scripts/check-offline.py

# Deterministic UI fixture rendered by Rune, without a GPU.
COLLIE_DEMO=1 ./target/debug/collie-desktop --proof artifacts

# Catch up via the terminal prefix and command palette. Check focus and terminal geometry.
COLLIE_DEMO=1 COLLIE_CATCH_UP_PROOF=1 ./target/debug/collie-desktop --proof artifacts

# Today's whole-inbox view and Done, Dismiss and Drop, from a fake inbox fixture.
COLLIE_DEMO=1 COLLIE_TODAY_INBOX_PROOF=1 ./target/debug/collie-desktop --proof artifacts

# Real UI-to-Rex integration, using a local or SSH-forwarded socket.
COLLIE_SOCKET=/absolute/path/server.sock ./target/debug/collie-desktop --proof artifacts

# Permission completion in sh, bash and zsh, including terminals without a session ID.
python3 scripts/test-permission-guard.py

# Disposable Rex server with both provider launch contracts and the Collie UI.
python3 scripts/test-server-sessions.py ./target/debug/collie-desktop

# Installed Codex against an isolated local model fixture.
python3 scripts/test-codex-questions.py

# Installed Claude CLI and an interactive question in a disposable Rex server.
python3 scripts/test-claude-review.py

# A claude typed in a Rex terminal, through the dotfiles shell, starts with Collie Server's hooks.
python3 scripts/test-terminal-claude.py

# Installed Claude and Codex together with live prompts in Collie.
python3 scripts/test-provider-pair.py ./target/debug/collie-desktop artifacts/provider-pair

# Review with disposable Rex, Git, provider fixtures, and the local review tools.
python3 scripts/test-review.py ./target/debug/collie-desktop

# PR waits, outages, restarts, and the notification controls in Collie.
COLLIE_PR_WAIT_PROOF=1 python3 scripts/test-review.py ./target/debug/collie-desktop

# Review feedback, seen marks, failure streaks, and notification actions.
COLLIE_REVIEW_ALERT_PROOF=1 python3 scripts/test-review.py ./target/debug/collie-desktop

# Today with isolated notes, both provider hooks, real Rex, and the Collie UI.
python3 scripts/test-today.py ./target/debug/collie-desktop

# Exact Claude background viewers and both providers' original conversations.
COLLIE_TEST_TODAY_CONVERSATIONS=1 python3 scripts/test-today.py ./target/debug/collie-desktop

# Today date races and terminal typing while a brief read is delayed.
COLLIE_TEST_SLOW_TODAY=1 python3 scripts/test-today.py ./target/debug/collie-desktop

# Git-backed Today actions, concurrent requests, and recovery after Collie Server restarts.
COLLIE_TEST_INBOX_COMMITS=1 python3 scripts/test-today.py ./target/debug/collie-desktop

# Notes editor scopes, inbox line anchors, and live Rex splits.
COLLIE_TEST_TODAY_EDITOR=1 python3 scripts/test-today.py ./target/debug/collie-desktop

# Two disposable Rex servers, overlapping Collie Server IDs, routing and cold restarts.
python3 scripts/test-multi-server.py target/debug/collie-desktop /tmp/collie-multi

# A process exit in the selected terminal, followed by input in a surviving terminal.
python3 scripts/test-terminal-exit.py ./target/debug/collie-desktop

# The last terminal exits, then Collie creates and attaches to the next one.
python3 scripts/test-terminal-exit.py ./target/debug/collie-desktop --empty

# Terminal focus, size ownership, history and wheel input to full-screen tools.
for mode in focus shared wheel full-screen mouse-tracking copy pan; do
  python3 scripts/test-terminal-exit.py ./target/debug/collie-desktop "--$mode"
done
```

Run `python3 scripts/test-terminal-exit.py ./target/debug/collie-desktop --render-cost`
to measure terminal redraw and live key-to-frame timing on a disposable Rex
server using Rune's headless runtime.
Run `python3 scripts/test-catalog-recovery.py ./target/debug/collie-desktop artifacts/catalog-recovery`
to interrupt only the catalog connection. Add `timeout` to test an
unanswered request while the active terminal keeps accepting input.
Use `preview-retry` to drop a live terminal stream, refuse the first reattach,
and verify recovery with one copy of the typed text and the original control connection.
Use `mutation` to withhold the reply to a saved rename and verify that
Collie reconnects to the original terminal with the updated session name.

Before releasing changes to connection handling, run the full recovery suite
and the multi-server checks against the same debug binary with Rex on `PATH`.

```sh
python3 scripts/test-catalog-recovery.py target/debug/collie-desktop artifacts/recovery all
python3 scripts/test-multi-server.py target/debug/collie-desktop artifacts/multi-server
```

Each recovery scenario gets a temporary Rex server, an isolated Collie
profile and its own output folder. The suite stops at the first failure.
Pass the printed scenario name in place of `all` to repeat that case.
The multi-server check uses duplicate IDs on two hosts to verify routing,
including server-name search in Finder, Archive and Notifications.

Set `COLLIE_TEST_LARGE_QUEUE=1` to exercise 1,200 PRs. Set
`COLLIE_REVIEW_SOAK_SECONDS` to repeat workspace switches, deep links, and
tuicr attachment while the provider feed refreshes.
`COLLIE_TODAY_SOAK_SECONDS` keeps one Collie instance browsing Today and Review
while the host refreshes the brief and preserves a triage decision.

Source checks (restricted to this package, excluding upstream Rune sources):

```sh
./scripts/bootstrap.sh
export ZIG="${ZIG:-$PWD/.deps/zig-0.17.0/zig}"
rustup run 1.99.1 cargo fmt --package collie -- --check
rustup run 1.99.1 cargo clippy --locked --package collie --all-targets -- -D warnings
shellcheck scripts/*.sh
```

Upstream Rune and its vendored dependencies currently emit compiler warnings.
They are kept intact at their pinned revisions.

References: [Rune](https://github.com/anomalyco/rune),
[Rex API](https://www.superlogical.com/rex/docs/reference/api),
[program status protocol](https://www.superlogical.com/rex/docs/build/program-status),
and [rex-attach](https://github.com/nivox/rex-attach) as a protocol reference.

## Transfer benchmarks

Run from the Collie repository root on Linux with Rex on PATH and the desktop build
prerequisites installed. These commands use disposable servers and synthetic
data. The catalog benchmark also runs a typing and reconnect check.

```sh
cargo build --locked --no-default-features --bin rex-latency
python3 scripts/test-rex-catalog.py "${CARGO_TARGET_DIR:-target}/debug/rex-latency" --typing --limit 1500
cargo test --locked --features android-client --lib repeated_feed -- --nocapture
cargo test --locked --features android-client --lib backend::catalog::live -- --ignored
```

With `--typing`, the probe measures restoration of a saved terminal, key
echoes and recovery after an interrupted connection. The 120 ms default
p95 limit includes the round trip. For a high-latency link, specify the
total budget, for example `--typing --delay 80 --typing-limit 200` for a
160 ms round trip plus 40 ms of overhead. The measured excess includes
the proxy, scheduling and Rex as well as Collie.

The catalog probe counts both directions of a warmed Rex connection before
SSH. It compares 48 sessions and 56 blocks, checking that the reduced service
read preserves display names and status records. It reports separate costs
for full reads, background alert reads and unchanged checks of each.
Set `COLLIE_MEASURE_IDLE=1` when running `test-rex-catalog.py` to also
measure two automatic desktop polls after the initial attach settles.

On Rex API 24 and later, desktop and Android clients check the session list
and process change events before reusing details. A missing event, an
unrecognized change or an explicit refresh triggers a full read. Even
without events, Collie rechecks details after five polling intervals.
Older servers continue to receive full reads. The live catalog test starts a private Rex server to check that changes to
agent status, terminal ownership and the session list invalidate the saved
result. The SSH fixture counts
encrypted downstream bytes over TCP for ten nearly identical snapshots.
It verifies the round trip with and without delayed compression. These two
metrics describe different layers and should not be added together. Neither
measures radio traffic or real-world usage. See [Android data behavior](android/README.md#mobile-data).

## Repeatable client measurements

To investigate a desktop window drawing while inactive, run the demo with a
temporary home. Switch focus to another app while keeping Collie visible, then
switch back and quit the demo. The second command checks focus transitions
without opening a window.

```sh
demo_home="$(mktemp -d)"
HOME="$demo_home" COLLIE_DEMO=1 COLLIE_FRAME_TRACE=1 target/debug/collie-desktop 2>"$demo_home/frames.log"
HOME="$demo_home" COLLIE_DEMO=1 COLLIE_IDLE_PROOF=1 target/debug/collie-desktop --proof "$demo_home/idle"
```

Filter stderr for `collie-frame`. Each line reports a frame attempt, focus,
input timing availability, poll and view counts since the previous attempt,
timings and cache counters. Repeated draws with zero changes and zero views
can indicate an animation. A quiet window may produce no lines. Tracing is
off by default and adds logging overhead, so measure CPU with it disabled.
Background desktop windows use reduced motion while still processing updates.

Use the same build profile, host, viewport set and background load for comparisons.
Run from the Collie repository root with a desktop binary. The device sampler requires
`adb` and an already running Collie app. Replace SERIAL with the test device ID.

```sh
python3 scripts/measure-client.py --layouts "${CARGO_TARGET_DIR:-target}/debug/collie-desktop" --rounds 500 --runs 3 --output layouts.json
cargo test --locked --lib large_patch_round_trip -- --ignored --nocapture
python3 scripts/measure-client.py --feeds --output feeds.json
python3 scripts/measure-client.py --android --serial SERIAL --seconds 600 --output device.json
```

Each fresh process measures its first shared layout, then switches among four
workspaces at three sizes. Compare median and p95 CPU layout times, frames
over one 60 Hz frame budget and sampled Linux resident memory after warmup. Display, GPU,
network and application launch time are outside this measurement. The patch
test processes 64,000 lines and checks its result on each pass.

The feed fixture compares unconditional and conditional reads of stable Collie Server
responses on loopback. It counts HTTP request and response bytes, including
headers, and reports JSON payload sizes separately. The check counts match
one minute at normal foreground intervals for each feed measured separately.
These savings depend on an updated server and exclude SSH overhead. Older
hosts continue to serve full responses. Data saver can reduce the number of
checks with either host.

Repeat Android sampling with the same brightness, radio, terminal output,
notification settings and duration for standard and Data saver modes.
Record idle foreground, background and active typing separately. Android
View counters can omit native surface frames. Compare process IDs to catch
restarts. Battery charge is whole-device usage and can be unavailable on
short runs, plugged-in devices or emulators. Record app traffic deltas in
Settings and check cellular totals separately in Android Settings.
Use [the mobile checklist](android/PARITY.md) for hands-on coverage.

## Typing latency regression check

`rex-latency` sends real key events through the desktop's worker to a disposable
Rex terminal running `/bin/cat`, then measures when each echo appears in the
worker's screen snapshot. Its Unix-socket proxy can add delay in each direction.
It asserts that every key is echoed in order, that frames match their selected
terminal, and that the 95th percentile stays within the supplied budget. Cleanup
destroys its own disposable session even when the latency assertion fails.

```sh
rustup run 1.99.1 cargo run --locked --no-default-features --bin rex-latency -- \
  /absolute/path/server.sock 10 120
```

This adds 10 ms per direction and uses a 120 ms 95th-percentile budget. The 24
key samples include a human typing cadence to span the periodic metadata scan.
In a matched run against local Rex with the same added delay, the original
200 ms/shared-connection worker measured **130 ms median / 413 ms p95**; 0.1.1
measured **40 ms median / 42 ms p95**. These numbers exclude native window
presentation and do not establish the MacBook's end-to-end typing latency.

To check startup with a busy Rex server, run
`python3 scripts/test-rex-catalog.py target/debug/rex-latency --limit 1500`.
This opens 48 disposable spaces and 56 terminals over a simulated 8 ms delay
in each direction. Batching independent catalog requests reduced first load
from about 6.6 seconds to 0.5 seconds in the Hermes fixture. Terminal input
travels over its own ordered connection.

The UI proof also exercises creation, input, confirmed closure of a second
terminal, switching back to the first, cancellation, and reconnect. Background
reads carry a generation so obsolete frames and metadata cannot replace the
current selection. Reader tasks and their connections stop when their worker
reconnects or closes. Input is never replayed automatically.

For a partial outage, run
`python3 scripts/test-catalog-recovery.py target/debug/collie-desktop /tmp/collie-preview preview-retry`.
This drops the output stream, rejects its first reattach, and holds the
next screen while the fixture checks the draft and diagnostics. Run the
same script with `COLLIE_TEST_CATALOG_TOUCH=1` and mode `reconnect-catalog`
to interrupt the control connection and let it recover before the screen.
Both cases check that stale output stays read-only.

## Review on the Rex host

Authenticate GitHub CLI on the Rex host. Put a `review.json` file in
`${XDG_CONFIG_HOME:-$HOME/.config}/collie/` on that machine. The repository
list sets the scope for Team PRs and My PRs. Add GitHub teams if you want to
include review requests for those teams.

```json
{
  "repositories": ["owner/repository", "owner/another-repository"],
  "teams": ["owner/platform"]
}
```

Open **Review** in Collie to start reading the queue. Collie checks GitHub every
five minutes during the host's working hours, Monday through Friday from
08:00 through 17:59 by default. Set `"working_hours": null` to poll at any
time, or give `working_hours` a `days` array and inclusive `first` and `last`
hours to set a different schedule. Click the queue's refresh status to read
GitHub immediately, including outside working hours. Press **g** from a
focused review row to refresh without leaving it. The local registry is
read separately every minute.
**Team** shows requests, assignments, and PRs with new activity since your
latest submitted review, including PRs with many recent reviews by other people.
Use `ignored_authors` in the configuration to exclude selected
logins from re-review activity. You can snooze a Team PR to the next
working day or for a week. A new assignment or request returns it to the
queue. Use **Tools** or the command palette for the current pull request's
snooze, restore, and GitHub actions. For My PRs, they also show the available
feedback actions.
**Snoozed** appears below the active Team queue and expands on demand.
For repositories using a review bot, add an optional `bot_gate` object to
`review.json` on the Rex host:

```json
"bot_gate": {
  "repositories": ["owner/repository"],
  "review_labels": ["Needs human review"],
  "approval_labels": ["Bot approved"],
  "other_labels": ["Bot has feedback"],
  "timeout_minutes": 30
}
```

A review label keeps the PR active, including when approvals come solely from
bot accounts or configured ignored authors. An approval label alone moves
a waiting PR into the collapsed **Held by bot** section below Snoozed. Other
configured bot labels put the PR in the active queue. Unlabeled requests wait
from creation, the latest ready-for-review event, or the latest removal of a
configured bot label, whichever is most recent. Set the timeout to `0` to
hold unlabeled requests indefinitely. If GitHub can't verify when a request
started waiting, Review leaves the PR visible and shows a provider message.
**Mine** includes your drafts and prioritizes reviews and feedback you
haven't seen. **Mark feedback seen** records the current feedback locally.
Later comments appear as new, and **Restore feedback** clears the mark.
**Agents** shows worktree reviews projected by `tuicr-reviews`. The agent pane
offers live Claude and Codex conversations from the same Git worktree,
including agents started in its subfolders. Open **Review actions** on an
entry to copy its token or remove it from the queue.
On a legacy review, **Approve** and **Unapprove** record a local decision.
Press **Shift-A** to toggle approval or **X** twice to confirm removal from the
focused row. Pipeline reviews use agent-flow for approval. Removing an
entry leaves the worktree, branch, review files, comments and any running
tuicr terminal in place. A review with recorded base and head commits can open
that pinned range with **Native diff**. The patch follows the recorded commits
when the branch advances. **Tuicr notes** shows saved line, file, and review
comments from the recorded session for that range. Select a line's **Note**
marker to read it in context, or use **Jump to line** from the notes list.
Use **Open tuicr** to write or manage comments.
[tuicr review CLI](https://github.com/agavra/tuicr/blob/v0.27.0/docs/REVIEW_CLI.md)

**Saved** shows PR reviews already recorded by tuicr. Search matches the PR, title,
author, label, or review reason. Click the current sort in Team PRs to choose
repository, author, newest, or oldest. From a Team PR row, **B** cycles these
choices. Collie saves the sort for each profile. Click a Team PR's author to
filter by that exact account. **Esc** clears the filter. In a narrow queue,
hover a PR row for its author, agent, diff terminal, and age. Drag the queue divider or focus
it and use the arrow keys to resize it. **Home** restores the default width. Failed provider reads preserve the last
successful lists. Collie Server keeps a private cache in its state directory so the queue
survives a service restart.
Paste a GitHub pull request URL or `owner/repository#N` into Review search
and press **Return** to open the PR, including ones outside the queue.
On a **My PRs** row, **Return** opens the already linked agent or looks for
a live Claude or Codex task on the PR’s exact head repository and branch.
If several tasks match, choose one. An unlinked match opens its existing
terminal in Flock.

From a Claude or Codex terminal tracked by Collie, associate the conversation
with a PR. The association follows that conversation if you archive and resume
it. Local worktree reviews can also match an agent with the same working
directory.

With the Collie hooks enabled, an explicit Claude or Codex review prompt also
links the task to its PR. Use `/review-flow owner/repository#42`,
`/monitor-pr --repo owner/repository #42`, or start with
`Walk me through PR https://github.com/owner/repository/pull/42`.
A bare number links when the cached Review feed and active waits identify
one PR. The task's **Review** badge opens that PR with its live agent.

Select **Link PR** in the PR inspector to paste a GitHub URL or a
coordinate such as `owner/repository#42`. For an unlinked task, **Find by branch**
is also available directly in the PR inspector. It checks the active checkout
in the selected terminal. Pick an open PR suggestion, then choose
**Link**. Folding or unfolding the phone keeps the active field and its draft.
Each link opens that PR in Review. **Unlink** removes the association.
PRs named in a Claude or Codex task's wait stay linked after the wait is cleared.
For an open discussion thread, **View in diff** in the PR inspector opens the
commented line in Review. The **GitHub** button opens the discussion itself.
In a native patch, select a **Thread** badge or press **Enter** on a highlighted
line with a discussion. The excerpt stays above the patch. **Esc** returns
focus to the patch. **Copy for agent** on the excerpt includes the original
comment text, code, and exact patch location, then focuses the linked agent
for a manual paste. Long comments that exceed the copy limit include a link
to the full text.

Choose **Start review agent** for a walkthrough. Press **r** on a PR row
for a quick review that starts with findings, or **Shift-R** for a detailed
review. With Claude, a quick review runs `/review-flow <n> --depth quick` and
a detailed one runs `/review-flow <n>`, with **Additional instructions** as
its `--focus`; Codex gets a plain review prompt. Pick Claude or Codex and confirm the
working directory. For a PR without an agent, an empty directory field uses
a matching checkout on the Rex host. Collie opens the agent in that checkout's
project space, gives it a read-only prompt, and links the conversation to the
PR. Opening the same review again reuses its live agent. **Start a separate
agent** opens an independent task.
Review launches use a checkout of the PR's repository. The launch dialog
offers a link to the PR when a matching checkout is unavailable.
In Flock, the **Review** chip on a review agent opens its original PR and
keeps that agent selected.

A PR an agent opens with `gh pr create`, itself or through a subagent, links
to its task as it opens: Collie's Claude and Codex hooks read the new PR's URL
from the command's output, including the existing PR's URL when the branch
already has one. PRs a command only mentions, such as `gh pr view` output,
stay unlinked. In Codex, review that hook in `/hooks` once. Link any other PR
with `link-pr`:

```sh
collie link-pr 'owner/repository#42'
collie link-pr --review 'owner/repository#42'   # and show its Review chip
collie link-pr --conversation CONVERSATION_ID 'owner/repository#42'
collie rename --conversation CONVERSATION_ID 'Cache expiry'
collie ask --review 'owner/repository#42' --file 'src/cache.rs' \
  --find 'cache.insert(key, result)' 'Should this entry expire?'
```

### Task links

A task keeps links with its conversation, such as the Slack threads it waits
on, so they can be opened from Collie instead of hunted for. In Activity, the
footer's **Add link** (or **N links**) opens the list: paste a link, give it an
optional label, and press **Return**. The editor follows the keyboard when you
fold or unfold the phone. A Slack thread without a label is named
by the day it started ("Slack thread · Dec 1"). Choose a link to open it in the
browser, which hands Slack links to Slack. The links follow the conversation
through archive and resume.

A link pasted into a wait's note is kept too. The wait then shows it by name,
on its sidebar row and in Activity, where **Open link** opens it. Agents can
keep links themselves:

```sh
collie link 'https://example.slack.com/archives/C0123/p1764600000123456'
collie link --label 'Rollout plan' 'https://docs.example.test/rollout'
collie link --remove 'https://docs.example.test/rollout'
collie links   # the links this conversation keeps
```

A task also keeps the HTML pages its agent makes, such as an overview of a
review or a design, so you needn't scroll back through the session to find
one. Collie Server adds a page when Claude Code writes an `.html` file (Write, Edit or
MultiEdit) or Codex adds or updates one with `apply_patch`, and when the
agent's reply at the end of a turn names one as a `file://` link or an
absolute path. Agents launched before the hooks changed still have their
replies read. In Activity, the footer's **N pages** lists them, newest first,
with when each last changed and its folder. Choose a page to open it in the
Browser view, which can hand it to its default app when it needs scripts. A
page whose file is gone drops out of the list. Pages follow the conversation
through archive and resume. The Browser view opens files on this computer, so
pages from a remote Rex host don't open here.

### Session references

Use **Copy session reference** in terminal **Actions** or the command
palette, or press **Y** on an agent in the sidebar. See
[Share a Collie reference](#share-a-collie-reference) for the link syntax.

The existing `collie session` command accepts the full local ID, six
or more leading characters, or the Claude or Codex conversation ID.
It prints the session’s conversation and transcript, folder, Rex terminal,
pull requests, links, epic, wait, standing, open requests and recent notes
(`--json` for the same information as data).
`collie session` works while the service is offline.
If local transcripts disagree about the provider or original folder, the
command omits their paths and still prints the rest of the session.

A question with a review link has a **View diff** button in Flock. It selects
the file and centers a unique matching line. Repeated matches open the file
with a message. The linked agent's open questions
are visible below the patch and can jump to their changes directly. Drag that
divider or use its **Up**, **Down**, and **Home** keys to adjust the agent pane.
Use **Questions** (shown as **?** with a count in compact layouts) to give the
terminal more room. Collie remembers this choice for the profile. Choosing a
question marker on a patch line reopens its card.
**Agent · Auto** puts the agent and its questions to the right when the patch
has room for an 80-column code line after allowing for the agent and file
list. Under **Patch options**, set the agent placement to **Beside** or
**Below** for that profile. Resize the right pane with its divider or the
**Left**, **Right**, and **Home** keys. Smaller windows move the agent below
the patch. A shorter reading layout gives more rows to the patch while
keeping the agent and its questions in view.
A linked
PR also appears under **PRs** in the terminal inspector. New human feedback
appears first in the discussion. A thread with unread replies shows and opens
the first unread human reply. **D** marks the selected My PR's feedback seen.
Open **Native diff** from a PR row to navigate its files. Review remembers your
last file and line in recent patches. After a restart, opening Review returns
to the last pull request, its saved line or live tuicr terminal, and the chosen
linked agent. A linked thread or question opens its own location.
When you open a patch from a Review discussion, **Back to thread** returns
keyboard focus to the discussion you were reading.
The **Queue** and **Agent** buttons remember which panes you leave open in
this profile.
Review's dedicated tuicr terminals keep running when you leave Review.
They stay out of the Flock space list and shell tabs and reopen on the
same Review item.
The linked agent and tuicr terminals each have a scrollbar for their own
output history.
**Patch options** groups navigation, display, local drafts, copying, and
view changes in one menu. Use **Open view** to return to the overview or
open tuicr where available. Under Display, choose the code layout, file rail visibility, or
agent placement directly.
Press **O** in the diff to open Patch options, or **Return** or **Space**
on the button. Use **Up/Down** to choose a command and **Return** to run it.
Use **Left/Right** within the Layout, File rail, and Agent choice rows.
Press **/** to filter patch actions by name or shortcut. Use **Up/Down**
and **Return** to choose a match. **Escape** returns to Patch options.
**O** or **Escape** closes the menu and returns you to where you opened it.
Click elsewhere or switch panes to close the menu.
**Wrap lines** shows long lines within each column.
In patches backed by an exact Git range on the Rex host, expand the unchanged
lines above, between, or below hunks. The gap controls reveal 20 lines from
either adjacent hunk or all the remaining lines in that gap. Expanded lines
stay open when you switch files or layouts. Staged and tracked working-copy
patches can expand from the original Git blobs used for the patch.
**Find in patch** also searches expanded unchanged lines.
Use **Command-G** and **Command-Shift-G** to step through patch matches
from the highlighted line, even with Find closed. Use Ctrl on Linux.
Switching patch layouts keeps the expanded line you're reading in view.
For pull requests without a
matching checkout, Review can still show the patch from GitHub.
When a refresh moves the highlighted code to a unique line on the same side
of the patch, Review follows it.
If the full-width patch has room for a file rail, automatic agent placement
keeps the rail visible and moves the agent below when space is tight.
The rail reveals the active file when it appears or when you follow a link to a patch.
Scroll through a patch in one view. Each file has a heading with its change
counts and Viewed control. The rail follows the file at the top of the patch.
Selecting a file in the rail jumps to its heading, and hunk navigation
continues across file boundaries.
Press **H**, choose **Focus current hunk** in Patch options, or right-click
a hunk header to read and search just one hunk beside its agent. Press
**H** or **Escape** to restore the previous patch scope on the same line.
While focused, **J/K** move through that scope one hunk at a time.
Drag the changed-file divider to widen or narrow the rail. With the divider
focused, **Left/Right** resize it and **Home** restores the automatic width.
Press **S** in the diff to cycle automatic, split, and stacked layouts.
Press **W** to toggle line wrapping.
The profile remembers layout, wrapping, and the file rail's width and
visibility. In **Patch options**, **Find in patch** (**Command-F** on Mac)
searches the selected file or all files in the patch.
Paste a line to search its source, including leading spaces and tabs.
**Return** and **Shift-Return** move forward and backward through matches.
Press **Escape** to return focus to the patch or button you opened Find from. In
the diff, **Up/Down** highlight one code line at a time. **N/P** change files,
and **J/K** move between hunks.
Press **V** or select **Mark viewed** to track a PR file in this profile.
The mark is cleared from the current progress if that file's patch changes.
Use **U** or the arrow next to the progress count to move to the next unviewed
file. **Unviewed only** in **Patch options** filters the file rail while keeping
the open file in reach. **Go to file** still searches the entire patch.
A wider file rail also shows additions and deletions beside each filename.
When you hide the file rail, the current filename stays above the patch and
follows the scroll. Right-click a filename above the code to copy its path
or change whether the PR file is marked viewed.
The file list shows your drafts and open GitHub discussions tied to verified
lines in the current patch. Use **[** and **]** in the diff, or **Previous
thread** and **Next thread** in **Patch options**, to move between those
discussions across files.
Press **A** on a highlighted line or hunk, or use its context menu to
**Ask agent** from a PR or working-tree diff. **Paste to agent** or
**Command-Shift-Enter** on Mac saves the question as a local draft and pastes
it with the relevant code into the linked Claude or Codex terminal. Review the
prompt and press **Enter** there to send it. **Copy with context**, labeled
**Copy** in a narrow window, saves the draft and copies the question and code
when you want to paste it yourself.
Press **C** on a highlighted line or use the line number's context menu to
write a local review draft. Choose **Issue**, **Suggestion**, or **Nit** to
carry the type into the preview and copied handoff. **Note** keeps the standard
draft. A preview appears below its code on the same side
of the patch. Select the pencil on that line to edit the full note.
Select text in the diff or a task report and press **Command-Shift-M** to
comment on it. In a Linux diff, use **Ctrl-Shift-M**. You can also press **C**
or choose **Comment on selection** in a diff, and choose **Comment** in a
report. Collie keeps the quote and source with the local draft.
A report open beside its terminal in Flock takes comments in place: the
comment opens over the report, just below the selected text, and the page
stays in view behind it. The box holds just your note, since the page
highlights what it quotes. **Paste to Claude** (or Codex) pastes the comment
into the task's terminal and shows it, ready for **Enter**; **Escape** cancels.
Copy a comment with its context from **Drafts**. Closing the comment returns
to the report. While you write, the quoted text stays highlighted in blue on
the page. **Drafts** opens over the report too, so Flock stays where it was.
While a dialog covers a report or the Browser, Collie shows a still of the
page in its place, and refreshes it when you save or delete a comment.
Drafts follow the report even when its PR links change. Save them for later,
copy them with context, or prepare them in the linked agent terminal.
After selecting expanded unchanged lines, you can reopen the draft from its
pencil on the old or new side. Press **X** to focus the next collapsed gap and
**Enter** to expand it. **Up/Down** moves through code and expanded lines, continuing into the next
file when you reach a boundary. Press **C** on an expanded line to comment.
Press **Z** or choose **Collapse unchanged lines** from its context menu to
fold that gap. **Go to quote** in Drafts can reopen the context.
Press **D** in the diff to open **Drafts**. From the linked agent terminal,
use **Command-Shift-D** on Mac or **Ctrl-Shift-D** on Linux. **Escape**
returns focus to the agent. A question can reopen its original Claude or
Codex conversation and reveal its code, even if the conversation
has moved to another terminal. Use **Up/Down** to choose a draft, **Home/End**
to go to the first or last, and **Enter** to open it. Use **E** to edit, **O**
to go to its source, and **Y** to copy it
with context. When you return to Drafts from the source or agent, Collie
restores the selected draft and your filter. **P** prepares a saved question
in its original conversation, even if it moves to another Rex terminal while
you write.
Press **Enter** in the agent terminal to send it. To discuss
several questions at once, add them to one message with **Space** or **Add
to message** in **More**, then press **P** or **Preview message** to review it before
Collie pastes it into their shared conversation. The message keeps its
questions when you go to a source from Drafts and come back.
Press **Delete** in the list to remove the selected draft. Open **More** or
press **M** for **Delete selected draft**, **Copy all**, and other actions.
**Copy all** includes filtered-out notes. **Delete shown drafts** confirms
the number of drafts that match the filter. With an empty filter, use
**Delete all drafts**. Choose the search icon or press **/** to filter by file,
quote, note, type, or conversation.
Drafts offers **Undo delete** or **Command-Z** (**Ctrl-Z** on Linux) for the
last delete in the current review while Collie is open, including everything
the bulk action removed.
Use **Drafts** or **Command-Shift-D** in the report to return to an existing
comment. **Command-Shift-O** opens the report outline. Filter by a heading
or its parent. Use **Up/Down** or **Page Up/Page Down** to move through the
results and **Enter** to jump to a section. Collie scans the first 2,048 headings.
Reopening the outline on the same report page restores your filter and selection.
**Open Review drafts** in the command palette also works from either view.
**All review drafts** opens the saved notes for this profile. Choose a note
and press **O** to open its source. Collie jumps to the saved passage or code
when it can verify the location. Reopening the library after visiting a source
restores the selected note and filter. Working-copy drafts opened from the library use the
saved Git comparison and terminal or conversation. Drafts on a registered
review worktree reopen while it has the same recorded commit range.
If the draft limit is reached, **Manage saved drafts**
lets you copy existing notes or choose **Delete selected** to remove a note.
**Undo delete** restores the note. **Back to draft** returns to what you were writing.
**Go to quote** brings the original highlighted passage back into view in
the patch or its report page. In split view, Collie scrolls the quoted line
within its own column. Older drafts offer **Open report** to return to their
source page.
Current report drafts mark the quoted passages on the page in purple, and the
pointer becomes a hand over them. Click a marked passage to open its saved
draft; beside its terminal, the draft opens next to the passage. If marks
overlap, Collie opens Drafts so you can choose. **Next comment**, or
**Command-Shift-Down**, scrolls to the next marked passage and selects it;
**Command-Shift-Up** goes back. Closing a draft opened from the page returns
keyboard focus to that page. If the page has changed, the local draft keeps
your original quote and comment. **Find in current report** uses the quote
to search the current version of its page.
Working-tree drafts follow the task that opened the patch.
Choose **Resume conversation** on an archived question to reopen its agent
alongside the diff. **R** resumes the selected archived question from the
draft list.
**Drafts** lists the current patch's notes for editing,
copying, and jumping to their code. **Copy all** collects the current patch's
notes and their line locations for handoff. Saved code questions also include
the original excerpt when you copy them after the patch changes. Notes from
an earlier patch remain available with their original location and text. **Find current line** jumps to the same
code when it has one match on the same side of the file's patch, including
Git-detected renames. **Find current hunk** matches the same additions and
deletions if the hunk moved. Use **Move to selected line…** to confirm a new
line anchor.
Use **Command-S** (**Ctrl-S** on Linux) in the editor to save a draft locally.
Press **?** or choose **Copy line** in **Patch options** to copy the highlighted PR line and
focus the linked agent. Use the line number's context menu for a specific
old or new side.
Press **!**, choose **Copy hunk** in **Patch options**, or right-click a hunk
header or line number to copy its changes and source. For a long hunk, the
excerpt stays around the selected line and shows where rows were omitted.
Use **Refresh patch** in **Patch options** or **G** in the diff to reload the current PR while keeping
your place. Collie keeps the last loaded copy available if the refresh fails.
**Go to file** (**Command-P**) jumps to a changed file by its name or path.
Both **Go to file** and **Find in patch** are also available in the command palette
while reading a native patch.
In the file rail, **Up/Down** and **Home/End** move focus through changed files.
Press **Return** to open the focused file.
In that picker, **Hunks** searches the current file’s changed sections by
function name or line range.
Stacked and split layouts highlight edited text within paired lines.
Supported source files also show syntax colors. The patch opens immediately
while colors are prepared, and large files keep their plain diff view.
A question linked to a line puts a **?** beside it. Select the marker to open
the question next to the patch. Opening its diff from Flock follows the
original conversation if it moves to a new Rex terminal. Review closes that
input route while the conversation is unavailable.
Choose **Copy path** in **Patch options** or click a line number to copy its path and line. On
Mac, right-click a line number to copy the source text. With the diff
focused, **y** copies the highlighted location or, with no highlighted
line, the file path. The left side of a rename uses the original path.
To move an earlier note, highlight the intended line in that file, open
**Drafts**, and choose **Move to selected line…**. Compare the locations
and confirm. Collie keeps the old note when the selected line already has
a draft.

A linked PR opens to its agent. Queue rows show linked Claude or Codex terminals
and any open tuicr terminal for the PR. Press **A** on its queue row to focus the agent
terminal. Choose **PR details** from **Tools** beside the agent to see checks, merge status,
GitHub labels, open review threads, and recent conversation. Team rows show
label colors, and the filter matches label names. Select a current thread’s file
location to open its file and side of the patch. Older thread excerpts are
available through their GitHub links.
Press **Down** from the queue filter to enter the results. **Up/Down** or
**J/K** move between reviews while the queue retains keyboard focus.
**Tab/Shift-Tab**, **Left/Right**, or **H/L** jump to the first review in an adjacent lane.
From a row, **/** focuses search, **F** opens the queue scope picker, **Shift-D** opens the native patch,
and **D** marks your PR’s new feedback seen.
Press **Return** or double-click to open the selected row. A Team PR focuses
its linked agent or offers a walkthrough. A My PR opens its linked agent,
offers a read-only reply draft for new feedback, or shows its native patch.
A saved review opens tuicr. **Esc** clears the filter or moves to the
review panes.
Press **B** from a Team PR to change its lane’s sort and keep your selected row.
**U** toggles its author filter. **S** snoozes to the next workday,
**Shift-S** snoozes for a week, and **S** on a snoozed row restores it.
Expand **Snoozed** to see those requests below the active queue.
Use **C** to copy a review reference or **O** to open the PR in GitHub.
Starting a review agent keeps the selected PR open and focuses the new Claude or Codex terminal there.
You can use a new Codex review terminal while its tracking is pending. To enable
tracking, review Collie's hooks with `/hooks` in that terminal and send a prompt.
Reopening Review on the same Rex host can recover the pending terminal from its PR.
When a PR has multiple linked agents, **Switch agent** opens the other conversations
while keeping the diff in view.
On Mac, `Command+\` cycles through the visible Review panes and returns
to the selected queue row. **Page Up** and **Page Down** scroll PR details when that pane has focus.

**Open tuicr** or **T** from a focused queue row opens a review in a separate
Rex terminal beside the linked agent. For a first-time PR, Collie uses the
linked agent's matching checkout or a checkout in the Rex host's projects
directory. Press **T** again from that row to focus the same review terminal.
Drag the divider between tuicr and the agent to adjust their split. With the
divider focused, use **Left/Right** to resize and **Home** to reset. Collie
remembers the width for your profile.
Click either terminal to type or paste while the review stays open. **Command-V**
keeps clipboard text ahead of any keys you press after it. Drag to
select terminal text and press **Command-C** to copy it. Press **Command-F**
in a terminal to search its output, or in the native diff to search the patch.
Right-click either terminal for copy, paste, Find, and actions for a link under the pointer.
The agent pane uses
the terminal size already set in Rex. Both terminals support the
wheel and trackpad, including while running a full-screen terminal program. Collie requests its size without displacing
another Rex client. **Take size** is available when another client owns it. Switching back
to **Flock** releases control and keeps the review process available. For a
manifest review, Collie passes the exact base and head commits from the registry.
A stale or missing worktree is visible in the list and cannot be opened.

Review reads GitHub without publishing changes. The Agent Reviews queue can
toggle legacy approvals and remove a registry projection. Pipeline
approvals stay in agent-flow. Actions inside the tuicr terminal use
tuicr's usual behavior. Native patches are limited to 8 MiB, 3,000 files,
and 200,000 lines.

## Today on the Rex host

### Engineering brief

Open **Today → Brief → Morning ▾ → Engineering brief**. At very narrow
widths the selector says **Brief ▾**. You can also search for **Engineering
brief** in the command palette from Flock, Trails, Today, Review or Epic.
Select **Generate brief**
when you want to spend Codex usage on a fresh web search. There is no schedule.
Opening Today, changing devices, reading an edition or saving an idea never
starts research. You can leave the app and check Collie’s notification center
when you return.

Each edition offers up to six stories and a short theme. It covers AI model
releases and general AI news, coding tools, product design, engineering practice
and career development. Each summary leads with a finding or technique.
For **Watch** and **Listen**, the summary starts with a suggested excerpt
of up to five minutes. The duration is the full runtime when known. Use the
range to seek on the source site. **Read**, **Watch** and **Listen** open
the original link. Tap **Save** on a story to keep it
in **Saved**. Open **Details** to see the source domain, copy the original
link, adjust a topic’s priority with **More like this** or **Less like this**,
or choose **Discuss** to prepare a conversation about the story.

**Editor’s pick** highlights the story most worth your time and explains why.
When the research suggests a practical improvement, **Recommendations** opens
up to two proposals for Collie or your workflow. Each includes an action,
the expected benefit, a success check and one or two source links. A brief
can have no recommendations. Older editions retain their original **Story ideas**.

Choose **Save idea** to keep a proposal in **Ideas** or **Review task** to
open an editable agent task. Check the destination server and directory,
choose the agent and press **Start** to run it. Reading, saving or opening
the draft does not launch an agent.

Update Collie Server on the primary host. The host needs a signed-in Codex CLI
with live search and JSON search results. No notes checkout is needed.
Generate runs the [Engineering Trail](workflows/engineering.js) with up to
six Codex calls in 15 minutes. Two workers search in parallel for Rex and
Rune changes and for wider engineering news. A separate critic can request
one follow-up search and reassessment before an offline editor writes the
edition. Only URLs cited from this run's observed search results can pass
publication checks. Each worker runs at medium effort in an empty temporary
directory with read-only access, shell tools disabled and user configuration
ignored. Each generation appears in Trails on the same server. Open the
Trail from the progress message to follow workers or cancel in Run actions.
The link beside an edition opens the run that published it, even if a later
check found no new stories. In Trail details, **Open engineering brief**
returns to that edition. Cancelled runs leave the previous brief in place.
Anyone with access to this server's Trails can inspect search questions,
findings, critique and draft output. Today keeps the raw reading history
and preference scores out of the stored Trail input.
A Library copy can produce an edition for review without writing to Today.

Search workers receive public topics and optional selected links. The editor
receives topic scores and up to 180 recent
story titles, topics and event identifiers, plus ideas from the last 30 stories.
The editor also receives summaries and available lesson identifiers from the two
most recent editions so the editor can skip familiar takeaways even across
different topics. Workers receive no checkout path, terminal output,
private notes or repository files. Keep optional interests and sources public.

To customize the defaults, create
`${XDG_CONFIG_HOME:-$HOME/.config}/collie/engineering.json` on the primary host.
All fields are optional. Keep `sources` and `interests` within 2 KiB combined.
Add a `model` string to pin an available Codex model.
Set `collie_checkout` to the absolute directory containing Collie’s
`src/client.rs` and `android/AndroidManifest.xml` to prefill the working
directory for Collie tasks on this host. Workflow tasks keep the usual
directory picker.

```json
{
  "sources": "Include the Rust blog and GitHub Engineering.",
  "interests": "Remote agents, mobile terminal design and engineering leadership."
}
```

Every manual edition asks Codex to check stable [Rex releases](https://www.superlogical.com/rex/changelog) across server and client feeds,
the [server API](https://www.superlogical.com/rex/docs/reference/api), and
[Rune changes](https://github.com/anomalyco/rune/blob/dev/CHANGELOG.md) including
dev commits and merged PRs even without a stable tag. Collie Server supplies the
Rex server version and Rune pin when available. The [client audit](docs/rex-client-audit.md)
maps ideas to existing controls. Include a change only when it offers a concrete opportunity or
compatibility concern. Rolling changelog links can recur for distinct release
or revision identifiers. See [Rex opportunities](docs/rex-opportunities.md).

Alongside the release checks, each edition rotates through two focused
searches from four areas: agent decisions, production incidents and recovery,
interaction design, and career development. Sources include METR, Grab
Engineering, KDE Blogs and QCon transcripts. The editor also looks for
short passages in interviews and talks. No category has a minimum count.

The first search covers the past week. Later requests look back to the
last edition, up to 30 days. Research and field reports always get at least
seven calendar dates including today. At most one previously unseen discovery
can come from before the news cutoff. The original publication date stays
visible. Collie Server stores editions, saves and feedback in
its SQLite database and rejects repeated source URLs, headlines and event
identifiers. It also rejects matching lesson identifiers within an edition
and across the previous two editions. Paraphrases may slip through when the
editor assigns different identifiers. It checks publication dates and
recognizes alternate links for YouTube videos, Spotify and Apple Podcasts
episodes, and abstract, PDF and HTML views of the same arXiv paper revision.
This also covers previously saved stories. Different coverage of the same news can still slip through
when the model assigns different identifiers. A source must appear in live
search results. Summaries are model-generated, so follow the link for
details. If no stories qualify, the last edition stays available.
Use **Earlier** and **Later** to browse editions including multiple editions
on the same day. Older clients retain their existing morning brief behavior.

Run `python3 scripts/test-engineering.py` for offline provider and database
checks. Add a desktop binary and an output directory as arguments to exercise
the native reader against an isolated Collie Server instance with simulated news.

### Morning brief and triage

Choose **Today** to read a morning brief and triage your inbox with the active
Rex terminals beside them. Its terminal tabs and splits share the space scope
and shortcuts from Flock. If the optional Ctrl-A prefix is enabled, **Ctrl-A O**
cycles between Triage and Brief, and **Esc** returns to the terminal.
In other workspaces, the **Today** tab shows how many items remain to triage.
The count updates after decisions and as the host refreshes the notes.
Drag the dividers to resize the reading pane or give more height to Brief
or Triage. With a divider focused, use the arrow keys to adjust it and
**Home** to reset it. Set `notes_root` in
`${XDG_CONFIG_HOME:-$HOME/.config}/collie/today.json` on the Rex host, or
set `COLLIE_NOTES_DIR` in the Collie Server environment.

```json
{"notes_root": "/absolute/path/to/notes"}
```

Today reads `briefs/YYYY-MM-DD.json` and falls back to the corresponding
`.md` file. Use **Earlier** and **Later**, or `p` and `n` while Brief
has focus. **Today** returns to the current host date. Use Up and Down to
move across rows, Left and Right to pick a reference, and Enter to open it.
Older Markdown briefs support the same row navigation. Use **⋯** for Brief
actions. **Copy brief** or `c` copies the selected day's brief as Markdown, with its action items and
clickable source links. This preserves the brief's original commitments as
you handle items in Triage. When you read an earlier brief, **Triage today**
keeps the current action list available. Today's meeting list shows a
current-time line from the Rex host's clock. An example version 1 brief follows.

```json
{
  "version": 1,
  "date": "2026-11-20",
  "window": {
    "from": "2026-11-19T09:00:00-05:00",
    "to": "2026-11-20T09:00:00-05:00"
  },
  "generated_at": "2026-11-20T08:45:00-05:00",
  "did": [
    {
      "title": "Review cache changes",
      "text": "The patch is ready for review.",
      "refs": [
        {"kind": "pr", "label": "Cache PR", "repo": "owner/repository", "number": 42}
      ]
    }
  ],
  "outlook": {"meetings": [], "next": []},
  "items": [
    {"tag": "mine", "text": "Confirm the rollout window", "source": "standup", "refs": []}
  ]
}
```

To write a brief from Today, configure a producer that you already use to
collect and summarize your notes. Choose either `claude` or `codex`. The
relative `brief_skill` points to a `SKILL.md` in your notes directory, and
`wiki/inbox.md` must exist there.

```json
{
  "notes_root": "/absolute/path/to/notes",
  "brief_provider": "codex",
  "brief_skill": "skills/standup/SKILL.md",
  "brief_automatic": false
}
```

Press `g` in the Brief panel, where the key hints list it, to start the
configured agent in a Rex terminal named **standup**. During a run **Show standup
terminal** (or `g`) shows the existing terminal. Set `brief_automatic` to `true` to run once on a weekday
between 07:30 and 16:00 in the Rex host's timezone when that day's file is
missing. The host claims a run once across clients and keeps existing active
tabs selected on automatic starts.

The producer's first message includes the date, notes skill and output
contract. It can get a valid example with `collie brief-example --date DATE`,
check its temporary output with `collie check-brief --date DATE FILE`, then
publish from that exact Rex terminal. Publication validates the whole document
before replacing the day's JSON and sends an in-app notification linking to
that day. The skill and any data sources it uses are configured locally.
Collie Server runs `brief-example`, `check-brief` and
`publish-brief` in Rust through either command name. Rust also schedules
runs, opens standup terminals through Rex and starts Claude or Codex
with the same hooks as an interactive agent launch.

Before it writes the brief, the run ingests the notes that came in since the
last ingest: every `raw/**/*.md` in the notes directory changed in the last 30
days that no `wiki/sources` page cites (its `raw_path`), oldest first, through
the notes repo's auto-ingest workflow in `CLAUDE.md` and its commits. That is
mostly yesterday's meeting transcripts, so their action items are in
`wiki/inbox.md` before the brief is gathered. The run is unattended: a source
the workflow would stop to ask about is left out and named in `sources_note`,
and older uncited files are left to a hand ingest. Each note gives the run five
more minutes before it counts as stalled, and the Brief says how many it is
ingesting. Today's triage slice shows the ranking but waits to be picked until
that run has saved its brief, failed or stalled, and, with `brief_automatic`,
on a weekday before 16:00 until the run has started, so the new items rank into
today's slice rather than tomorrow's. What is handled meanwhile keeps its slot.

PR references open native Review. Press **Return** on a focused Triage link
to open it. **Back to Today** returns to the brief date and the reference
that opened Review, including after stepping into Epic and back.
If the brief is rewritten, focus follows a reference that still appears once.
A `session` reference takes the coding
agent's conversation UUID in `session_id` and opens its tracked Rex terminal
or resumes the archived conversation. If you choose another session while the
first is opening, the latest choice gets terminal focus. On a Linux Rex host,
a reference can also reopen an untracked Claude or Codex transcript in its
original working directory. A reference to an active Claude background job opens a viewer
for that exact conversation, even before a project transcript exists.
Closing the viewer leaves the background job running. Collie Server reuses a verified
live Rex terminal and stops if another conversation process makes the target
uncertain. This uses the host's configured `CLAUDE_CONFIG_DIR` or
`CODEX_HOME`, with the provider defaults otherwise. Web references open
ordinary HTTP and HTTPS links. Meeting times are shown in the Rex host's timezone.

Triage reads unchecked entries under `## Open` in `wiki/inbox.md`. It
freezes up to seven `#mine` and `#waiting` items each day, includes actions
from today's brief, and puts informational entries in **Skim**. The **FYI**
count opens that list. Move down past the last action item to reach the
disclosure, then press **Enter** to open it.
Choose a row to read its full title, scroll its updates, or preview its linked Markdown source.
Select its line number or press **E** to read the original inbox line with its
surrounding entries.
Choose **Edit in terminal** in that preview, or press **Enter** on an inbox
item in Triage, to open the current line in the notes editor. **Edit brief**
or **E** in Brief opens that day's file, including a JSON brief that needs repair.
Collie opens a split beside the notes terminal or creates a notes space.
The host uses Neovim or Vim by default. Set `notes_editor` in `today.json`
to an argument list for another editor. For example, use
`["nvim", "+{line}", "--", "{file}"]`.

In Triage, use arrows or `j` and `k` to select, `d` for the item's Done
action, `s` to snooze until tomorrow, **Shift-S** for next Monday, `u` to undo the
latest action, or `f` to toggle skim. The `t` and `w` snooze shortcuts also
work. With inbox commits, `x` or **Drop** marks an inbox item as won't do.
Press `r` or click the handled count for the last 20 actions
today, with individual undo available for ten minutes.
The short Undo notification follows you when you switch workspaces.

Choose the count of items left in the inbox at the end of the Triage
heading, or **Inbox** when there is no count to show, or press `i` to see
every open item in `wiki/inbox.md`, not only today's picks. Each row shows its
tag and ranking reason, and whether it is in today's list, snoozed and until
when, or dismissed today. Search titles,
notes and sources with `/`, and filter by **All**, **Mine**, **Waiting** or
**FYI**. A selected row has the same actions and links as in today's list.
Press `i`, `Escape` or **Today** to return. Hosts from before the inbox view
leave the count as plain text.

Choose **Draft task…** or press **A** on an item to open an editable agent
task in the configured notes directory. The first message includes the
selected item. Choose Claude or Codex and start it when the draft is ready.

Collie Server stores dispositions in its private database. Without inbox commits, an
inbox item's Done action is **Dismiss for today**: it hides the item until the
host date rolls over and leaves the line open in your notes. A brief item's
**Done today** works the same way. Either holds its slot for the day.
Snoozes last through the next local midnight
or until the next Monday. Removing a line outside Collie can free its slot.

Set `"inbox_git": true` in the host's `today.json` to enable inbox commits.
Point `notes_root` at the root of a checkout on a Git branch, with a clean
`wiki/inbox.md`.
**Done & commit** moves an inbox entry into `## Done`. **Drop** or `x` moves
it there too, marked as dropped, for an item you won't do. **Keep in inbox** or
**Shift-K** adds the selected brief item under `## Open`. Each creates a local
commit for `wiki/inbox.md` using the checkout's Git identity and signing
settings. Git hooks check the inbox change in a temporary worktree. A rejected
check keeps the triage item available and shows the hook's reason. Undo creates
a new local commit and keeps other tracked work intact.
Git decisions stay with the notes repository and branch where you made them.
After switching branches, refresh Today before committing from the new branch.
The ordinary Done action on a brief item and both snooze actions stay in Collie Server.
The recent actions list shows which decisions created Git commits.

Each open inbox line ends with a block ID such as `^k3f9a2`, which Today uses
as the item's identity, so rewording a line keeps its snooze and history.
Agents edit the inbox with `collie inbox` (`add`, `update`, `done`,
`drop`, `retag`, a batch `apply`, `list` and `validate --fix`), which keeps the
format valid and never commits. Set the `triage` object in `today.json` to
change how many items Today picks and when an item counts as new, waiting or
stale. [docs/notes-inbox.md](docs/notes-inbox.md) specifies the format, the
commands and the settings.


## Epic workspace

Open **Epic** from Flock or Today. **Command-E** on Mac or
**Control-Shift-E** on Linux also opens it from the keyboard. The workspace
reads `~/.agent-teams/runs/epic-*/epic.json` on the Rex host. Set
`COLLIE_EPIC_ROOT` in the Collie Server environment to use another runs
directory. It includes runs touched in the last two weeks and older runs
whose Claude or Codex conversation is still registered.

The **NEXT** badge stays on the recommended card as you browse. Press **N**
in the graph to jump back to it. A building card shows completed slices
when the run reports progress. Select a count to cycle through its stories. A gate
shows its next step in the graph and full instructions in Story. A stackable
story can build on approved agent branches but still waits to land.

Wave 1 starts with remaining work. **Critical** marks stories on a longest
remaining chain. Slack estimates how many waves a story could wait without
lengthening that chain, assuming equal duration and parallel work.
**Unblocks** counts distinct downstream stories, including indirect ones.
Completed stories and follow-ups sit outside the numbered waves. Press
**D** to show or hide completed stories without changing wave numbers.

The graph distinguishes stacked and
waiting edges, and combines run plans, gate ledgers, reports, and available
Review evidence. An active run with missing progress remains in Building,
and an available completion report establishes that the run ended even if
the gate ledger cannot be read. Choose **Find an epic** in the command palette
or press **/** from the graph to filter the run list by key, title, or driving
agent. Press Return to open a match.
Drag the divider beside the Epic list to resize it. With the divider focused,
**Left/Right** resize it and **Home** returns to the automatic width.
Use **Hide epic list** under **Panels** or press **E** from the graph to give
the waves more room. **Show epic list** or **/** restores the list and focuses
search. The profile remembers the list's visibility and width.
Use the arrow keys to move between stories, **D** to toggle completed stories,
and **G** to reread the current evidence. Choose **Hide story details** under
**Panels** or press **I** from the graph to make more room for the dependency
waves. Both panel controls are also in the command palette. The graph header
offers the current driver while Story is hidden. The profile remembers each
epic's selected story and whether you hid the story pane. The
story pane can open a linked PR, jump from a listed changed file to its
native diff in Review by click or **Return**, or open the terminal driving
the epic. **Browse more files** opens Review's searchable file picker.
Click the open request heading to focus that question or approval
in Flock Activity. When several requests are open, click the request
count to go to the oldest one. **Back to Epic** in Review restores the
story and file row you were reading. Epic reads the run data in place.

For a GitHub repository, Collie Server uses the host's existing `gh` authentication to
read matching PRs, review decisions, checks, and file summaries. Refresh runs
in the background and retains prior evidence if GitHub is temporarily
unavailable. [GitHub pull request fields](https://docs.github.com/en/graphql/reference/pulls)

Set `COLLIE_EPIC_JIRA_URL`, `COLLIE_EPIC_JIRA_EMAIL`, and
`COLLIE_EPIC_JIRA_TOKEN_FILE` in the Collie Server environment to add Jira Cloud
story and dependency evidence. The URL is the HTTPS site origin, such as
`https://example.atlassian.net`. The token file stays on the Rex host. Instead,
Epic can read Jira through the Atlassian CLI on its own sign-in, as Herdr does:
sign in on the Rex host (`acli jira auth login`) and put `{"jira": "acli"}` in
`epic.json` in its Collie configuration directory. Epic only
uses read operations against Jira and GitHub. [Jira issue search API](https://developer.atlassian.com/cloud/jira/platform/rest/v3/api-group-issue-search/)

Collie Server keeps what it last read from Jira and GitHub in its state directory
(`epic-*.json`, readable only by you), so after a restart an epic shows at once
and refreshes in the background. `acli` can't search for links between stories,
so the first read of an epic views each story, which takes about a minute for
twenty stories. Later reads view only the stories a Jira search says changed
since. The Epic list names each epic by its Jira summary, unless its run names it.

```sh
python3 scripts/test-epic.py ./target/debug/collie-desktop artifacts/epic
```

## Session retrospectives

In Collie Chat with Claude or Codex, type `/collie-ret`, select a command,
add any focus and press Send. The current agent reads the instructions
bundled with the task host and responds in the same conversation. The
personal `/retro` and `/retro-consume` commands are unchanged.

| Try this in Chat | Scope |
| --- | --- |
| `/collie-retro` | This session, user feedback and related activity |
| `/collie-retro trail` | Runs owned by or discussed in this conversation |
| `/collie-retro focus on why verification kept failing` | One question across the relevant attempts |
| `/collie-retro decisions` | Questions, follow-ups, submitted answers and dismissals |
| `/collie-retro --days 7` | Desktop journal on this host, optionally with `--profile NAME`. Requires Python 3 |
| `/collie-retro-consume --pending` | Discuss outstanding findings without editing source |
| `/collie-retro-consume` | Verify and apply accepted improvements |
| `/collie-retro-consume --target trail-feature` | Limit accepted work to a specific target |

Paste a Collie reference after `/collie-retro` to select another session,
Trail, step, report, decision, inbox or Epic on the same host. The agent
can follow evidence links and review the relevant transcript locally.
A successful run can still have involved unnecessary retries or confusing
interactions. Include what worked well and should be preserved.

The [capture skill](skills/collie-retro/SKILL.md) saves proposals and gives
you a retro ID. Ask for discussion only to skip saving. Choose what to accept,
watch, defer or decline. Later, use `/collie-retro-consume` followed by the
retro ID in a session with the owning checkout. The [consumer](skills/collie-retro-consume/SKILL.md)
checks for prior fixes, conflicts and reversals. It records an implementation
after verification. Merging, installing and publishing are separate requests.

From any repository, use `collie retro skill` or `collie retro skill --consume`
for the same instructions. To look up previous work, run

```sh
collie retro recent
collie retro list --pending
collie retro list --pattern surface-unread-outcomes
collie retro list --status implemented --target decision-inbox
```

`collie retro show ID` includes every choice for that capture. Capture IDs
identify reviews. Numeric finding IDs and versions identify individual
decisions. The history is private to the task host's Collie Server state directory
(`retros.sqlite3`), shared across that host's sessions. The optional journal
profile selects desktop evidence only. Store short observations and references
instead of raw transcripts. Evidence may expire independently of the ledger.
Submitted decision history is available to retros. Draft answers remain private.

## Trails

When building a Trail, see the [authoring contract](docs/trail-authoring.md)
for the design rule and runnable starting points. Open **Trails > Library**
to inspect and copy a preset. Each saved copy has its own approvals. Use
`collie workflow skill` for the API supported by the installed host.

Use **Flock** for your agent conversations and terminals. Open **Trails**
to follow a workflow on its task host. Pick a run to see its stages, then
select a step to inspect the attempts, checks and evidence. On a narrow
screen, move from the run list to its execution and details. Leaving
Trails keeps the run going on the server.

Open Trails from the workspace tabs or press **Ctrl-A** then **Shift-T**.
Use the layers icon on a running workflow to jump to that exact execution.
**Decision** opens the current question and its confirmation controls, even
when you are inspecting a previous attempt. Select an Epic story, then
choose **Focus child Trail** in Details. Back returns to the story.

**Now** shows proposed, active and blocked work separately from the
event pages. A child can finish while a parent awaits approval. Revisit a
run to see **Since last visit** and follow changes to their exact attempts.
Visits belong to this device, host and history. Reading a result leaves
decisions and unresolved findings open.

To share a run with an agent, highlight it in the run list and press **Y**.
The [reference](#share-a-collie-reference) identifies that exact run on its
host and leaves the open run and step in place. To share a specific step,
focus it in the execution graph and press **Y**. Opening a step reference
loads its history even if newer steps have filled the first page.
In Execution history, **Y** links to the selected checkpoint. A person
icon beside a parent run opens a child waiting for a decision, even if
the child is on another page. Details lists the waiting children.

Choose **New trail** to start a workflow on the selected host. Use the
filter icon beside search to change hosts or narrow the list by workflow,
status, repository or profile. **All hosts** searches connected workflow
hosts together. When several can start a workflow, pick a destination
before entering the details. In search, press Down to browse the results,
Enter to open a run or Escape to clear the query. **Clear filters** keeps
your search text. If a host reconnects with a different history, choose
**Search this history** and select the run again.

In **New trail**, open **Library** to manage profiles and programs. Back
returns to your draft. Use the search box in longer lists to find a
profile by name. Check the destination and plan before approving a run.

Read the execution map from left to right. Paths split for workers in the
same batch and come back together at the next group. Select a stage above
the map to jump to it. Use the arrows at the ends of the stage bar to
browse without changing the selected step. Use the panel icons in the
toolbar to hide Runs or Details, or drag the Details divider to make more room.
At tablet widths, choose **Runs** or **Details** to show that pane beside
the execution, or **Execution** to give the map the full width. The list
icon switches to a linear view. Narrow panes use the list.

With the map focused, use Left and Right to move between groups and Up
and Down to explore a group. Press Enter to inspect the selected step.
Open evidence on a completed check or reviewer to see the result. Use
**Raw** to inspect and copy the evidence the host returned. A partial
result is marked so you know when the copy is incomplete.
Selecting a step or scrolling away pauses following. Use the down arrow
with a bar below it to return to the latest step. For long histories,
use the page arrows to browse earlier or later steps. A host without
execution history shows a snapshot with the steps it recorded.

In a tracked Claude Code or Codex conversation, type one of these commands
in Collie Chat and press Send. Collie handles the command locally. Leave
attachments out of the command. The four launch commands open editable
forms so you can check the repository, profile, scope and limits before
approving.

| Try this in Chat | What to check |
| --- | --- |
| `/trails` | Waiting decisions, running work and recent runs on the task host |
| `/collie-workflows` | Run, Library, History and pending plans |
| `/trail-review owner/repo#42 --depth full --focus "Upgrade path"` | Pinned revisions, changed lines, reviewer routes and draft policy |
| `/trail-feature "Keep the selected row after refresh" --gated --acceptance "The selected row stays visible"` | Base, checks and proposed slices before building |
| `/trail-epic DEV-10 --dry-run` | Jira graph, proposed wave, blockers and deferred stories |
| `/trail-research "Which offline map strategies suit a phone with limited storage?" --seconds 1200 --mode up_to --web` | Question, time and call limits, provider routes, Lead and public search access |

Use `/trails help` to copy an example for the selected tab. The
[first trial guide](docs/flock-port-plan.md#first-trial) covers profiles,
approval and how to compare the native commands with your usual runs.

Configure a default profile in **Library** before live use. Each Collie
server keeps its own profiles, so a work host and a personal host never
share them. Use `--profile NAME` only to choose another profile on that host. For a trial,
choose a small repository you trust and use a disposable remote. A review
sends PR evidence to the selected providers. Feature and Epic can share
repository files, story details and verification output with those
providers. Check the execution profile and provider limits for each
environment.

**Research** runs a time-bounded investigation. A Lead chooses questions
based on earlier findings. Workers investigate them, an independent
critic challenges the evidence and the Lead summarizes the result.
Inspect the steps and report for sources, objections and missing evidence.
Research ends at the report. You decide whether to implement anything.

Supply a self-contained question. Use `--context "…"` for relevant
details you can share with all selected providers. Workers have no direct
access to your checkout or conversation. Web access is off by default.
Use `--web` only when the material is suitable for public search.
The default `--lead fresh` reads the saved record each round. Experimental
`--lead resumed` can reuse the Lead's conversation within one run and
may leave it in the provider's session history.

Choose a profile with at least four calls and 30 seconds. Set `--seconds`
within its time limit. The default `--mode up_to` allows an early finish.
Use `--mode for` to keep exploring within the budget, or `--mode by`
with `--deadline` in Unix seconds to target a delivery time. In the form
you can enter a duration like `20m` or `90s` and a date and time with a UTC
offset. Leave at least 30 seconds before the deadline. Limited calls,
queueing and provider failures can reduce coverage. To build on a finished
or interrupted investigation, use `--continue-from RUN_ID` from the same
task with matching question, context and web access. This starts a new
approval with the earlier evidence. Local continuations also require the
same pinned commit and scope by default. To review a new HEAD, choose
the revision refresh in the finished report. Check both commits and the
new file list before approval. Prior notes become historical leads and
the new run must gather its own evidence.

In the Research form you can select committed files or directories from
a Git repository. Select up to 16 paths containing at most 128 eligible
source or documentation files, 256 KiB each and 6 MiB total. Inspect the
commit and file list before approving. Selected excerpts may reach
providers. Uncommitted edits stay out of the snapshot. On Linux x86-64
and arm64 hosts, optional isolated JavaScript experiments can test
calculations. They cannot run your build or access the network. Local
scope excludes web search.

During a run, check the current questions, remaining calls and latest
finding. Collie uses observed queue and worker times to reserve time for
challenge and synthesis. The report links recommendations to numbered
findings. Distinct reported origins are a clue to corroboration. Verify
sources yourself before acting. You can investigate a finding, challenge
the result, continue or prepare a Feature for review. The bookmark saves
a Markdown plan under `research-plans/` in the host state directory.
Saving again preserves any edits you made. Completed web investigations can also supply fresh
links to [morning and engineering briefs](docs/research-briefs.md).

A critic can request one decisive follow-up. Collie checks for duplicates
and reserves calls and time for the investigator, a second critique and
synthesis. A deferred or failed check stays visible as a coverage gap.
Exported plans and Feature drafts carry evidence warnings. An observed
citation means the provider saw a URL. Check the underlying claim.

**Research notebooks** follow the selected parent across continuations.
Expand the history to review recent conclusions, revisions, changes and
objections. Each child carries up to eight short prior entries under the
normal Trail retention policy. A new branch never rewrites its siblings.
Each run starts a new Lead session even if you choose to resume within it.

**Repeat daily** in a finished web report asks for separate confirmation
of up to seven more runs at 24-hour intervals. Check the displayed call
limit, recipients and context. Each run uses a fresh Lead, the original
time and call limits in up-to mode and new web evidence. Missed intervals
do not accumulate. The grant expires after eight days. Changed routes,
lost task ownership, unavailable providers or incomplete work can pause
the schedule. Stop future starts from the report. Cancel an active run
separately. Use a newly completed run for a new grant. Scheduling is
independent of opting into brief sharing.

**Review** defaults to Full from the slash command. Add `--depth quick`
for a smaller review or `--since-last-review` to inspect changes since
your last review. `--at-base SHA --at-head SHA` pins a historical
comparison. Draft preparation stays local until you explicitly confirm
creating a pending GitHub review. Check the report for skipped evidence
and open disputes. Submission stays with you.

When the audit strikes or adds findings, the reviewer concedes or
defends each one with new evidence, and the auditor rules on each
defence. Agreed outcomes are applied and labelled. Only a disagreement
neither side concedes needs your restore or strike, with both positions
shown. You can override an agreed outcome the same way. A finding that
cites a line the PR did not add goes back to its reviewer once. The
reviewer moves it to the changed line where the defect starts, or
confirms it concerns unchanged code. A draft posts the latter in the
review body under comments outside the diff. The report shows each move.
The alignment, placement and overview recheck steps ignore an answer to
anything they did not ask about, or one without the required evidence.
An item left unanswered stays open, unplaced or not rechecked instead of
failing the step. Missing evidence or a failed reviewer, critic, Full
verifier or audit makes a review incomplete. Worker caveats appear as
coverage notes, and a failed optional step is listed without changing
the result.

The behavior ledger traces removed promises against the PR merge base or
the explicit replay base. Repository rules come from the pinned target.
An unverified entry includes the next check needed. A partial overview
check lists missing claims. Revisions retain the original verdict, with
open disputes and reasons for keeping a claim shown beside the claim.
A correction that changes a supported claim keeps the original. The
verifier rechecks revised and kept claims once. A claim it still disputes
stays open with both positions.

Quick drafts require the selected text, evidence and severity to match the
independent audit. Restore the original content, exclude the edited finding
or run another review. Changing urgency, selecting comments and resolving
disputes leave the audit intact. In a comparison, page observations stay
local. The workflow compare response includes an assessment on each side
with correction counts, ledger coverage and draft blockers.

Full Review can verify and audit the critique while the walkthrough is
still running. The page check waits for both. The same phase numbers,
profile limits and worker routes apply. A comparison keeps its source
available while queued or running. Compare shows audit status, unresolved
disputes, unverified entries and draft blockers alongside usage.

Choose a Claude-only profile to exclude Codex. The misleading
`--no-codex` shortcut is rejected. Use `--no-audit` and `--no-page-check`
only to skip those checks.

To update a finished review, choose **Run actions → Regenerate report** in
Trails. Preview the providers and approve up to five calls for a new
overview, one validation retry, a check and any correction and recheck. This uses the
retained PR snapshot and any saved ledger. It preserves findings, verdict,
audit and draft delivery. Select **Report** on the original Trail to see
progress, previous versions and failed attempts. The linked job tracks usage
separately. **Open report** keeps the last successful version available
while an update runs or if it fails. A previously shared
conversation export stays as it was. Use a fresh review for a newer PR head.

**Feature** accepts a brief or `--story DEV-42`. Add `--grill` for
questions and `--gated` to approve the plan before building. Open
**Checks and constraints** to edit context files, exclusions, and the
full test suite. Use `--verify "command"` only to allow work checked
without a changed test. This disables automatic suite detection. Enter
the full suite separately to run both. Read every proposed command.
Installation and verification run on the task host with your account's
access. A worktree isolates files, and does not sandbox repository code.
Rust owns worktree creation, commits, verification and review registration.

Feature and Epic candidate checks share one verification slot per host
state directory. Waiting for it does not consume the command timeout.
Collie defaults `VITEST_MAX_WORKERS` and `NODE_TEST_CONCURRENCY` to three
unless already set. Builders and reviewers can still work concurrently.

Use suite and static commands for repeatable checks of repository content.
Collie runs the baseline and can reuse a validated pass within the same
run and review cycle when the Git tree, command and approved gate match.
Use `--verify` for checks that depend on external state or commit identity.
These checks run fresh. A possible timeout or resource failure in a suite
or static check gets one retry on the same tree. Two such failures stop
the run for inspection. Resume can recheck the saved candidate.
The check ledger records the original entry index in `reusedFrom` or
`retryOf` (zero-based). A failed, cancelled or interrupted Feature has a
**Partial report** step with recorded commits and unfinished work. For
older failures, open **Run error** to see the report from saved evidence.
This report does not grant approval or register a review.

In a live Collie Chat, send a standalone message such as `Resume DEV-1001`,
`Retry baseline for DEV-1001` or `Resume DEV-1001 and DEV-1002`. You can
dictate the message. Chat acts on Send and delivers the message to the agent.
If a story has several runs, use the exact `collie://HOST/trail/feature-ID`
link instead. Use `Resume both` when the preceding message names the two
targets you already mentioned. Questions about whether to resume, quoted
commands and additional instructions remain ordinary messages.

This works for failed or interrupted standalone Feature Trails on the Chat
host. Collie binds a single-use request to the conversation and current run
revisions for 30 seconds. Each run still uses the usual Resume checks. See
`chatResumes` in Feature inspection for the conversation, action, time and
prior revision. Plan approvals and detaching an owner still require the UI.

Builders edit a staging copy. When a completed builder call returns an
invalid handoff, the same builder gets one read-only request to correct
the response within the approved call budget. Collie checks that the
candidate tree stayed unchanged and runs the usual verification. Another
invalid response stops the run for inspection.
If Git confirms a pre-commit hook rejected
an unchanged candidate, Collie returns that candidate and the diagnostics
to the builder within the approved retry limit. It reruns verification
and the hook before accepting the repair. For standalone Features with
a pinned oxfmt configuration and a lint-staged rule using oxfmt, the preview
includes changed-file formatting using the worktree installation. An explicit
`normalizeCmds` list takes precedence, including an empty list.
If a verified commit lands with only Markdown line indentation or trailing
space changes, Collie reruns the checks on the committed tree. For other
formatting changes, Collie runs the built-in oxfmt command on copies of
the verified files. This requires the pinned root configuration and
lint-staged rule to be unchanged. The file list must match and every
edited file must be regular, non-executable and match the formatter output
byte for byte. Collie then runs fresh checks on the landed commit.
Older standalone runs with no formatter setting use the same recovery
on every eligible commit, including commits found on Resume. A successful
recheck lets the run continue automatically. Explicit opt-outs and custom commands
disable oxfmt recovery. Unexplained edits and failed checks keep the
commit pending for inspection.
Inspect failures and unverified work in the result.
Use `/trail-feature --review-only feature-ID` to reopen a run and
confirm a fresh review. Keep the worktree until review is complete.
Jira updates require explicit opt-in. Feature leaves publishing to you.

**Epic** reuses the Epic workspace. Start with a dry run, then remove
`--dry-run` and preview the launch. Check `--only DEV-11,DEV-12`,
`--skip DEV-13`, `--stack` and `--concurrency 2` before approving.
A wave groups eligible stories for approval. Each build runs as a child
Feature. Human gates, integration and refresh require separate decisions
even with `--unattended`. Check branch tips and obligations again before
confirming a delivery. Reopen an active run after a disconnect to check
the latest state before deciding whether to resume it.

**Retry story** reopens one blocked story. Resolve any active wave or
outstanding delivery first. **Retry delivery** can complete an approved
remote operation. Inspect the remote before retrying. **Stop retrying
delivery** retains the receipt and existing changes. **Resume** reconsiders
eligible work across the Epic. If Jira is unavailable, new launches wait
for a successful recheck. During shutdown queued research stops and
completed briefs can be reused when the pinned inputs still match.

Choose **Review new stories** in Run actions to preview additions from
Jira, select the stories and check blockers and remaining calls. Adding
stories keeps the same Trail and requires approvals when you resume.
Research checks up to two batches of fresh candidates per pass so path
conflicts cannot consume the entire allowance searching for a second slot.

Check the wave's provider breakdown. It includes calls already reserved
and holds room for each active child's remaining minimum stages. Extra
slices, repairs and retries can still exhaust the allowance. An unattended
wave pauses when the minimum exceeds a cap. **Defer unselected** keeps
omitted stories eligible for the next Resume. **Group approvals** waits up
to five seconds for a second opening while other Features are active.

If a wave exceeds the remaining allowance, select fewer stories or open
**Check allowance**. Confirming **Raise caps** on an unchanged profile
adds only the displayed calls to this Epic. The individual Feature limits
and provider assignments stay pinned. After raising only the saved profile's
Epic or provider limits, a paused Epic with no active children can adopt
those increases by explicit approval. Both paths preserve prior usage and
leave the run paused. Account exhaustion is separate. Recheck after reset.

The original Claude commands remain available. Managed sessions can read
the built-in
[Review](skills/trail-review/SKILL.md), [Feature](skills/trail-feature/SKILL.md),
[Epic](skills/trail-epic/SKILL.md) and [Research](skills/trail-research/SKILL.md)
instructions through `collie workflow trail-review`, `collie workflow trail-feature`,
`collie workflow trail-epic` and `collie workflow trail-research`.
No dotfile installation is required.
Terminal discovery differs by provider. Use Collie Chat for the local
shortcuts. Existing JavaScript programs retain their read-only worker API.

A tracked agent can propose a trail directly from its terminal. Collie
resolves the Rex session from `REX_BLOCK` when `REX_SESSION` is absent.
Approve the resulting proposal in Trails to start the run.

A new feature proposal replaces the previous plan for the same task,
repository and story (or matching goal without a story). A changed
repository or base invalidates an unstarted plan. If the baseline fails,
inspect the failed run. The user can open the failure in Chat and choose
**Retry baseline** on the same approved commit and checks. Do not propose
a replacement just to retry a transient failure.

When a Trail finishes, its originating session appears in **Done** or, for
unresolved work, failure or interruption, **Needs you**. The Trail icon
opens the result. Opening the session or viewing the result marks that
update read. Recovery controls and pending approvals remain until resolved.

With the decision inbox enabled, Collie also asks the originating Claude
or Codex agent to inspect the outcome and summarize it in the conversation.
The notice waits for a live, idle agent with an empty prompt. Queued notices
survive restarts. A cancelled run sends no notice. If submission is uncertain,
Collie keeps the sidebar result and avoids sending a duplicate.

### Open a review report

On a Quick or Full review with a saved HTML report, choose **Open report**
in the execution header (the document icon on small screens). The final
**Report** step also lists **overview.html** with a copy button. Press
**Y** in the viewer to copy the report link. Reports opened from Trails
stay in that workspace, with the Runs sidebar visible on wide screens.
**Back to trail** or **Escape** restores the selected step. A standalone
run needs no agent session. Agent-owned reviews still publish to the task
as well.

The link `collie://<host>/trail/<run-id>/report` follows the run’s saved
HTML as the review is edited. The separate `/step/report` link opens the
execution step. Inspecting the run with `collie inspect` returns the
HTML link under `data.run.report` while the export is retained.
When you open an older export in Trails, Collie can render the saved
review with the current layout without rerunning it or rewriting the file.
New v2 reviews use the review-flow page template. Start with the structure
figure and ranked decisions, then read the verdict and **How it's proven**.
Expand **Full findings, evidence and execution** for pinned lines, reviewer
disagreements and coverage. Older runs keep their original evidence. A missing
rating or figure cannot be recovered from the layout alone.

### Practice and custom workflows

Under **Run**, select **Practice** and
**With a bug** for an offline Quick review. The simulated reviewer and auditor check a
deliberately broken access check. Try **Repaired** or **Clean** as controls.
The dialog can close while the server continues. Reopen a recent run to
inspect its steps, pinned lines, coverage, disputed findings and local report.

For live work, open **Library** and create a named execution profile on the task host. Enter
the installed CLI provider, model and effort for each role. A model ID such as
`gpt-6.3-astra` stays fixed. `FAMILY-latest` follows the newest release:
`opus-latest`, `sonnet-latest`, `haiku-latest` or `fable-latest` for Claude
Code, and any Codex family such as `astra-latest` or `sol-latest`. Preview
shows the release it resolved, and the run keeps it until it finishes. Copy
the reviewer settings to all roles, then change individual roles as needed.
**Limits** sets call caps, concurrency and time. **Overrides** controls
fallback and per-phase changes. **Defaults** assigns a host or repository
default. Changing the profile name saves a copy.
Settings belong to one Collie server, so one default profile usually covers
a host. Add another only for different routes, such as a fallback or a
Claude-only comparison. A profile uses the host's existing CLI login, which
decides the account. Choosing it leaves the interactive session unchanged.
Set a server default or assign a repository default and its provider
allowlist. An explicit profile still has to satisfy that project's policy.
To share model choices, select a parent profile and choose **Inherit** on
each role that should follow it. Each child keeps its own provider rules
and limits. Preview shows the planned split by provider. A delta review
requires a prior head in the current history and pins it before launch.

In **Run**, select **Pull request** and enter `owner/repo#42` with GitHub CLI access on that host. Review the
resolved routes and limits before starting. With checked overview and
draft controls enabled, standard Quick reserves up to 10 calls and Full
reserves up to 16, including conditional alignment, placement, correction
and recheck. New profiles use the host's standard Full estimate. Existing
profiles keep their saved limits. The lightweight
Quick program uses two calls. The lightweight Full program
uses eleven, including five parallel review lenses, a behavior ledger,
critique, verification, audit and a checked explanation. Limits cap total calls, calls by provider,
parallelism and time. Expand a step for reported input and output tokens. They do not guarantee a spending or token budget.
Quick and Full share one evidence snapshot across reviewers. Collie
reserves a third of the smallest routed prompt allowance for instructions
and earlier results. For Codex, when preview resolves a model catalog
with context sizes, the estimate uses three bytes per token and reserves
a quarter of the window for provider overhead and output, up to a 768 KiB
prompt. Claude Opus, Sonnet and Fable aliases use a 448 KiB host allowance.
Other routes default to 384 KiB. These estimates cannot guarantee token fit.
Larger snapshots can increase provider usage across multiple calls.

For native reviews Collie tries to recover omitted text patches from
the pinned Git objects. A newly added Drizzle snapshot can be reviewed
against its linked predecessor using every changed JSON field. File
coverage identifies these comparisons. They provide no inline anchors.
Collie budgets the previous files needed for removal checks before
supplementary current files. Missing required files and unreviewable
patches still make the review incomplete.

An extra, empty or duplicate defense of an overview claim cannot discard
other corrections. The report notes ignored replies. Only a unique reason
can defend an unchanged disputed claim, and the verifier still rechecks
revisions and defenses.

Removal candidates share the evidence budget. Collie records omitted
context and candidate truncation as coverage gaps and rejects a patch
that cannot fit. Structured results allow 64 KiB for ordinary steps,
128 KiB for ledger, walkthrough and page checks, and 192 KiB for corrections.
The provider exchange is bounded at 1 MiB. Inspect a run with
`collie workflow inspect '{"id":"RUN_ID"}'`. The snapshot records
`evidence_bytes`, `evidence_limit`, `candidate_count` and `candidate_total`.
Each new worker call records `bytes` with prompt, exchange and result
sizes and limits alongside provider token `usage` when available.

The providers receive PR evidence including comments and rules. Reports
remain on the host. Custom programs cannot create or submit GitHub reviews.

For assistant-driven work, use the embedded instructions and command API.

```sh
collie workflow skill
collie workflow list
collie workflow preview '{"program":"quick","target":"fixture"}'
```

Custom programs use JavaScript function bodies with a bounded Rust host
API. Saving or previewing checks syntax without running the program.
Return a JSON value directly. Use `ctx.parallel` to run independent jobs.
A Promise or a missing return fails the run.
See [the workflow skill](skills/workflow/SKILL.md) and the
[branching example](workflows/investigate.js). Select **Text** and a saved program to
supply text without a GitHub request. The CLI target for this is `input`.
**New program** lets you preview a draft once without naming it. A live
profile is required even if you opened the editor from practice. Save the
source from an inspected run to reuse it. **Revision history** loads the
current version or one of eight previous versions into the editor. Saving
creates another version. Deleting the program removes its history.
Generated programs require a supported Linux server with seccomp and
close_range. No Node installation, global plugin or dotfile changes are
required. Codex uses Collie's hook guidance and command entry. Claude
Code also gets a launch-scoped plugin when available.

In a managed Claude Code or Codex conversation, ask for a read-only
investigation with independent questions and a synthesis. The embedded
skill tells the agent how to collect bounded input, adapt the **Perspectives**
or **Investigate** template and submit a draft. Open **Review trail plan**
above the Chat composer or select the trail icon beside the agent in the sidebar.
Check the code, providers, evidence and limits, then start the run
or dismiss it. Select another execution profile to see its routes before
approval. The program, evidence and 15-minute approval deadline stay
fixed. Once started, a proposal links to its run until that run expires. The task opens the
live inspector and the terminal icon returns to the task. Completion
notices open the result. The client can catch up after a brief disconnect
from the same server. After restarting the client, check History.

**History** finds retained runs by PR, program, profile, ID or
commit. Filter by state and open **Profile usage** to see recorded calls
and tokens over the last 30 days. Missing usage is counted separately.
**Check account limits** reads Collie's provider meters. Quota fallback is
off by default. Choose a second profile to use its routes when an
account-wide meter observed within five minutes shows 100% usage.
A model-specific meter or monthly spend limit cannot trigger a switch. The original preset's provider rules,
project restrictions and call limits still apply. A route change needs
a fresh preview. A worker failure never triggers a second provider call.
Phase overrides apply to a role in a numbered batch and can change model
and effort. Fallback uses the alternate route's model and effort.

For a second opinion, open a finished built-in review and select another
profile under **Preview another review on this evidence**. Check which
providers will receive the saved evidence. Starting a comparison incurs
new calls. **Compare results** groups findings by file and changed line,
including disputed items, audit decisions, coverage gaps, time and token
counts. Review the text before deciding whether two findings agree.
Rerunning a comparison uses the original evidence. If a saved program
has changed, the result offers the recorded source as a one-off run
alongside the latest library version when it is still available.
Freshness is checked separately. Runs predating retained snapshots need
a new baseline.

For a first comparison with an existing review process, use a PR with
known outcomes and record the commit, scope and focus before looking at
the results. Start with an explicitly selected profile and leave fallback
off. Check the preview against the provider access and call budget for
that host. Compare findings by the issue they describe, then check each
claim against the pinned lines. Record false positives, missed issues,
contested items and coverage gaps separately. Two findings on one line
can describe different problems. A changed PR or incomplete review calls
for a fresh baseline before comparing quality.

The server stores profiles, source, bounded evidence and results in
`workflows.sqlite3` beside its attention database. Treat that directory
as private. Read-only program history expires after 30 days on subsequent
admission. Unresolved draft deliveries remain available for reconciliation.
Feature and Epic keep their checkpoints, reviews, usage and worktrees
across restarts. Back up server state and local Git worktrees together.
A new preview expires after 15 minutes for Feature and Epic. An approved
run waiting for a decision survives that deadline.
Creating `workflows.disabled` in the server state directory blocks new
previews and starts. Inspect and cancel existing runs before downgrading.
On a managed stop Collie closes admission and gives running Trails up to
seven seconds to checkpoint. Short checks can finish. After four seconds
a supervised Feature check can stop and release its worktree.
On startup, standalone Features revalidate their owner, profile, approved
checks, branch, commit and checkout. A safe baseline or staged verification
can run again. A saved builder candidate does not need a second builder call.
Clean checkpoints between stages can also continue. Waiting approvals stay
pending. Changes to the checkout, an uncertain commit or delivery, an active
provider call, and interrupted Epic or script execution require inspection.
In **Needs you**, an amber Trail icon opens an interruption and a red icon
opens a failure. Chat shows the latest issue until the run resumes or a
newer run takes its place. Inspect the saved state before selecting **Resume**.
