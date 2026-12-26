# What Collie can borrow from Moshi

Comparison from 24 December 2026, before native Chat. See [Chat in Command](../README.md#chat-with-a-running-agent) for the implementation. The feature I’d most want to keep is the ability to read a long answer, point to one sentence and reply without navigating a terminal grid.

## Before uninstalling

Silence Moshi’s phone notifications. In Collie, check Settings → Notifications for each server. With the phone locked on cellular, have a disposable task on each host finish and another ask a harmless question. Verify that each alert opens the right task and that you can answer. Don’t assume one host’s success covers the others.

Check whether you need a plain SSH shell when Rex is down. If Moshi is the only way in from your phone, keep an independent recovery route. Check for any scripts that depend on Moshi for approvals.

Removing the phone app can leave services and provider hooks on the host. Keep host cleanup separate, including any pairing, hooks, shared settings and the inline visual skill.

## What I’d build first

### 1. Read the full reply and quote it

Open a completed task from its notification. Show the prompt and the full final answer, wrapped to the cover screen. Select a sentence, tap Quote, write a correction and review it in the existing draft. Let code and wide tables scroll independently. Preserve the terminal’s size, scroll position and draft. This solves a different problem from Catch up, which summarizes where things stand.

[Chat view](https://getmoshi.app/docs/chat-view) · [Chat view codex](https://getmoshi.app/docs/chat-view-codex) · [Chat view claude code](https://getmoshi.app/docs/chat-view-claude-code)

Where to stop - Start with one completed turn. Collie currently saves an opening excerpt for Last reply. Fetch the matching final answer on demand using the host, conversation and turn identity. If the source is ambiguous, show the excerpt and offer Terminal. Keep raw tool output out of the mobile feed. Add earlier prompts and a jump list only if people still hunt through scrollback.

### 2. Ask another agent for a second opinion

From a Codex task, choose a new or existing Claude task on the same server. Prepare a draft with the session reference, the specific question and any selected patch or report. Show the destination and preserve its unsent text. The reviewer can inspect the source without taking over its checkout. This removes the copy, switch, paste and explain sequence using capabilities Collie already has.

[Sidebar](https://getmoshi.app/docs/sidebar)

### 3. Share a screenshot straight into a draft

From Android Photos, Files or a browser, share an image, file, selection or URL to Collie. Pick the server and task, then compose one message with removable attachments. Upload only after confirming the destination. A failed transfer must leave the text editable and never submit a partial prompt. This adapts Moshi’s combined attachment and prompt flow to Android’s share sheet.

[Files](https://getmoshi.app/docs/files) · [Image paste](https://getmoshi.app/docs/image-paste)

### 4. Quiet one busy task

Offer “Mute completions for an hour” on a task or its notification. Keep Done and notification history accurate. Deliver approvals, questions and failures immediately. Scope this preference to the device, host and conversation. A task wait changes the state of work and a PR snooze changes Review, so neither is a good substitute.

[Notifications](https://getmoshi.app/docs/notifications) · [Agents usages](https://getmoshi.app/docs/agents-usages)

## Worth trying if the need comes up

### Point at the broken UI

Moshi can attach a URL, element selector and note from a live preview. Collie already forwards localhost over SSH and can comment on reports and diffs. Start with a screenshot, a marked region and the preview path in the originating draft. Keep the system browser for live apps. Consider DOM inspection only if a screenshot regularly leaves the target ambiguous.

[Browser preview](https://getmoshi.app/docs/browser-preview) · [Mata](https://getmoshi.app/docs/mata)

### Keep visuals beside the answer

Surface an attached report or figure directly under the relevant reply. Reuse Collie’s sandboxed widgets, comments and offline copies. Preserve explicit publishing and avoid auto-running arbitrary HTML found in terminal output.

[Inline visuals](https://getmoshi.app/docs/inline-visuals)

### Save a result to the phone

A linked log or screenshot already opens. Add Save as and Share to an approved version, then a read-only list of nearby task files if needed. A PDF or video can go to an Android viewer after size confirmation. Avoid remote rename, recursive download and delete until there is an actual file-management need.

[Files](https://getmoshi.app/docs/files) · [Diff viewer](https://getmoshi.app/docs/diff-viewer)

### Follow a build without an agent

The installed Moshi CLI can start, update and finish a job, notify from scripts and block for an answer. For a long Android build, keep one row with the current step, elapsed time and result link. Coalesce progress, alert once on completion and mark stale jobs honestly. Collie already handles tracked decisions, waits and PRs. Add generic jobs only for unattended scripts outside those flows.

[Notifications](https://getmoshi.app/docs/notifications) · [Moshi cli](https://getmoshi.app/docs/moshi-cli)

### A quick health check

Moshi shows host load, disk, memory, top programs and remaining model context. Start with a manual check in Server details for disk pressure, Rex, Collie Server, hook freshness and push status. Show context remaining only when the provider gives a reliable reading. Account limits and monthly spend answer different questions.

[Agents usages](https://getmoshi.app/docs/agents-usages) · [Troubleshooting](https://getmoshi.app/docs/troubleshooting)

### A glanceable board for the unfolded phone

Moshi can keep a multi-column inbox awake. Try a temporary expanded Sessions view with Needs you, Working and Done visible together. Preserve the selected task when folding. Only pursue this if the phone spends time propped up next to the keyboard.

[Agents usages](https://getmoshi.app/docs/agents-usages) · [Live activity](https://getmoshi.app/docs/live-activity)

## Where Collie already covers the job

### Agent triage and alerts

Sessions, Finder, Activity, decisions, searchable notifications, pins, waits and Archive cover the daily loop across hosts. Android completion replies already create a draft for review. Keep that confirmation and validate stale requests in the app. I would skip blind lock-screen approval and a second inbox.

[Agents usages](https://getmoshi.app/docs/agents-usages) · [Notifications](https://getmoshi.app/docs/notifications)

### Code review and continuity

Moshi offers working changes, file staging, commits, branches and file browsing. Collie already ties patches to questions, PR feedback, a companion agent, pinned comparisons and reports. Keep the current Review workflow. A whole-tree browser at a historical commit is a narrower gap.

[Diff viewer](https://getmoshi.app/docs/diff-viewer) · [Sidebar](https://getmoshi.app/docs/sidebar)

### Usage and project tracking

Collie already combines account limits across hosts, tracks usage history and links tasks to PRs, Today, dependencies and Epic. Moshi’s API-equivalent cost estimate and widgets are optional conveniences. A subscription user could easily mistake a list-price estimate for spend.

[Agents usages](https://getmoshi.app/docs/agents-usages)

### Terminal ergonomics

Keep per-terminal drafts, acknowledged sends, expanded editing, reorderable Keys, touch selection, pinch, flick, Find, shared sizing and fold continuity. The useful extra is a named text shortcut that inserts an editable draft. Custom strokes, volume bindings, a floating D-pad, macro chains, font imports and extensive gesture remapping would add conflicts and settings.

[Keyboard](https://getmoshi.app/docs/keyboard) · [Gestures](https://getmoshi.app/docs/gestures) · [Runes](https://getmoshi.app/docs/runes) · [Scrolling](https://getmoshi.app/docs/scrolling) · [Clipboard](https://getmoshi.app/docs/clipboard) · [Cjk input](https://getmoshi.app/docs/cjk-input) · [Personalization](https://getmoshi.app/docs/personalization)

### Connectivity and recovery

Rex holds running work while Collie reconnects over SSH. This covers persistence, though Mosh has different roaming behavior. Compare actual time to usable input after Wi-Fi loss before adding another transport. Keep NetBird, verified host keys, setup codes, offline reading and data controls. Plain SSH, ProxyJump and SFTP remain meaningful for non-Rex hosts.

[Rex](https://getmoshi.app/docs/rex) · [Connections](https://getmoshi.app/docs/connections) · [Terminal sessions](https://getmoshi.app/docs/terminal-sessions) · [Networks](https://getmoshi.app/docs/networks) · [Osewa](https://getmoshi.app/docs/osewa) · [Tailcat](https://getmoshi.app/docs/tailcat)

## What I’d leave out

### A permanent agent in charge

Moshi’s Chief can coordinate other agents and shells across hosts, watch work and schedule reminders. Collie has explicit dependencies, handoffs and waits. Start with the second-opinion draft above. A standing coordinator needs delegated permissions, audit history and defenses against duplicate work.

[Chief of staff](https://getmoshi.app/docs/chief-of-staff) · [Chief multi host](https://getmoshi.app/docs/chief-multi-host)

### Expanding the platform

Skip more multiplexers, provider-specific transcript parsers beyond Claude and Codex, hosted tunnels, a web client, OS-wide automation, watch and car surfaces, phone-as-Mac-microphone and simulator streaming. Reconsider when a specific host, provider or device becomes part of the routine. Moshi itself documents different features for Rex and tmux.

[Multiplexer](https://getmoshi.app/docs/multiplexer) · [Rex](https://getmoshi.app/docs/rex) · [Hooks](https://getmoshi.app/docs/hooks) · [Install desktop](https://getmoshi.app/docs/install-desktop) · [Apple watch](https://getmoshi.app/docs/apple-watch) · [Carplay](https://getmoshi.app/docs/carplay) · [Siri shortcuts](https://getmoshi.app/docs/siri-shortcuts)

### Security and sync

Collie has device credentials in Android Keystore, host fingerprint checks and encrypted push options. An optional biometric app lock and hiding sensitive recent-app previews could help on a shared phone. Check notification privacy separately. I would avoid syncing SSH identities or adding a cloud account just to share preferences.

[Security sync](https://getmoshi.app/docs/security-sync) · [E2ee](https://getmoshi.app/docs/e2ee) · [Licensing](https://getmoshi.app/docs/licensing)

## Evidence and limits

Compared the [Android listing](https://play.google.com/store/apps/details?id=app.getmoshi.android), the 65 topic pages in the [Moshi documentation](https://getmoshi.app/docs) sitemap and installed moshi-hook 0.4.89 command help against Collie at 8aa35a8 and the local working tree. Moshi documents several platforms together. The Android listing confirms voice input, diffs, forwarding, alerts and multi-step keys. Treat the wider catalog as design references where Android support is unclear. No physical phone test or private Moshi source review was performed.

Collie evidence includes README sections on Catch up, previews, session references and Review, android/README.md, android/PUSH.md, VERIFICATION.md, CollieActivity.kt, CollieNotificationDelivery.kt, server/src/terminal/hooks/completion.rs and server/src/terminal.rs. The Android parity checklist understates current remote file support. The newer README and Android offline cache documentation describe approved previews.

The key test for the first proposal is whether you can read and quote a long completed answer on the folded phone, with another client controlling the terminal size, without resizing the grid, losing a draft or sending to the wrong turn.

## Follow-up

The first priority expanded to a full native Chat view for Claude Code and Codex. Keep the other candidates here for later discussion.

### Chat tool presentation

Use the recorded operation and call ID to group reads, searches and
commands. Keep edits and reported failures separate. Show a neutral count
for opaque calls and retain the original input and result on expansion.
This completes the tool presentation recommendation.

Live response streaming is deferred. Exclude shell or JavaScript
interpretation, inferred task outcomes and terminal scraping from the
roadmap. Keep dictation outside Collie.
