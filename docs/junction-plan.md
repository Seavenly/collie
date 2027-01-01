# Junction and Epic navigation

Proposed implementation plan · December 30, 2026

## Product contract

A user can follow a long-running effort from Epic to the exact execution, inspect nested work and return to the same story. A standalone review or script has the same execution tools with zero tracker data. Junction is the Trails execution map. Keep the existing workspace names and destinations.

| Question | Owner | Other workspace |
| --- | --- | --- |
| What belongs in scope, what is ready, what blocks delivery, what landed? | Epic graph and story details | Trails links to the corresponding selection |
| What ran, where did it wait, what failed, what was tried again? | Trails Runs, Execution and Details | Epic shows a compact execution status and link |
| Who can approve or change work? | Existing server controller and Collie decision surface | Both views open the same current request |

Remove the mock's Stories tab, story search, backlog counts, scope editor and predicted dependency paths from Trails. Keep generic run search and execution history. Epic remains a read-only projection for scope and drift. Link to the existing controlled refresh or decision process where available. A link, selection, refresh of the UI or Back never dispatches work. Do not build a tracker, change tracker policy, rename skills or create a second scheduler.

## Starting points and invariants

- `server/src/workflows/epic.rs`, `epic/store.rs`, `scheduler.rs` and `tracker.rs` already handle unfinished work, reconciliation and drift. Keep the existing unique unfinished Epic per key in the host store and repository mismatch guard. An existing preview can return an existing run. Opening it alone does not imply resume.
- `server/src/epics.rs` already projects controller evidence alongside older sources. Trace the selected source through `src/epic.rs` and `src/epic_ui/`. Preserve legacy Epic records without fabricating run IDs.
- `server/src/workflows/trails.rs` and `trails/{nodes,read}.rs` index runs and execution nodes transactionally. Preserve stable node keys, paging, revision checks and report links. An index version change must never authorize an action.
- `src/server_api/trails.rs`, `src/trails_ui.rs` and `src/trails_ui/` carry parent and child references, selection, evidence and map/list layouts. Extend them. Follow DESIGN.md and the existing Trails workspace plan except where this plan explicitly revises grouping and execution layout.
- `server/src/workflows/feature/review.rs` owns review cycles inside a Feature. A cycle is focusable execution within that Feature until it has its own durable run. Never claim a second execution or count its usage twice.

## Identity and composition

Use three distinct relationships. Wire names below describe semantics and should reuse existing fields where equivalent.

1. A host and immutable run ID locate a Trail. A node key locates a recorded step within it. A stage can own multiple parallel child invocations. Record each invocation's parent run, node key, stable slot, attempt and actual child run ID once admitted. Pending slots carry no executable destination. Keep prior attempts addressable. Use one owning parent per child, enforce same-host acyclic ownership, bound traversal and handle missing parents.
2. A nested group can be addressed by run and node without its own lifecycle. Both groups and child runs use the same expansion and focus controls. Explicit batch membership or recorded controller transitions establish forks and joins. Separate parallel serial chains can progress independently inside their child runs. Only draw a shared barrier if the controller records one.
3. Optional associations identify external context. For Epic use the exact host, source identity, repository when available, Epic key and optional story key. Resolve both directions from authoritative controller evidence. Never match by display title, branch, inferred URL or bare ticket across hosts. Multiple attempts open a chooser with current and historical labels. Missing, stale or ambiguous evidence must never silently select a different run. Keep existing session, PR and report links independent.

One unfinished Epic controller run remains the parent across agent exits, approvals and repeated invocations. Preserve the distinction between a paused controller, a gate on one child and unrelated runnable siblings. Reconcile live children and approved scope before scheduling. Reject competing drivers and reuse admitted work after a restart. Keep the parent's execution profile and routing separate from graph layout. Explicit closure freezes that history. A later launch gets its own identity under the existing admission rules. Do not silently reopen closed work.

## Delivery sequence

Each numbered slice can land independently behind the relevant host capabilities. Ship the first round trip before rebuilding the map.

### 1. Prove the contract and reverse lookup

Capture disposable fixtures for a standalone script, a standalone six-worker review, a Feature with two review cycles, and an Epic with 36 stories, 24 landed, three concurrent Features and two proposed additions outside scope. Include a retried child, legacy evidence and a second host reusing the same keys. Record actual payloads and missing identifiers before introducing fields.

Start from the existing Epic header shortcut in `src/epic_ui.rs` (`Model.flock`), `Story.run`, and the Open Epic action in `src/trails_ui/inspector.rs`. Today `server/src/epics/runs.rs` chooses the newest eligible record per key and takes the last story run, which can be legacy filesystem evidence. Require the native controller ID and explicit child binding for new jumps. Validate the requested source ID in the detail response before applying selection. If only a newer projection exists, keep historical evidence in Trails and identify the missing target. Never substitute the latest Epic automatically. The Epic file projection is best effort. Exercise lag and failed writes.

For native targets add a host-scoped, read-only detail lookup by controller ID in `flock_epics`, with the same access checks as existing detail. The newest-per-key index can omit inactive records after 14 days. Produce the same Epic model from retained controller state, label historical sources and separate live tracker enrichment from recorded facts. Do not expose raw controller data or allow historical actions. Test two closed records and a new active one with the same key.

In `epic/children.rs` retain the reserved launch key and recovery via `feature::by_key` across the gap between child creation and parent save. Persist the immutable attempt binding with the owning transition. Reconcile existing `stories[key].runs` only after validating each child's parent and story. `trails/read.rs` currently rejects story evidence after child replacement. Resolve earlier attempts through the immutable binding and retained child evidence. Keep the mismatch guard for live data and mark irrecoverable history unavailable.

Expose optional run references on Epic detail and optional typed associations on Trail detail. Include stable source selection for historical targets. Use existing indexed records for direct lookup. Add a paged reverse index only where those records cannot resolve a target efficiently. Keep new storage additive, written with its source change, repairable after rollback and covered by deletion and invalidation. Gate new queries with negotiated support. Old clients ignore additions. Old hosts retain existing flat navigation where evidence is insufficient.

Exit when both directions resolve exact identities without scanning every run, polling every child or reading transcripts. Test collisions, deleted records, partial payloads and old/new client-server pairs.

### 2. Deliver a reversible workspace jump

Extend the existing Epic opening/origin path and Trails location history. Keep the current Epic worker's host guard. If the source host cannot serve Epic through that worker, show an explicit unavailable state instead of switching hosts implicitly. A late response must match the requested host, source, story and navigation generation.

Provide one destination handler shared by Epic header, story details, Trails header and inspector. Epic opens the parent or a selected execution attempt. Trails opens the corresponding Epic and centers the selected story. An embedded Review inherits a route via its owning Feature when unambiguous. No association means no shortcut or empty placeholder. Use the shared icon-first treatment with tooltips, accessible labels and full touch targets.

Snapshot before calling `trails_ui::open`, which clears search and history. Capture a bounded per-window return stack (32 entries, storing identities and view state only) on explicit jumps. Keep host, workspace, selected source, story or run/node/attempt, expanded paths, filters, pane, focus, viewport anchor and live-follow preference. Restore by ID after data loads. Cancel stale responses with a navigation generation. Coalesce repeated jumps, respect unsaved edits and clear stale frames on host removal. Back unwinds overlays and focused children before crossing workspaces. Normal workspace switching keeps independent selection. If a target vanished, explain and offer its nearest available parent on the original host. Preserve the origin on failure.

Exit when keyboard, pointer and phone Back all complete Epic → story Feature → Epic and Trails → story → Trails with position intact, including after resize, refresh and a concurrent status update.

### 3. Make Junction generic and bounded

Build one execution projection for map and list. Render stage, worker, nested group, child run, decision, attempt and evidence using shared controls. Keep manual folds stable. Expand previews one level in place, focus gives the child the canvas, breadcrumbs return to ancestors. Keep opening evidence separate from navigation and mutation. Preserve existing linear fallback below 480 points, compact tabs, pane sizing, keyboard traversal and reduced motion.

Group root runs by attention and recency. Show children under the owner on demand. Surface a descendant's pending decision on collapsed ancestors with a direct route to its actual owner. Keep actionable children discoverable when parents fall outside a filter or page. Deduplicate by host and run. Preserve direct links and search results.

Filter execution membership on the server before pagination, counts and cursor creation for the new projection. `trails/nodes.rs` currently emits all Epic stories. Include recorded proposals, admissions, actual work and actionable decisions, excluding backlog-only rows. Preserve existing node keys and legacy query semantics. Test an entire first page of backlog followed by a waiting child.

Default to active paths, unresolved gates, failures and selected work. Fold completed siblings into expandable execution counts. Show pending slots only when explicitly recorded. Never draw backlog cards or interpret a completed Feature as a landed story. Fetch summaries in bounded pages and load details only on expansion or focus. Cap inline depth at one level per focused canvas. Measure requests, rendered nodes and layout time on 3, 36 and 50 children and compare with the existing map.

Exit when standalone and nested review share the same rendering, six parallel reviewers remain distinguishable, a 50-child parent opens without 50 detail requests and an off-page decision stays reachable.

### 4. Preserve history across resumes

Add paged History within execution for every run kind. Derive checkpoints from recorded lifecycle transitions. If facts are missing, append small immutable events transactionally with the authoritative transition, keyed by run and source transition identity for replay safety. Include time, cause, affected node or attempt and evidence references. Keep live decisions above historical evidence. Record accepted scope changes as execution events with links to Epic. Never duplicate the story ledger.

The tracker records `newStories` but the Epic workspace projection does not currently expose it. Surface a bounded, read-only drift summary there. Do not treat refresh as scope approval. Test accepted changes using fixtures until an explicit scope amendment operation exists. Adding a new write path is a separate product decision.

Show pauses, resumes, retries, child admissions, interruptions and completion. Present missing historical data as unknown. Never synthesize checkpoints from polls, previews or repeated CLI calls. Avoid aggregate cost and elapsed-time claims until overlap and attribution are proven. Preserve evidence under the existing retention policy.

Exit when repeated invocation, concurrent resume, crash after admission, gate resolution and later scope approval preserve one parent, unchanged completed children, distinct retries and exactly one record per actual transition. A user can find the cause of a wait and return to live work.

### 5. Enable reusable nested execution deliberately

First exercise the common child contract with the existing Epic → Feature path and grouped Feature review. Then provide a typed host-owned stage invocation for approved built-ins. Pin workflow revision, validated input, routing context, budget, concurrency, cancellation policy and output schema. Reserve a durable slot before dispatch. Reconcile by slot after a crash. A waiting parent must release worker capacity. Propagate failure and cancellation through recorded ownership, preserve partial results and require the existing approvals for retries and writes.

Migrate Feature review to an independently callable child only after parity tests prove pinned revision, evidence isolation, final audit, fix rounds, reports, approval boundaries and usage accounting. Keep the embedded path for in-flight runs. Custom JavaScript retains its existing authority. General writable script composition and arbitrary cross-host orchestration are outside this plan.

Exit when a real nested run can wait, resume, fail, retry and return a result without duplicate workers or lost evidence. Verify behavior with both provider fixtures and a constrained one-worker profile. This slice does not block the workspace integration.

## Verification and rollout

- Use disposable state and sequential builds under `collie-build-safe` where installed. Run `cargo test --locked --manifest-path server/Cargo.toml --workspace`, client tests and the relevant Epic, workflow, Chat and Trails journeys in VERIFICATION.md. Include stale decisions, cancellation, old-host fallback, rollback and report deep links.
- Extend Rune proofs at 256, 390, 740, 949, 1100 and wide desktop sizes. Inspect rendered results in both themes with long names, narrow keyboards, collapsed panes and changed history. Include the Epic phone fixture, offline return and two hosts. Review screenshots against DESIGN.md before accepting each UI slice.
- Update DESIGN.md and VERIFICATION.md with the shared controls and journeys. For changed agent behavior update the Collie and affected workflow skills, check README examples, hooks and both provider fixtures, compare installed skill output and exercise examples against disposable state.
- Release additive host support first, then navigation, visualization and history, then separately enable new execution behavior for new runs. Keep prior readers and in-flight controller paths usable on rollback. Block rollout on a wrong-host jump, hidden decision, duplicate admission, lost evidence or an authority change.

## Independent review disposition

The design review identified four release blockers. Each has a regression case in the revised sequence.

| Risk | Required proof |
| --- | --- |
| Newer or stale Epic projection wins by key | Slice 1 opens the exact retained controller or reports unavailable, including after the index cutoff |
| Retry replaces the selected story's child | Slice 1 resolves the original attempt or explicitly reports missing evidence |
| Primary host intercepts another host's jump | Slice 2 preserves the original view and shows a connection state on host mismatch |
| Backlog rows hide actionable execution | Slice 3 excludes backlog before paging and exposes the waiting descendant |

## Implementation and verification record

The server resolves an Epic by its native controller ID and ticket. It
validates each Feature attempt against the owning controller and story.
An explicit historical jump opens a recorded snapshot. The discovery
index can still show newer work. Open Epic in Trail details and the
attempt links in Epic story details preserve the source of a round trip.

In Trails, expand a child to preview up to six recent steps. Focus gives
that child the execution pane. Execution history shows recorded
transitions. Back returns to live execution. Completed child slots fold
when there are more than six. Search exposes matching runs individually.
The Runs list groups relatives on the loaded page and keeps waiting
children reachable if their owner is elsewhere.

The reusable calls in this release are Epic to Feature, Feature to
implementation assessment, and Feature to final audit. Each assessment
uses the owning Feature's authorization, pinned input and worker budget.
The Feature handles repairs, cancellation, resumption and publication.
New Feature admissions select this behavior. Older admissions keep their
embedded review path. The standalone Full review retains its own panel.
No JavaScript capability or scope mutation was added.

The disposable server fixture uses a single initial detail request with
one waiting child and completed siblings. A local debug run measured the
following. These timings cover server inspection and exclude client layout
and network latency.

| Children | Visible child slots | Payload bytes | Query time |
| --- | --- | --- | --- |
| 3 | 3 | 1,611 | 0.81 ms |
| 36 | 1 | 1,094 | 1.32 ms |
| 50 | 1 | 1,096 | 1.25 ms |

The mixed provider fixture limits the Claude and Codex pair to one worker.
Scope expansion is exercised by a committed controller fixture. Tracker
drift alone produces no scope checkpoint. For native UI verification use
the disposable journeys in VERIFICATION.md.

The client layout fixture groups children in batches of three at 520
points. With 3, 36 and 50 children the full layout used 1, 6 and 9 rows.
The default projection used 1 row in all three cases. One debug sample
for the 50-child case took 27 microseconds for full column and row
placement and 1.5 microseconds for the folded projection. These are
diagnostic samples only. The test asserts visibility and batch size
without imposing timing thresholds.

## Hardening record

- A trusted assessment reserves its child and role alongside the call debit
  before spawning. Worker success, metering and the bounded reusable result
  commit together. An unresolved dispatch can still have incurred provider
  charges. Collie preserves the attempt and requires an explicit new review
  instead of automatically submitting another paid call. The Epic keeps
  the Feature slot until the owner finishes.
- Live returns retain live evidence. Historical returns remain pinned to the
  recorded source. Host changes invalidate old reads, and a replacement
  database invalidates the affected navigation frame. A reconnect to the
  original reader can restore a parked selection.
- History links use a separate checkpoint namespace in the existing Trail
  reference format. Finder and CLI use the same host and run lookup.
- Parent decision shortcuts resolve descendants independently of page
  boundaries, up to eight levels. Details lists up to eight destinations
  and points to Needs you when there are more. The server includes the
  decision list and Epic binding in the change cursor.
- The 36-story disposable fixture includes 24 completed Features, a failed
  earlier attempt, three concurrent Features with nested assessments,
  one outstanding decision and eight unstarted stories. It exercises
  the desktop renderer at 256, 390, 740, 949, 1100 and 1480 points.
  The earlier microbenchmarks above predate the added decision lookup.
