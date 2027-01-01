# Trails workspace

A user returning to a task should be able to identify the active step, see why the run is waiting, inspect the evidence, and take the next safe action without reading an agent transcript.

## Product decisions

- **Flock** is the existing Command workspace for agents and terminals. **Trails** owns workflow runs. **Today**, **Review** and **Epic** keep their purposes. Epic shows how stories depend on each other. Trails shows what actually ran inside a story.
- Desktop order is **Flock · Trails · Today · Review · Epic**. Preserve existing keyboard shortcuts and the command palette name. Keep Command as a palette search term for Flock. Only rename visible references to the workspaces, including empty states, help, navigation and accessibility names.
- Use `/trails` for the workspace and `/trail-review`, `/trail-feature`, `/trail-epic` to prepare new runs. Retire `/flock` and the three `/flock-*` commands and skills without aliases. Keep the original `/collie-workflows` entry point.
- Keep Rust module names, storage, CLI, capability identifiers, run IDs, links and profile settings compatible. Ship the visible rename together with a working Trails destination. No additional orchestration engine, tracker, native project manager or workflow editor redesign.

## What opening a run should feel like

The left pane groups **Needs you**, **Running** and **Recent**. Show the host, task or PR, current action and elapsed time. Lead with waiting decisions. Filter by host, repository, kind, profile and state. Keep search and older history paged. An explicit link always wins over automatic selection.

The center shows a left-to-right execution map. Paths split vertically for workers in a recorded batch and converge before the next group. Narrow panes show the same steps in a linear list. A node is a meaningful step, such as planning, checking a slice or auditing findings. Model calls, commands and retries expand under the step. Keep completed work still when new steps arrive. Separate planned work from observed execution. Show counts only for known sets, such as 3 of 5 reviewers finished. Dynamic work has no guessed completion percentage.

Example of a Feature with an approved plan and one retry

```text
Runs                 Execution                            Inspector
Needs you  1         ✓ Plan approved                      Check selection
Running    2         │                                    Attempt 2 · running
  Keep selection     ✓ 1  Store selection                 Full test suite
  Review #42         │                                    Elapsed 18s
Recent               ◉ 2  Restore after refresh           Last result
                       ├─ ✓ Build                         Attempt 1 · failed
                       ├─ × Check 1                       Expected row 7, got 1
                       ├─ ✓ Repair                        [Open evidence]
                       └─ ◉ Check 2
                     ○ Final review · planned
```

The inspector shows the selected attempt's status, evidence, output summary and related files or review. For a model call show role, actual provider, model, effort, fallback reason and reported usage. For a check show the host command and result. For a decision show the exact question, revision and consequences. A visible run-level action returns to the current decision even while inspecting older work. Follow live activity until the user selects another step or scrolls away. Offer a return-to-live control. Keep raw diagnostics secondary.

Use shared icon controls and text equivalents for state. On compact screens move between Runs, Execution and Details without shrinking the graph to fit. Provide a linear stage list with the same controls, keyboard traversal and screen-reader ordering. Preserve selection, draft, scroll and focus across resizing, folding and Back. Never move focus when a worker finishes.

## Implementation and verification plan

### 1. Test the layout and recording model together

Use a read-only Full Review fixture immediately. Existing batches reveal parallel work without changing the runtime. Render the same run at laptop and phone sizes, including a long lens name, an unavailable result, a disputed finding and a branch that finishes while another is selected. Validate a reviewer can trace one finding to its evidence and back. This layout experiment can run alongside the Feature work below. It is not a separate release.

For the first complete workflow, use a gated Feature with a plan decision, two attempts at one slice, verification and local review. Disconnect between attempts, then restart at a decision. Compare what the current host can replay with what the inspector needs.

- Define a typed Rust projection with host and run identity, stable stage and attempt IDs, parent and dependency edges, sequence, state, timestamps, decision and evidence references. Keep the visual model independent of transport JSON. Use existing snapshots for the initial graph and for older hosts.
- Preserve transitions that snapshots overwrite. Record stage starts, completions, failures, retries and decisions at existing durable write boundaries. Link worker reservations and results to their stage and attempt. Save a small event with the corresponding state change in the same transaction. Never record new copies of prompts, credentials, file contents or raw provider streams.
- Use a read cursor for observable changes, including usage updates. Keep the existing mutation revision as the authority for approvals. An observation must neither invalidate a valid decision nor make an outdated approval valid. Reconnect from the last cursor, deduplicate repeated updates and fetch a new snapshot on store replacement or a missing range.
- Use compact summaries, paged attempts and lazy evidence reads. Bound retained detail by the existing run lifecycle. Preserve waiting decisions. Never guess elapsed time, usage or earlier attempts for a legacy run. Hidden or unsupported detail should be explicit.
- Expose richer reads behind an additive capability. Current hosts keep snapshot inspection and current controls. Older workflow-only hosts retain supported features. A terminal-only host must retain access to Flock.

**Exit check** - the same two attempts survive a restart and out-of-order delivery. A short completed check is visible even if no client saw it running. Usage can update during an unchanged decision revision. No extra provider call is made for visualization.

### 2. Ship one working path through the workspace

- Register Trails in workspace navigation, history, resume, shortcuts, palette and mobile Back. Replace assumptions of a four-item grid with navigation driven by the available destinations. Check narrow scrolling and reachability at 256 points. Keep Today and existing shortcuts intact.
- Extract shared host requests, selection and action handling from the current dialog. Retain quick launch, profile editing, history and custom program authoring. After launch, offer the live run without forcing a context switch out of Chat. Show a waiting count that counts decisions once.
- Open a gated Feature from Flock, inspect the approved scope and role limits, revise or approve its plan, inspect a failed check and its retry, and open the exact local review. Back returns to the previous stage. Reuse existing confirmation, cancellation, receipt, stale-owner and retry rules. Do not introduce generic step reruns.
- Deliver the three-pane layout, compact drill-down and linear alternative together. Verify keyboard-only use, touch, focus restoration and reduced motion. Use shared controls and update DESIGN.md with the new workspace conventions.

**Exit check** - a user can answer what is running, what failed and what needs approval using the workspace alone. A second client cannot approve a stale plan. Closing Trails leaves execution running. The originating conversation and its draft survive the round trip.

### 3. Add the other execution shapes

| Run | Show | Prove |
| --- | --- | --- |
| Review | Pinned comparison, concurrent reviewer branches, audit, disputed findings, report and draft preparation | Partial results and disabled stages stay distinct. Replays cannot post. A pending draft still requires confirmation. |
| Custom JavaScript | Actual batches and emitted calls, decisions and reused steps | New branches appear as discovered. Do not infer dependencies from timestamps or expose writable native roles. |
| Epic | Research, proposed wave, wave decision, active child Features, human gates and delivery | Drill into a child and return to the same wave. Replenished slots, held stories, stale approvals and interrupted delivery remain legible. Count child usage once. |

Reconcile links with host-qualified identities and pinned revisions. Local Review currently opens only on the primary host. Keep the existing explanation when a review belongs to a different host and never substitute a similarly named local review. A missing or foreign destination should explain why it cannot open. Offer an originating conversation only when one exists. Headless workers do not automatically have an interactive terminal. Keep story dependency editing and PR inspection in their existing workspaces.

### 4. Harden, rename and roll out

- Filter and page on the host before combining lists. Test equal run IDs on two hosts, a slow secondary host, lost authorization and a removed host. Ignore stale responses after selection or connection changes. Suspend detail polling when hidden. Do not fetch each child report to build an Epic overview.
- Add discovery and retired-command tests for both providers, with attachments, malformed drafts, existing personal commands and old host capabilities. Update the embedded instructions, hooks where needed, README, DESIGN.md and VERIFICATION.md together. Verify embedded skills against source.
- Exercise a busy graph, long histories and repeated reconnects. Inspect rendered desktop, narrow, folded and touch layouts. Check all five workspace destinations, terminal focus and workspace restoration after application restart.
- Extend the existing disposable Flock, Chat, Epic and workflows proofs. Run the locked server workspace and client suites, Android checks and reviewed visual comparisons. Include a long-lived pending plan with expired launch previews, one successful continuation and a rejected duplicate. Verify the new client against the previous host and the previous client against the new host.

## Code map and boundaries

| Concern | Starting points |
| --- | --- |
| Workspace lifecycle and sizing | `src/ui.rs`, `src/command_ui/navigation.rs`, `src/command_ui/navigation/history.rs`, `src/epic_ui.rs` |
| Shared commands and existing approval UI | `src/server_api/flock.rs`, `src/server_api/workflows.rs`, `src/workflows_ui.rs`, `src/workflows_ui/flock/` |
| Read model, history and notifications | `server/src/workflows/library.rs`, `server/src/workflows/flock/activity.rs`, `src/workflows_ui/activity.rs` |
| Actual execution and usage | `server/src/workflows/feature.rs`, `feature/build.rs`, `feature/gate.rs`, `flock/budget.rs`, `flock/provider.rs`, `epic/scheduler.rs`, `engine.rs` under `server/src/workflows/` |

Keep the current notification feed dedicated to attention changes. Use the separate read cursor for execution history. The existing worker groups usage by role and provider. Per-attempt inspection needs explicit attribution. The workflow client currently decodes at most 3 MiB per response, so the first milestone must prove bounded reads before the graph expands to Epic scale.

Defer cross-run benchmarking, profile recommendations, a visual workflow builder, arbitrary stage replay and a new project-management model. These can be evaluated after the live workspace is useful.
