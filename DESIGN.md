# Collie design system

Collie is a keyboard-first workspace for following agents and doing the work around them. The active terminal, patch, report, or story should get the most space and attention. Keep the chrome still when a connection recovers, a feed refreshes, or an agent changes state.

## Visual hierarchy

- **Workspace**. Canvas separates panes. Panel holds content. Chrome groups navigation and field distinguishes editable text. Use the quieter pane edge for workspace frames and reserve the stronger border for controls and internal dividers.
- **Type**. Use Inter for interface text and the existing monospace face for code, shortcuts, timestamps and identifiers. Use the heading's size and weight to lead. Compact labels and metadata must remain readable on selected and hovered rows.
- **Selection**. Show the current destination with the selected fill and a short accent edge or underline. A selected tab's underline is a short rounded bar centred under its label. Preserve selection while focus is in a nearby terminal, dialog, or pane.
- **Counts**. A count that belongs to a control, such as the items waiting behind a tab or the unread updates behind a button, sits in the shared count badge: a quiet rounded pill beside the label, the same on every control. Counts in section headings stay plain text. Name what the count means in the control's accessible name.
- **Search results**. Give hover its own lighter-weight fill. Keep the active keyboard result visible when the pointer passes over another row.
- **Focus**. Outline the exact keyboard target. A pane may show a softer outline when focus enters it. Focus and selection must be independently visible, including under hover and at 125% scale.
- **State**. Color and a word or glyph tell the same story. Reserve urgency colors for requests or failures that need attention. A connected service, an idle pane, and a successfully completed item should each read without a bright fill.
- **Consistency**. A design change to a shared treatment, such as a header, an action style or spacing, applies to every surface that uses it. Make it in the shared control in `ui::controls` and move the other surfaces onto it in the same change, or record why a surface keeps its own treatment.
- **Density**. Keep repeated actions compact. At 125% interface scale, check workspaces at 1040×640 and short dialogs at 510×430. Wrap when it preserves a meaningful label or a safe action. Collapse optional detail consistently.

Use 4–6 logical points between adjacent controls, 8–12 for panel insets and related content, and 14–16 for dialog padding. A quiet toolbar control is normally 24–28 points high. A form's main action is 30 points high. Use rounded 4–6 point control corners and 8-point search dialogs. Keep footer metadata at 11–12 points and main content at 13–14 unless the surface has its own reading scale. Treat these as starting dimensions and check fitted layouts around long titles, selected rows, and failure copy.

**Inset controls.** Use `ui::controls::toolbar_button` for actions that fill a row and `toolbar_surface` for custom toolbar paint. Leave 4–6 logical points of visible space above and below controls inside a bounded header, toolbar, composer or footer. Keep fills, outlines, underlines and the entire segmented well clear of the surrounding dividers in every state, including hover, press and selection. Allow another 2 points inside the well around the moving selection. Check the open overflow menu and selected tabs on narrow screens. Preserve 44-point touch targets by spacing the row or insetting the paint within the hit area. Structural dividers and full-row list highlights can span their containers.

A Rune proof at `9d893ab` compared Inter and Geist with the same sizes, weights, palette, and monospace slot. The Finder prompt occupied less width in Geist at 125% scale. The long Today title wrapped on the same word, and both typefaces fit the report-linked Review header. Keep Inter for the live interface while evaluating the specimens.

## Interaction cost

Make the first tap do the obvious, reversible action. When someone opens
a document, show its contents. Skip intermediate screens that only repeat
the selection or ask someone to confirm an intent they already expressed.
Keep the primary action and frequent alternatives within reach. Tuck rare
actions into an existing menu or context gesture. Review both the taps to
finish a task and the number of competing targets on each screen. Keep
deliberate choices for destinations, permissions and irreversible actions.

## Common actions and status

Use icons by default for familiar actions and recurring status in toolbars,
headers, composers and message rows. A person scanning the screen should
recognize these controls without reading a repeated label. Use the shared
`ui::controls::icon_button` and `ActionIcon` for actions. Give every icon
an accessible name, hover help and the same full hit target as a text button.
Keep controls in stable locations. Keep words in menus, for decisions and
for unfamiliar actions where a symbol would leave the outcome unclear.

Use the shared activity ring for work in progress and a filled rounded
square for Stop. Show one activity indicator per task on a surface. Respect
reduced motion and keep the static shape recognizable without color.
Keep elapsed time and tool details available on demand. Reserve extra rows
for information that needs attention.

During UI review, check each persistent label against these rules. Inspect
idle, active, disabled and reduced-motion states at narrow and wide sizes.
Check the accessible name and help, and look for duplicate indicators.

## Command headers and action icons

Use `ui::command_header` for folded terminal, report, file and web views.
Keep Sessions and Details at the edges of one 44-point row. The identity
uses an 18-point title line and a 15-point metadata line. Keep the server
beside the metadata. Reserve the same positions for the document/terminal
switch and the actions menu across a transition. Keep the request count
attached to Details. A panel switch should never move the opposite edge.

Use `ui::controls::more_button` for overflow menus. Keep the accessible
name specific to the menu. Use vector shapes for icons so font fallback
cannot change their size or baseline. Center a 16-point canvas in each
44-point header target. The composer’s image and keyboard share a 20-point
canvas, the same 16-by-16-point rounded outline and a 1.5-point stroke.
Inset 34-point rounded squares in 44-point composer targets. Tint secondary
actions lightly and use solid accent fill for the primary action. Keep Attach
fixed beside it. In Chat, replace Send with Stop only while working with
an empty draft. Preserve pending uploads, retries, IME text and handoffs.
Keep Return independent of Stop. Use the existing draft handle as a context
meter when both counts are known, keeping the whole row draggable.
Keep 6 points between a stacked terminal key strip and the text field.
Reserve this space when choosing the key layout so Send remains reachable. Compare the ink side by side, including at 125%
scale. A matching touch target alone does not ensure matching visual weight.

Run the folded terminal proof with and without a report, a short and a long
title, a server name, and pending requests. Compare action positions across
the two destinations. Check that both composer icons remain centered as
the keyboard opens, the sheet expands and the device unfolds.

## Interaction and motion

Use `ui::controls` for segmented choices, pane tabs, search controls, list selection, dialog surfaces, switches and status messages. The caller owns the destination, action, key and focus policy. Use `ui::type_scale` for shared labels, section headings, reading text and metadata. Keep specialized terminal, code and document scales independent.

Use the compact `Feedback::text` treatment where a footer must stay one line. Use `Feedback::row` in a list or form and `Feedback::panel` when the entire pane has no content. Keep delayed or unavailable data distinct from a successful empty result. Include the action that can resolve a failure when one is available. Give the entire message a single accessible name.

Use short transitions to show where a selection moved or how a surface
opened. Start on input and let another tap reverse or redirect the motion
from its current position. Keep actions, keyboard focus and accessibility
state immediate. Put the transition in the shared control so every screen
gets the same behavior.

Keep timings in `ui::motion`. Hover settles in 80 ms and clears in 100 ms. Press tint appears immediately and releases over 120 ms. Filled buttons compress slightly on press. List rows hold their position. Dialog backdrops fade while the panel and focus target land immediately. Workspace content enters from 72% opacity over 120 ms. Old content leaves immediately to avoid overlapping text.

Slide a sidebar or drawer as one surface. Follow the finger during a drag,
then settle open in 220 ms or close in 180 ms. Use the same 220 ms ease-out
for the text composer as it expands, collapses or makes room for Keys.
Keep the editor mounted so the draft, caret and focus survive the transition.
Clip outgoing controls inside their own area.

Reserve movement for deliberate interactions. Refresh, scrolling, keyboard insets and terminal reflow must keep their exact geometry. Reduce Motion lands selections, panels and the composer immediately, skips the workspace entrance, holds activity marks still and disables press scaling. The component proof checks the destination’s opacity, input geometry and keyboard focus with Reduce Motion enabled and disabled.

### Verify transitions in motion

Exercise the real input and poll loop when checking animation. The same frame
can include a focus update, an asynchronous refresh and a user tap. Keep
refreshes immediate. A deliberate drawer entrance still needs to run during
that update. Leave edge peeks under the finger until release.

When Keys opens on either phone display, anchor the editor and Send to the
bottom of the dock. Clip the key row to its own slot on the way out. Check
an interrupted tap, a tall keyboard, a multiline draft and a reduced-motion
pass. The [Android parity matrix](android/PARITY.md) lists the motion proofs.
Running the gallery with `--screens` checks the full trajectories and also
saves intermediate frames for visual comparison.

Keep the dimmer mounted at the same depth when replacing a dialog, such as
switching between Tasks and Commands. Only the dimmer fades. The fields and
focus targets must be ready on the first frame. Let short status messages
fade over 120 ms and clear over 100 ms. Wrap them inside the active pane.
Check the first and last frame with Reduce Motion on.

Use one editor at a time for touch terminal search. Keep the draft tied to
its terminal while search occupies its slot. The desktop uses the existing
footer so opening Find preserves the terminal grid. Provide the full match
position to assistive technology even when the visible counter is compact.

## Actions

Use shared type styles for workspace titles, controls, search fields and metadata. Keep terminal cell metrics independent. The full label and track of a preference switch act as one target. Expose its checked state and keep the label still as the thumb moves.

Use the same pane tabs for Today, Review and Epic. Moving focus among tabs
keeps the current pane selected until activation. Preserve the selection in
the Today drawer. Keep controls at least 44 points high for touch even when
unfolding makes room for several panes.

| Kind | Treatment | Examples |
| --- | --- | --- |
| Main action | Filled, one per pane or dialog when needed | Start review, save a draft, confirm Park |
| Secondary action | Shared icon with an accessible label and help for common actions | Copy, refresh, back, open tools |
| Selection or disclosure | Persistent selected state or visible disclosure glyph | Workspace tab, scope, expand history |
| Destructive action | Quiet until a clear confirmation, then an explicit danger treatment | Close a terminal, delete drafts |
| Feedback | Small, nearby text. Offer Undo when supported | Draft saved, action failed, queue item snoozed |

In form footers, use `ui::controls::secondary_button` for actions beside a filled
submit button. Its outline keeps actions distinct from surrounding text before
hover. Keep the primary action filled. In dialog headers, pair navigation
chevrons with a position counter in the control text style.

Leave visible space above and below buttons in a section. In a single-row
dialog footer, use `ui::controls::action_row_height` to reserve 10 points on
each side vertically, or 6 in short layouts. Align the outer buttons with
the content insets. Keep touch targets at least 44 points high and let the
body scroll when space is tight.

Give adjacent selector groups the same label treatment. When icons and
option names make both groups clear, omit both visible headings and keep
an accessible name on each group. Use the shared provider icons in
New Agent and review launches. Keep Claude orange and Codex green on
both selected and unselected choices. Use the segment fill and underline
to indicate selection.

For a short list of mutually exclusive choices in a form, use
`ui::controls::segmented_group` and `segment`. Put the choices on one
field background. Give every choice in a group the same stable group ID,
unique within the window. Slide one selected fill and its centered underline
together over 120 ms with ease-out. Fit the fill to the new choice while the
underline stays 16 points wide. Keep labels, badges and hit targets still.
Keep the underline centered on the fill at a constant distance from its bottom
edge. Keep the row stationary when a choice changes content below it. The first
tap and taps during a refresh use the same slide as subsequent taps.
Show the initial selection immediately. The moving selection provides tap
feedback. Keep segment backgrounds clear on hover and press so the destination
doesn’t flash before the slide. Preserve the keyboard focus ring.
Keep identity colors and icons visible in either state. Wrap whole choices
when space is tight. Show a fixed value as plain content. Use a picker
when the list can grow beyond a few options.

Use the same treatment for mutually exclusive filters, including Finder,
Notifications and the Today inbox. Keep independent toggles such as History
outside the group. Tabs that navigate between panes keep their tab semantics
and keyboard behavior. When a badge would crowd a filter on a narrow screen,
keep the label and the full count in its accessible name. Reuse the host's
device icon and name color in both launch choices and usage tabs.

Above a tall keyboard, reclaim outer dialog space before reducing the space
around actions. At 125% on a hinge, verify that the focused field and every
footer action each have at least 44 visible points of height. For touch Find
in a report or patch, use Done to end editing. Desktop Find uses Close.

**Dropdowns inside dialogs.** Use `ui::dialog_dropdown` for the Chat model
and Settings theme menus on desktop and mobile. Anchor the list 4 points
from its field, above the dialog content. Keep the dialog, field and footer
fixed when the menu opens. Allow the list to extend beyond the card, flip
above the field when needed and scroll within the safe pane. Use an opaque
`FIELD` fill, a 1-point contrasting outline and a soft shadow so the menu
edge stays visible over both the card and the dimmed page. Highlight the
selection with a check and a filled row. Keep touch rows at least 44 points
tall. Escape, Back or an outside tap dismisses the list first and restores
focus to the field.

In Chat, match the model menu width to the field. Show versioned names and
the model behind Default when reported. Keep effort segmented in the same
dialog. Opening the list may cover effort and Apply. Dismissing it leaves
both controls in place.

Keep Return and Escape predictable. The shared chrome, primary, and danger buttons activate with Return when focused. Escape closes the smallest open layer and restores its launcher where appropriate. Use a clear safe action as initial focus before destructive confirmation. Preserve keyboard access, tooltips, and exact source or terminal identity when moving actions into a menu.

When arrow keys browse results while a search field keeps focus, expose the highlighted result and its list to assistive technology. Clear the active result when the query has no matches.

Shortcuts and Settings share a dialog. Give each its own view and keep the shortcut query when switching. Settings groups size and theme above panel hints, the optional terminal prefix, and the local journal. The Theme menu shows the saved choice and previews the built-in palettes. Arrow keys browse, Return applies, and Escape closes one layer at a time. Choosing a theme or closing the menu returns focus to Theme and preserves the shortcut search.

Settings separates connections from software. Servers manages connections.
Updates shows the device and host versions, with one aligned status column
for Collie and Rex. Use the shared segmented control for the release channel.
Keep recovery in the host overflow menu unless the service needs attention.

Use the same 44-point Settings targets on phones and wide touch layouts. Keep the explanation of a switch stable so changing it leaves neighboring controls in place. Keep the Shortcuts action in the header above the keyboard. Keep Close visible and let the settings scroll if they need more room.

Use the same quiet ellipsis for terminal, sidebar and inspector menus. Preserve the name and help of each control for keyboard and pointer discovery.

### Dialog headers and placement

Build every dialog header with `ui::controls::dialog_header`, or `header_row` and `header_title` when it leads with Back. A roomy header has 16 points from the dialog edge to the title and to the icon ink, and a 44-point row on desktop. Use the compact header when the dialog is narrow or short, such as above an on-screen keyboard. Draw secondary header actions as icons: `controls::close_button` for Close, and `controls::icon_button` for Refresh, Back and similar actions. Each icon is a 16-point vector in a square target, and the words go in its accessible name and help. A search bar takes the same Close. Keep words for decisions, such as Cancel beside a form's main action, and for actions without a familiar icon.

Center reading and form dialogs, such as Agent usage, Catch up and the decision inbox, in the usable display area, and size them to their content up to the window height.

Agent usage widens to 1120 points to set Codex and Claude side by side. Each section starts level with its counterpart in the other card, and a card with less in a section leaves the space after it, so a warning on one side shifts both. Leave out what a plan lacks, such as a rolling window or an account total, rather than showing an empty meter. Below 700 points, show one provider at a time with tabs. Charts use round gridline steps labelled at the left, and costs are estimates in quiet monospace beside each count. Search pickers, such as the command palette, Find a task and the repository picker, hang from a fixed top edge instead, so the search field and Close stay put while their results change length.

Center confirmation dialogs within the usable display area. Keep their decision controls in view while longer details scroll. The live and passive terminal rectangles stay fixed while the close dialog reads checkout details. Keep Cancel reachable as the dialog grows. For an in-place save, leave the content and focused control readable while a nearby status explains the wait.

Use the available space in the app header for short confirmations. Keep the full meaning in the announcement and tooltip. Longer instructions and errors need room to wrap. Keep both kinds clear of the selected file and its controls when the layout allows.

Show a single relative age on each notification with the precise UTC time in help. Omit a redundant timer note when it only echoes the ready title and clock. Keep custom notes.

Notifications keeps its heading and Close control in place when filtering or dismissing a row. A short list fits its content. Longer histories scroll. History includes dismissed items and Dismiss unread acts on the current unread list from All.

On touch layouts, increase the bell, toast dismissal and notification controls to 44-point targets. In short panes, scroll the filters with the notifications so Close stays visible and each action can scroll fully into view.

### Time-series charts

Give related charts a single range selector and align their plotting areas.
Use one shared time cursor. A tap or horizontal drag inspects the same instant
on every plot. Leave vertical swipes to the surrounding scroll view. Support
Left and Right for keyboard inspection and End to return to current readings.
Keep the header and plots stationary during inspection. Show the selected
time once and use the Latest icon to return to live data.

Label the measure and its value together. Put subdued round ticks at the left
and time endpoints on the first plot. Use theme colors and a readable text
equivalent for each series. Preserve peaks with a quieter min-to-max stroke
behind the average. A gap means no readings. Never fill a gap with zero or
draw a continuous line across it. Reserve warning color for incidents, with
an accessible dated list that can position the cursor. Keep secondary
counters and live-only personal details in disclosures. Distinguish stale
samples from live values without a persistent new workspace status bar.

## Flock and terminals

On wide layouts, keep shells in the sidebar and omit the top tab strip even when Terminals is expanded. Compact layouts may show tabs for a focused shell when space allows. Show the current task and status together in the terminal header. Preserve the active tab, shell ordering, and selection through resizing.

Folding changes the workspace layout while retaining the same composer,
key controls, editing mode and draft. On wide touch displays, label the
Details toggle and keep Usage in the panel header. Fit the foreground
terminal to its pane even before the user starts typing.

On folded Android Flock, use one bar. Lead with Sessions and the current
task or shell title. Tapping the title opens Finder. Keep the sidebar status mark
beside the session name in both Chat and Terminal, even while reading
history. Include the sidebar’s wait, watch, question and queued restart indicators when present. Keep
space and server context on the quieter line. Name the state for assistive
technology.
Give a published Report a direct action. Keep Details and terminal actions in
fixed positions at the trailing edge. Keep New terminal and Open task report
in terminal actions too. The Sessions drawer holds the workspace tabs.

When questions or approvals are waiting, use the Details target for the
request count across all tasks. Open Activity on the oldest request without
switching terminals. Keep unread updates separate from that count. When
another client owns the grid, show its size and explain that Resize here
changes the shared terminal for all clients. Keep Resize here in terminal
actions when Report occupies that slot.

Keep Flock, Trails, Today, Review and Epic in the full desktop toolbar, even
when side panels are hidden. When the layout switches to drawers, group
the tabs with the left drawer title on the same chrome background. Use
the available width for padding on both sides of each tab. Put the
divider below the tabs to separate navigation from the space filter and
other workspace controls. Hide the strip when Flock is the only
workspace. Show Trails on hosts with workflow support. Wrap destinations in the narrow drawer so each remains reachable. Keep pane navigation local to each workspace.

Clear the old workspace tab underline immediately and fade in the new one over 120 ms. Keep focus, hit targets and terminal rows still. On Android, respect the animator setting at startup and on resume.

On compact windows, put the terminal first and open Sessions and Details as
drawers. Reuse the same sidebar and inspector content in the drawer and on
wide windows. Give single-line agent rows at least 32 logical pixels in the
Sessions drawer. Use desktop spacing when docked. Keep the input composer above
the on-screen keyboard and the underlying terminal out of the focus order
while a drawer is open. A separating hinge keeps the active workspace in
one contiguous display area.
The hinge, cutout, and software keyboard keep their window positions as the
interface scales. Keep a full terminal line above the composer on a short
screen. In the narrowest Flock header, put the connection control in Details
and keep Sessions, Finder, and notifications reachable. Let the workspace tabs
use their full labels before adding their counts. Today counts what is left
to triage and Review counts the teammates' pull requests waiting for review,
which is the Team PRs heading's count. Keep each count in the accessible name,
and Today's breakdown in its help text. When the folded header runs out of room,
put Notifications in Details and keep Sessions, Finder, and Details visible.

Label the empty composer action Enter and use Send when it has text.
Keep the control the same width so typing leaves its position steady.
During Rex recovery, preserve the selected agent and editable text, and
enable delivery when the live terminal route returns. Keep Keys and Send
reachable while browsing the shortcut strip above the folded keyboard.
The folded sheet keeps terminal shortcuts in one horizontally scrollable
row. Swipes starting on the strip scroll the keys even in the drawer gesture
bands. Keep the draft focused. Put Reorder keys at the end and show movement controls directly above
the row while editing.
Give the folded composer one line and a full-width Expand draft handle.
The handle follows the finger and slides the same draft over the terminal, leaving the terminal
grid size steady. Keys and Send sit at the trailing edge of the bottom
row, with space beside them for a short last line. Keep wider lines and
earlier edits above the controls. Back or the sheet handle returns the
cursor and unsent text to the inline field.

Use at least 44 logical points for compact workspace tabs, drawer controls,
patch and file-picker actions, and terminal keys. Keep the quiet colors and
type of the desktop controls. Fit menus to their pane and let the choices
scroll when the keyboard takes space.

Put the close control in the drawer's header with a full touch target and
an accessible name. Scroll secondary controls before sacrificing Close.
Keep the panel opaque while it slides and fade the scrim independently.
An inward swipe previews the drawer under the finger. Accept starts within
128 dp of either edge, capped at a third of the workspace per side to leave
room for terminal panning. An outward swipe from the header or body closes
the drawer. Preserve vertical scrolling, horizontal scrollers and long-press
actions. Wait until release to move focus. Respect Reduce Motion.
Tapping the dimmed area also closes the drawer.

Android Back closes an open menu or filter first. It then closes the drawer and restores its launcher, or returns from the Review queue to Command.

Right previews an agent from Sessions while keeping the row focused and its reply unread. Return enters the terminal and closes the drawer.
In Flock and Sessions, put the space filter above Agents and the folded
Terminals section below it. Use matching disclosures and remember each
section independently. Keep the space tree for shell-only workspaces.
A space owns a whole Rex tab, including all its panes. Show that scope when
moving a split. A space may be empty and may share a repository with others.

Start on All spaces. Check each selected space in the picker. Selecting
several shows their union. Keep the active terminal and input focus safe
when filtering. Apply the same filter to rows, group counts, pins, archive,
navigation and agent numbers. Keep Finder global. Show a quiet way to reveal
requests elsewhere. Use the shared count badge for live agents in the picker.

Use the host’s persistent default Space unless the profile overrides it.
For New agent, prefer a single selected Space, then the destination host’s
default. Choosing a repository changes the folder without changing that
destination. Keep explicit launch choices, splits and contextual actions intact.

Give each Space a trailing overflow button in the picker. Share its menu
with right-click and long press. Keep filtering separate from management.
Disable removal for the default Space. Confirm removal with the Space name,
agent and terminal counts, the effect on running commands and Cancel focused.
Keep the controls visible as details scroll. Explain any blocked removal
without offering a destructive override.

For live agent sessions, use the same 16-point Claude or Codex icon as
New Agent in the sidebar, Sessions drawer, Chat and Terminal headers and
split pane titles. Put it after any status indicators and before the Space
pill and title. Keep the orange Claude and green Codex marks independent
of task status. Preserve at least 3:1 contrast against every background,
including the selected row and the launch controls in light themes.
Provide its name in hover help and for assistive technology. Use the
reported provider even when the title mentions another harness. Plain
shells have no provider icon. Archived conversations keep their separate
resume layout with provider metadata on narrow screens.

Keep the default Space unmarked on task rows. Give other Spaces a short,
quietly tinted pill before the title. Use the same identity color as the
picker square. Omit pills under Space headings. Keep status and shortcuts
aligned, with decisions and PR marks at the trailing edge. Use the same
trailing Trail icon for proposals and runs awaiting input. Keep the specific
action above the Chat composer and omit the extra sidebar line.
Reserve the running Trail icon for Collie runs. Label Claude Code’s native
background workflows `workflow` or `workflows` beside the running count.
Use amber for interrupted Trails and error text color for failures. Keep
the icon and Chat action available after inspection until the issue clears.
Name the outcome in the accessible label and Chat, even when color is unavailable. Reserve second
lines for task state and omit repeated host labels for a single host.
Keep single-line rows in the Sessions drawer at least 32 points high.
In the full desktop sidebar, the pill opens the move picker. When the
harness icon leaves too little room for a title, use the picker square
with the Space name on hover. Keep the move button until the sidebar
becomes a compact rail. Keep the whole row selectable on the rail and
on touch, with the same move action in the context menu.
Long-press on touch and right-click with a pointer open the same contextual
actions on a Space, agent task, or terminal tab. Keep actions scoped to the
row that launched the menu, even if another terminal is selected.

For agent reordering, lift the title above the pointer and show a thin insertion
line at the destination. Keep ordinary swipes available for scrolling and open
the menu on a stationary hold and release. Drag, keyboard and menu moves share
the same group boundaries and row animation. Preserve the active terminal and
respect reduced motion.

Cycle panes from the surface that owns the focused control. Terminal Find and its match buttons belong to the terminal being searched, including the linked agent and independent tuicr panes. A pane shortcut closes an open terminal Actions menu. Keep the Find query available after focus moves.

Use Live and Activate in compact terminal preview headers to leave room for the terminal name. Keep Back to live and Make active as their accessible names.

Center the launcher, Rename, and Park task dialogs in the usable window above the on-screen keyboard. Let the form scroll while keeping the action row reachable.

Keep the repository picker and connection details centered in the usable display area. Scroll the repository results and connection facts so closing the dialog stays within reach.

In Android Server settings, keep key-copy feedback, connection progress, and validation visible below the scrolling form. Let longer errors scroll within that status area.

Use the same search bar for Tasks and Commands. Keep each query and the original destination when switching. If the connection changes while browsing tasks, check the original command context again before allowing any terminal action.

Keep Finder, the command palette, shortcuts, and notifications in the same display area as the active workspace. Search fields and close controls stay in view while the result lists give up space to the keyboard.

In Finder, keep the scope controls and one full result ahead of the count
when a tall keyboard leaves little room. Show **Previous** only for the
exact live task in the user's view history. Changing a filter keeps the
search field focused. Archive uses the same touch target sizes. Move
provider and bulk actions under **Filters** before the first result loses
its action row. At the smallest heights, let the controls scroll with the
results.

On touch layouts, keep tuicr’s navigation keys visible while its composer is open. Paste inserts the draft into the current tuicr editor or prompt. Keep Return directly available as a separate key.

Follow the program's VT cursor settings. Blink only the focused live cursor in the active window. Keep the caret's IME position available during the hidden phase and leave passive terminal previews steady.

In a compact Flock inspector, keep the branch visible while Git Find uses the toolbar's space for matches. Arrow keys browse visible files even when the field is empty. Return opens the selected change, and Back restores the search and selected file. Show an expanded approval's actions below the request and keep adjacent requests still under hover and focus.

Place a parked task's countdown beside its name in Activity. Keep the exact deadline in help and the accessible description. Give the current task's note more room while keeping its countdown in the same place. Use a quiet chevron and count to disclose the parked group.

Wait for Rex's catalog before showing an empty workspace. In a terminal-only profile, give the empty terminal one primary action. Open a shell in the only existing space, or create a space when the user needs one. Keep one connection error visible while Rex is offline and preserve cached space positions during recovery.

### Markdown emphasis

Use `ui::markdown::style` for Chat, Markdown previews and pull request
descriptions. Keep paragraphs in the prose color. Reserve the theme accent for
headings. Keep headings larger than body text so they remain distinct
from bold sentences even without color. Use the dedicated `STRONG` color and
heavier weight for bold. Choose a hue distinct from headings, prose, links,
italics and inline code in every theme. Use iris for italics and the literal
color for inline code. Give inline code 5 points of padding and its own
background with at least 1.25:1 contrast against the panel. Inset fenced code
16 points horizontally and 14 vertically. Keep links underlined. Chat can distinguish a file reference
from a command when the path resolves against the current agent directory.
Use the review syntax palette for fenced code and keep literal diff signs
alongside the addition and deletion colors. Preserve the Markdown source
for copying and quoting. Verify at least 4.5:1 text contrast in every theme.

### File links

Open supported files directly on the first tap in Chat and Terminal,
regardless of link label. Render Markdown with Chat typography. Give the
reader the full available viewport with a single compact filename toolbar
for Refresh, Download and Close. Fit the entire image below it at the
largest undistorted size, without a fixed dialog cap, cropping or scrolling
to see the bottom. Zoom around the tap or pinch position, keep panning
within the image and restore fit on the next double-tap. Start each new
image at fit. Keep the toolbar fixed while zooming or scrolling. Inline
conversation thumbnails stay compact to preserve the reading position.

Open standalone HTML links in Collie’s web view on Android and macOS.
Show the page title or filename and let Back return to the conversation.
Keep Download available for remote pages. Local previews run without page
scripts. Give generated galleries a readable layout with embedded images
and native disclosure controls so they work in this view.

Keep host, path and size available as secondary details. Show them before
downloading an installer, archive or other file that cannot be previewed.
Use the system save picker and show transfer progress. Never launch the
saved file automatically.

### Shared conversation controls

Use `ui::conversation` for Chat and decision discussions. Keep message spacing,
Markdown, code controls and the multiline editor together so both surfaces
inherit improvements. Each host owns its drafts, link destinations and send
actions. Desktop Chat grows to ten lines. Decisions grow to five lines and
stay compact on short screens, scrolling inside the editor so the question
and actions remain available. Enter must never choose between Ask follow-up
and Send answer.

Show the per-session saved count beside **Send now** above the decision
composer. Keep **Save & next** or **Send N answers** in the primary action
position. The header pager covers the global inbox. Only saved answers in
the same session contribute to the submission count.

### Chat in Flock

Keep the task title, live status and terminal actions in the Flock header.
The speech bubble and terminal glyph exchange places in the same control.
Keep the return path visible even on the narrowest cover screen. A report or
resize action may take the shortcut slot before Chat opens. Keep the menu
route available. Changing the reading surface must preserve the Rex grid.

Center the conversation in a column up to 780 logical pixels wide. Use a
theme-tinted fill and fine accent border for user prompts, the panel for
answers and the existing
type scale for labels and controls. Use 14/21 body text for long responses.
Inset prompts from the left. Keep speaker and time in accessible labels
and hover help. Use the context menu for Quote, Copy and Save. Keep task
report previews in the Chat menu so they never displace messages.
Reserve monospace for code, patches and tool data.

Keep attached images separate from editable text. Give each draft thumbnail
its own preview and remove targets. Group transcript images in one horizontal
strip. Use the same thumbnail size and fit for pending messages, confirmed
messages, restored uploads and tool results. Keep draft previews compact.
Use a numbered icon while waiting, in Data Saver or when no
thumbnail is available. Divide the full row evenly, including
when there is only one image. Scroll horizontally only when fitting all
images would shrink a touch target below its minimum size. Keep the remove
action next to its draft image. Load bounded previews for visible rows only.
Fetch the original only when selected. Use the
full-window reader and keep adjacent images one tap away. Its download
control saves the original attachment and stays available even if the image
exceeds the preview dimensions. Closing a preview
must preserve the draft and the reading position.
Give Markdown tables a distinct header, horizontal rules between rows,
subtle column separators and enough cell padding to follow wrapped rows.
Use tabular digits for comparable figures. Let wide tables scroll sideways
within the text column while vertical swipes keep scrolling the document.
Preserve the same treatment across Chat and shared Markdown previews.

Preserve the reading position when switching surfaces. Display a context
gauge only with verified usage and capacity from the same provider sample.
Show provider-reported compaction as a labeled divider. Keep reading jumps
together in one floating control. Hide redundant destinations and leave
the last line readable. Jump to the beginning of long replies.
A share, annotation or second opinion always ends in an editable draft.
Keep the selected option and typed context separate and bound to the same
question revision. Show selection with a checkmark, independent of the
recommendation star. Tapping the selected option clears it. Never replace
typed text or open the keyboard just because an option was selected.
Align Chat action bars above the composer with the composer controls. Use
the shared `attention_bar` for decisions, trail plans and active trail
progress, including setup. Keep the same centered column, desktop inset,
rounded border and touch target as the trail changes state. Truncate
long titles within the bar and show the full title on hover.

Use the sidebar reply icon beside the question above the draft. Give the
collapsed request the same rounded background and border as the reading
jumps. Keep the full 44-point tap target around the inset row. Open Collie
decisions directly in the decision editor without a second picker. Opening a
background question focuses the Chat composer. Resolve that specific
question only after the provider records the reply. Ordinary messages
leave questions alone. Keep terminal actions for real terminal prompts.

Use the same muted icon and label color for routine individual and grouped
tool calls. Keep both rows transparent at rest. Use a stack of layers for
groups and the operation icon for single calls. Use a wrench for generic
calls and reserve the list icon for directory listings. Shade only the expanded
details. Reserve error color for failed operations.
Pair outputs by call ID. Use a full-row disclosure with an operation icon
and an accessible name. Group adjacent calls with results unless they
include a reported failure, image, edit, plan, delegated work or search
target. Keep failures visible in quiet mode. Keep an inspected call open
when its result arrives. Count operations, never distinct files or inferred
outcomes. For nested Codex executions, count only explicit read, search
and directory listing records. Keep generic wrapper counts separate and
never assign results by proximity. Keep opaque inputs behind the disclosure. Use the same details
in the transcript, activity panel and changes view.
Use the theme’s link and error roles and preserve literal patch signs.

Use the existing task header for Chat search and its menu. Keep the
working ring in the header beside the name, Latest floating over
history only when needed, requests just above the shared draft,
and touch actions at least 44 logical pixels high. Follow the tail only when
the reader is near it. Keep earlier pages anchored. Quoting adds to a draft
without sending. Let touch users select a passage from the message menu,
adjust it with native handles and act on it without another long press.
Show selection controls only for an active selection. An empty Chat draft cannot submit a terminal Return.
Back closes the current Chat panel before leaving Chat. Keep secondary
actions, context usage and preferences out of the reading column. Model,
effort and context use belong with the composer: one quiet
right-aligned line above it on desktop, and to the right of the centered draft
handle on touch layouts. Use
the same column for search, saved messages, activity and changes. Preserve
the reader's place when dismissing a panel. Archived conversations omit
the composer and all live task controls.

Only show one-time approval controls for a matching live hook. Keep the
complete request and the Terminal escape route together. Show a clear
handoff to Terminal when that hook is unavailable. Distinguish transport
delivery from confirmation in the transcript.

## Trails

Junction uses the same Execution and Details controls for standalone and
nested work. Preview a child in its parent or focus it to inspect the full
execution. Keep waiting children visible when completed siblings collapse.
Execution history shows recorded transitions for the focused run. A past
decision cannot replace a current approval. Retain the host on every jump.

Keep scope, readiness, story search and dependencies in Epic. An optional
Epic link selects the exact controller and story. Show a backlink to each
verified Feature attempt in story details. Suppress missing associations.
An unavailable historical source must never open a newer same-key record.
Back restores the originating host, controller, live or recorded mode,
story and viewport. A different host with the same key cannot satisfy a
return. A person icon beside a parent opens a waiting child independently
of list pagination. In Details, show the other pending destinations.
Copying a History entry preserves its checkpoint identity.

Keep current work in Now independent of paged execution history. Show
the latest child state during parent approvals. Since last visit links
to exact attempts or checkpoints. Keep unread status independent of open
outcomes. Count proposed work separately from finished work. A connector
must respect recorded dependencies when they are available.

Group runs by attention, then by recency within each group. Show the host
on every row. Keep the decision action above the selected execution so an
older attempt never hides a current request. The dialog owns confirmation
and uses the current host revision. Selecting a step only inspects it.
Make the destination explicit before launch. Keep search scoped to the
selected host until the user chooses All hosts. Reserve a full touch row
for results on short screens. Remove group headings and trim toolbar
padding before moving paging controls into the scrollable list.

Keep report regeneration on the original review in Runs. Show progress,
versions and failure details on its Report step. Keep the last successful
report available during updates.

Read each row of the execution map from left to right. Center short runs.
Wrap long runs down the viewport, preferring stage boundaries. Connect each
row to the left edge of the next through a clear gutter. Label stages above
their steps and mark continuations without duplicating controls. Leave space
outside the turns as well as between rows. On feature runs, fold past
stages while keeping current work and inspected steps visible. Respect manual
expansion across refreshes. Use a short story and goal label for feature
runs and keep the full target in Details.
Fork vertically only for workers in the same recorded batch under one parent.
Bring paths together before the next group. Keep the contour backdrop quiet
and use the active theme for cards, paths and selection. The map shows
recorded order and grouping, without inferring future work or duration from
spacing. Keep a shared horizontal route through each group. Size each
stage background to its own workers. Give folded stages the same visible
boundary as standalone steps. On tall panes, offer direct jumps to stages
and standalone results. Keep the selected step when revisiting its stage.
When the stage bar overflows, fit whole buttons between the edge arrows.
Swiping and browsing the bar should leave evidence and live following
alone. Realign on resize without snapping a manual swipe in progress.
Repeat the state in text. Use the shared status colors and include the
attempt number for retries. Show counts
only for known sets. In linear mode, preserve order and selection. Give
stage rows a quiet background and indent their steps along a shared rail.
Keep status, provider and elapsed time on a second line so step names
can use the full row. Use the same decision title in Execution and Details.

Start with Runs, Execution and Details side by side on wide screens.
Allow either side pane to collapse and Details to resize. When Execution
has less than 480 points, use the list without changing the preferred view.
From 740 to 949 logical points, keep Execution visible. Show Runs or
Details beside it, and let Execution use the full width when selected.
Below 740 points, show one pane at a time. Keep the pane switcher above
the content unless a short keyboard viewport needs the space for search.
Preserve the reading position when resizing or reopening a pane.
On phones, use the selected run and its action in place of
repeating the active tab title in Execution and Details. Keep a second
toolbar when navigation or paging needs the space. Allow requests up to
three lines in the list and show the full wording in Details.
Keep each pane scrollable. Back from Details returns to Execution. Back
from a child returns to the parent step. Follow changes without taking
keyboard focus. Pause following when the user selects a step or scrolls
away. Keep a return-to-live control next to the view toggle.

Lead Details with the result or blocker. Keep identifiers and paths in a
technical disclosure and make the full evidence selectable. Show when
the host has returned only part of the evidence. A changed step or host
must never display evidence from its predecessor.

Treat search and filters as separate choices. Keep the query when clearing
filters and keep filters when clearing the query. Keep rows still as new
runs arrive while someone reads older history. When a host replaces its
history, require a fresh selection before opening any matching identifier.

Keep the destination visible in launch and approval dialogs. Use short
segments for a few unambiguous options. Use a searchable picker when
names would be clipped or the list would crowd out the form. Back out of
one layer at a time, restoring the draft and focus to the invoking control.
Keep actions within reach above the keyboard. Protect confirmations from
a repeated tap on the control that opened them. Identify the affected
item before discarding edits, deleting a program or closing an Epic.

## Today

Keep decisions visible on narrow touch screens. Put source links and Draft task
under More and restore the exact action on return. Give Undo,
history and FYI the same touch targets as the decisions. When a short pane
cannot fit a whole row above the footer, scroll those controls with the list.

In Today, show the latest inbox update with one control for opening the dated history. On short windows the default split leaves more room for triage and keeps Brief readable. A saved split takes priority, and selecting an item leaves the divider in place.

When a compact window is too short for both panes, give Brief and Triage separate tabs and keep the current reading pane visible. Use the split where both panes fit, including a wide enough landscape window.

Name the inbox separately from today's triage list. While the list is active, show how many additional items are in the inbox. After the list is complete, use one message and keep the remaining inbox count in that message.

The count of remaining items opens the whole inbox in the Triage pane. Keep the switch back to today's list in the same header slot. Search and the tag filters sit above the rows, on one line when the pane is wide. Each tag names its count for the current search. A row adds where the item stands today: in today's list, snoozed until a date, or dismissed. Out-of-play rows read quieter. Compact rows shorten the standing and keep the full wording in help and the accessible name. Selecting a row reuses the Triage row's actions. Up from the first row reaches search, and Escape clears the search before it returns to today's list. Android Back returns too.

Name Done for what it does. With inbox commits an inbox item offers **Done & commit** and **Drop**. Without them, **Dismiss for today** explains in help that the line stays open and how to enable commits. Keep Drop after the snoozes, away from the main action. Undo is its confirmation.

Capture these with `COLLIE_DEMO=1 COLLIE_TODAY_INBOX_PROOF=1` and `--proof`: `today-inbox-entry.png`, `today-inbox.png`, `today-inbox-search.png`, `today-inbox-125.png`, `today-dismiss-for-today.png` and the `today-inbox-phone-*.png` pair at 390 and 320 points.

Page Up and Page Down follow keyboard focus between Brief and Triage. Arrow keys continue to move between Brief rows and references, or between inbox items in Triage.

When a Brief link regains focus after Review, keep the full link in view as contextual shortcuts appear. If the brief changes, follow the same reference to its new position when it is unique.

Escape folds the selected item’s update history or Recent actions before moving focus back to the terminal. Keep the history launcher focused and leave previous decisions intact.

While focus is on Recent actions, the keyboard hints describe its disclosure or the exact Undo. Restore the triage hints when focus is back on an inbox item. Show Return to edit only when the inbox row or its pane owns Return.

Name the two triage source destinations Source note and Inbox line followed by the line number. When the inbox line opens, reveal the start of its highlighted text. Page Up and Page Down belong to the source while it has keyboard focus. Escape returns to the exact triage control that opened it.

## Review, reports, and comments

From a report-linked patch, the touch Report button and Android Back return to the same page in the workspace where it was open. Keep the loaded page and its reading position.

Keep Find and the return to Terminal or Diff in the report toolbar on narrow
touch layouts. Use a scrollable Page actions view for secondary controls.
Back closes Page actions and returns focus to its launcher. When a short
Review pane shows a report, give the report the space normally used by the PR
header. The header returns with the diff.

In touch Browser Find, keep the page bounds steady while match status
changes. Show the active match and total when the Browser can report them.
In a narrow pane, keep the query and Close together and place the match
controls below, with independent touch targets.
When the report toolbar has room for two actions, keep Page actions and Diff
visible and make Find the first action in the menu.

Keep the exact pull request in the review launch header while instructions or validation scroll. Provider and review depth are mutually exclusive choices, and a separate agent is a setting applied by the main action. A rejected launch preserves the submitted draft, reveals the error, and restores the control that submitted it.

Patch options opens on Go to file and keeps Find in patch directly available. Group occasional actions under More navigation, Copy, Review, and Display. Report-linked working-copy changes also have a Compare group. The groups reuse the same anchored menu, and Search finds actions across every group. Escape returns from a group to its trigger, then from the menu to the patch or toolbar button that opened it.

Keep the file and hunk picker within the active display area. Its scope tabs and Close control stay above the on-screen keyboard while results take the remaining space.

On tight touch layouts, give the current filename priority over progress text. Keep the full path available through the file picker and the control’s accessible name.

Find in patch outlines the matching text and brings it into view in the corresponding split or stacked line. Give the match count and result status a fixed slot so the input stays still while searching. Use quiet scope and match controls alongside the input. Escape clears the outline and leaves the selected line in place.

Make each inline patch marker keyboard reachable. Return opens the focused question, thread, comment, or draft. Keep old and new draft locations distinct. Escape from the draft editor restores visible keyboard focus to the marker or draft list that opened it.

Keep the review editor's source and recipient visible in short windows. Limit the visible code preview to two lines at short heights and leave the full source available to Copy and Paste to agent. Keep validation directly above the actions so a long note cannot hide it. Return inserts a line break in the note and submits a prepared prompt only when the agent terminal has focus.

Keep comment editors above the on-screen keyboard and within one display area on a separating hinge. Anchor a report comment beside its quote when there is room. When the quote is covered or the space is too small, center the editor and include the quote excerpt. On the shortest folds, keep the note field, Save, and Paste to agent visible together. Leave occasional actions in the editor's scrolling area.

Put paste progress and errors above the editor actions. Keep the actions in place while Rex responds and restore the exact Paste control or note field if delivery fails. After Rex confirms a linked Review paste, show the Enter cue in the receiving terminal's header. Shorten the cue in a side pane to keep the recipient and navigation visible. Keep the cue visible through unrelated confirmations while the handoff is pending in that terminal. Sending requires a fresh Return there. Confirm a copied question where the user returns after closing the editor.

A comment opened over a Flock report keeps its page and draft in view until Rex acknowledges the paste. Reveal the receiving terminal only while the same visit and report page are current. Leave the report available on its original page.

The file and hunk chooser marks the selected scope and active match independently. The scope tabs let arrows move focus and Return change scope. Keep the path’s ending readable when it truncates and include both paths when announcing a rename.

Give an empty Review scope a short explanation. Show lane headings when they describe available reviews, search counts, or a source error. Keep the active patch available while browsing an empty queue.

Group saved worktree actions under Queue entry. Keep approval and copy quiet. Removal uses an explicit danger action, with Cancel focused in the confirmation.

When the window is too narrow for the queue's usual minimum, leave most of its width to the detail. Keep the saved queue width for the next wider window. Shorten the sort and pull request references while retaining their full descriptions in help. Let the linked agent's name open its switcher. At the tightest split, use the provider name when it identifies one agent and keep the full name on the control and in the list.

The command palette exposes the same Review queue and agent visibility controls as the workspace header. If a pane closes with keyboard focus inside it, move focus to its visibility control and keep the patch position.

In single-pane Review, keep the selected review’s title and pull request number beside the pane tabs while Agent is active. Keep the agent’s own name and actions in its terminal header.

Drafts puts scope and filtering in the header. The footer keeps the exact source, Edit, and conversation close to the selected draft. More groups actions for that draft separately from actions for the review or profile. Copy all includes drafts outside the filter. Confirm bulk deletion against the counted set of visible drafts and focus Keep first. Leave Undo visible after the deletion. When the user needs room for a new draft, keep Delete selected and Back to draft directly available.

In Review discussions, keep the author and source link on the same line when space allows. State how many threads are loaded when only some are available so expanding the list has a clear scope.

Put the agent's recommended choice in the compact question when available. Spell out Questions beside its count when the linked agent's header has enough width. Opening Questions by keyboard focuses its reading viewport. Page Up, Page Down, Home, and End scroll the questions independently of the patch and terminal. Escape closes expanded details first and then returns from the questions pane to its toggle. When the last question clears, return keyboard focus to the patch or report. Keep the patch line and linked terminal selected.

Park keeps validation next to its actions while the form scrolls. If Collie Server rejects the wait, return focus to the field or action that submitted it and keep the entered values.

## Epic

Keep the driver, requests, review actions, changed files and dependency links
individually tappable in Story. Let details scroll as the targets grow.

Epic uses its progress bar for completed stories and keeps actionable counts beside it. Card states and the dependency legend explain the graph. Keep a visible bottom inset below the progress line when a card title wraps. Story details put pull request evidence and any open question from the Epic driver before file shortcuts. When there are multiple requests, the shortcut names the oldest request it will open and shows the total. Holding a navigation key can continue moving. Toggles and destination opens act once per keypress.

When the window widens and Epic's compact tabs disappear, move focus to the matching docked pane. Keep the selected story and Rex terminal. If the matching pane is hidden, focus the graph.

## Baseline and audit

The baseline is `0583d38`. The board uses crops from actual Rune fixtures and the checked-in report example rendered in Chromium. The example is report content. Capturing the native WebKit surface and its comment placement requires macOS.

| Area | Baseline finding | Acceptance |
| --- | --- | --- |
| Shared focus | Framework blue can appear inside the muted violet pane outline | Separate focus from selection consistently, at normal and 125% scale |
| Flock and dialogs | Older blue primaries, field ghost text, and several equal-weight actions | Reuse semantic field and action treatments; make the intended action clear |
| Review | Tight row metadata, repeated chrome around a patch, and duplicate emphasis for retry and main action | Keep the reason readable, leave room for the code, and preserve the exact selected line |
| Report and comments | The report, chrome, and companion editor have distinct ownership | Theme Collie controls consistently; preserve authored page styling, selection and focus return |
| Today | Expanded history occupies space while another row has keyboard focus; feedback actions compete | Keep the next triage action visible and make Undo easy to find |
| Epic | Saturated state colors recur across graph and story details; a dependency resembles a primary action | Give the story and next decision hierarchy, keep dependencies readable and distinct |
| Color | Baseline muted text on selected fill can be 4.02:1 | Aim for at least 4.5:1 for compact text, including combined states |

Astra's independent review recommended preserving Rosé Pine Moon as the starting palette, addressing focus and action hierarchy before introducing new colors, and comparing candidate palettes using identical content. A profile theme should cover Collie's semantic color roles, including patch treatments. Terminal ANSI styles, syntax semantics, and authored report CSS should retain their own meaning. Keep named built-in themes and a clear default.

## Rebuild the mobile board

Place these proof captures in one directory under the following names. Symbolic links are fine. Use the named source revision's `src/theme.rs` for the swatches.

| Board image | Proof capture |
| --- | --- |
| `command.png` | Demo `demo.png` |
| `review-queue.png` | Review `review-queue-keyboard-heading.png` |
| `review-patch.png` | Review `03-review-native-split.png` |
| `today.png` | Today `today-keyboard-focused-item.png` |
| `today-feedback.png` | Today `today-triage-room.png` |
| `epic.png` | Epic `04-epic-pr-detail.png` |
| `park.png` | Review `park-task-link.png` |
| `connection.png` | Terminal menu-overlays `connection-keyboard.png` |
| `report.png` | Chromium 480×660 capture of `examples/pr-overview.html` |

Run `python3 scripts/design-board.py CAPTURES THEME_RS REVISION OUTPUT.html` from the Collie directory. It uses ffmpeg to embed the captures as WebP and checks the Moshi size limit. The crop boxes describe the baseline captures. Update them deliberately when replacing a specimen.

Tap a wide capture to see it at full size, then swipe sideways within the image. With a keyboard, focus the capture, press Return or Space to zoom, and use the arrow keys to pan. Activate the capture again to fit it to the board.

Use `--current` for the current component board, with these capture names.

| Board image | Proof capture |
| --- | --- |
| `terminal-tabs.png` | Flock workspace `terminal-tab-selected-hover.png` |
| `palette-hover.png` | Command menu overlays `palette-keyboard-and-pointer.png` |
| `git-find.png` | Git inspector `command-git-search-125.png` |
| `approval.png` | Flock approvals `command-compact-requests-125.png` |
| `empty-command.png` | Terminal first space `command-empty-125.png` |
| `patch-options.png` | Review at laptop scale `review-laptop-125-options-keyboard.png` |
| `find-match.png` | Review drafts `review-find-unicode-split-125.png` |
| `patch-picker.png` | Review linked report routes `report-patch-linked-files-narrow.png` |
| `empty-queue.png` | Review Comment on unchanged context proof `context-empty-queue.png` |
| `linked-patch.png` | Review linked report routes `patch-theme-moon.png` |
| `ask.png` | Review linked report routes `review-ask-narrow-125.png` |
| `ask-error.png` | Review linked report routes `review-long-ask-error-125.png` |
| `paste-wait.png` | Review with the paste transport gate `review-paste-pending-125.png` |
| `paste-ready.png` | Review linked report routes `review-paste-ready-125.png` |
| `side-handoff.png` | Review side companion `review-agent-handoff-beside-125.png` |
| `agent-questions.png` | Review questions pane `questions-keyboard-focus.png` |
| `agent-switcher.png` | Review companion switch `review-agent-switcher-laptop-125.png` |
| `review-threads.png` | Review overview `review-overview-laptop-125.png` |
| `drafts.png` | Review drafts `review-drafts-filter-laptop-125.png` |
| `draft-actions.png` | Review drafts `review-drafts-actions-laptop-125.png` |
| `entry-removal.png` | Saved Review entry actions `agent-review-removal.png` |
| `triage.png` | Today `today-keyboard-focused-item.png` |
| `latest-update.png` | Today `today-update-preview-125.png` |
| `recent-actions.png` | Today `today-recent-actions.png` |
| `inbox-source.png` | Today `today-source-line-125.png` |
| `saving.png` | Today with inbox writes `today-inbox-saving.png` |
| `today-complete.png` | Today with later inbox arrivals `today-finished-inbox-backlog-125.png` |
| `epic.png` | Epic `epic-laptop-request-125.png` |
| `close.png` | Git inspector `command-close-assessment-125.png` |
| `shortcuts.png` | Interface size fixture `shortcuts-interface-125.png` |
| `shortcuts-settings.png` | Interface size fixture `shortcuts-settings-narrow-125.png` |
| `shortcuts-theme.png` | Interface size fixture `shortcuts-theme-125.png` |
| `notifications.png` | Timed notification routes `notification-center-compact-125.png` |
| `park-error.png` | PR wait fixture `park-error-125.png` |

On Linux or macOS, generate the current board directly from a Collie executable built from the same revision. With Rex, tuicr, tuicr-reviews, and ffmpeg on your path, run the following from the Collie directory.

```sh
python3 scripts/design-board.py --current --capture-with COLLIE_BIN \
  CAPTURES src/theme.rs REVISION OUTPUT.html
```

This runs the named proofs in disposable sessions, each with its own home folder, and saves the selected PNGs in `CAPTURES`. A proof that fails a later check still contributes the captures it took; the board stops only when a capture is missing. When ffmpeg has no WebP encoder, as Homebrew's lacks, the board embeds 64-colour PNGs instead, which keep interface text sharp within the size limit.

## Compare the built-in themes

Open **Theme** in Shortcuts Settings or search for **Interface theme** in the command palette. Both show the surface, accent, and focus colors for each built-in theme. Collie saves the choice in its Command profile and keeps the working context.

Rex Dark and Moshi Dark adapt their respective apps' dark appearances to Collie's color roles. Kanagawa Wave uses upstream Wave's ink surfaces, ivory text, and blue accents. [Rex reference](https://www.superlogical.com/videos/agents-at-work/wide.webp) · [Moshi reference](https://getmoshi.app/features/chat-view.webp) · [Kanagawa palette](https://github.com/rebelot/kanagawa.nvim/blob/master/lua/kanagawa/colors.lua)

Run the Review fixture with `COLLIE_TEST_LARGE_QUEUE=only COLLIE_TEST_INTERFACE_THEME=live` to produce `theme-*.png` for each built-in palette. It also checks scrolling to rows outside the initial viewport, returning to the default theme, and reopening the profile. Run `python3 scripts/design-board.py --compare-themes CAPTURES src/theme.rs REVISION OUTPUT.html` for a phone-readable comparison. The board keeps the data, viewport, and selected row constant. The default board compares Moon, Graphite, Warm Charcoal, and Paper. Pass `--theme rex --theme moshi --theme kanagawa` for those dark palettes or `--theme midnight --theme ember --theme porcelain` for the navy, plum and cool white palettes.

Each row in `src/theme.rs` supplies one color per theme in enum order. Keep the theme list, keys, names, light or dark setting, command search terms and design board in sync. Check the palette tests and `scripts/test-terminal-exit.py` with both `--palette` and `--ui-scale` when adding a theme. The former switches a live session with default and program-defined colors. The latter walks the chooser at 125% zoom.

Add the `patch-theme-*.png` captures from the Review fixture with `COLLIE_TEST_REPORT_REVIEW_LINKS=1 COLLIE_TEST_PATCH_THEME_CAPTURE=1` to show the same report-linked change in each theme. The patch keeps a narrow focus edge so the edit colors can stay soft. Syntax, line numbers, and inline changes remain readable together. Paper exercises dark text on light surfaces in both the patch and its embedded terminal. Test program-defined backgrounds separately with the terminal palette fixture.

Add the short-laptop approvals as `command-theme-*.png` to compare the agent inspector too. For each palette use `command-compact-requests-125.png` with that theme in the disposable `command-preview` profile. Crop the focused approval card with the same insets in every image.

## Compare component changes

Run `python3 scripts/design-board.py --compare-polish CAPTURES src/theme.rs REVISION OUTPUT.html` with the capture pairs below. Use the same fixtures and viewports for each pair. The open Finder anchors at a different height between revisions, so its crop coordinates differ.

| Files in the captures directory | Proof capture |
| --- | --- |
| `finder.png`, `finder-before.png` | Flock workspace `command-finder.png` |
| `patch.png`, `patch-before.png` | Review `review-current-file-hidden-rail-125.png` |
| `triage.png`, `triage-before.png` | Today `today-keyboard-focused-item.png` |
| `epic.png`, `epic-before.png` | Epic `04-epic-pr-detail.png` |
| `drafts.png`, `drafts-before.png` | Review draft library `review-draft-library-laptop.png` |

## Check native control renders

Run from the Collie directory with Python 3 and a built desktop client. The gallery is a standalone HTML file that can be opened offline. Its screenshots come from Rune's CPU renderer and use the same controls as the app. The proof checks for clipping before publishing each specimen.

```sh
python3 scripts/component-gallery.py COLLIE_BIN gallery.html --screens --record baseline
python3 scripts/component-gallery.py COLLIE_BIN comparison.html --screens --baseline baseline
```

The first command records a new baseline directory. Review it before using it for regression checks. The second writes the comparison and exits with status 1 for changed, added or removed frames. Select a change, then toggle between Current, Baseline and Difference. Black areas in Difference indicate matching pixels. Comparisons are exact PNG and metadata checks, so keep the operating system, fonts and renderer consistent. Store reviewed baselines with your build artifacts.

Omit both baseline flags to browse the current build. Omit `--screens` on both runs for just the shared controls, shown in all ten themes with desktop and touch targets at 100% and 125% interface size. The optional scenes include drawer gestures, folding, keyboard and cutout fixtures. Empty regions in these simulations represent space reserved by the device. Use a physical device to judge real-time motion and keyboard behavior.

On a phone, select a group and use **Prev** and **Next** to move between
captures. **1:1** opens the current image at its original size. Pan within
the preview, then choose **Fit** or press Escape. With the preview focused
at original size the arrow keys scroll the image. Outside it, Left and
Right cycle the group.

Run `python3 scripts/test-component-gallery.py CHROMIUM gallery.html`
on a locally generated gallery. Supply the path to a Chromium executable.
This checks touch targets, fit and original sizing, focus return, keyboard
navigation and overflow on both sides of the 540-pixel breakpoint.

Add shared controls in `src/proof/gallery.rs` with stable keys and visibility checks. To cover additional device states, select repeatable demo captures in the script's `SCREENS` table.
