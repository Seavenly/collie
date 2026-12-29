# Trails - native Review, Feature and Epic

The entry point is `/trails`. The baseline is Collie commit
`b335817` and the three Claude commands under `config/claude/commands`
in dotfiles at `524de26a`, including their workflow bodies, scripts and
agent instructions. Use those files as behavior references and test oracles.
Keep installed dotfiles, provider defaults and personal data out of the distribution.

Review also follows the stage-boundary fixes in dotfiles `1514eb3c`.
Flock uses a typed ledger, server-owned claim digests and the immutable
auditor result. Its renderer accepts structured text only. Keep the
offline paired controls in VERIFICATION.md separate from live evaluations.

## First trial

Update the client and task host together. Open a tracked Claude
Code or Codex task in Collie Chat. Type `/trails help` and switch between
Review, Feature and Epic to see examples. Commands open locally. A
terminal's provider-specific slash menu can differ. Older hosts retain
the original Workflows view.

1. Open **Library → New profile**. Choose the allowed providers and
   enter a model and effort for the reviewer. Use `opus-latest` or
   `astra-latest` to follow each family's newest release. **Use
   reviewer settings for every role** fills in the rest. Adjust individual
   roles as needed. If your profile requires an independent provider,
   assign the auditor to the other allowed provider.
2. Under **Limits**, check the review, feature and epic budgets, provider
   caps and parallelism. An Epic spends from the parent budget for
   research and child builds. Pick a server or repository default under
   **Defaults** so runs need no `--profile`.
3. Profiles belong to one Collie server, so a work host and a personal
   host each keep their own default. A profile selects routes. The
   host's existing CLI logins determine the accounts. Preview shows the
   release each `FAMILY-latest` name resolved.
4. Try the commands below on a small trusted project. A review can
   share PR evidence with the selected providers. A Feature can run
   repository commands with your account's access. Start Epic with a
   dry run. Check Jira write options and each remote operation separately.
5. Reopen waiting work in **History**. Copy the run ID under **Execution
   details** for `/trail-feature --review-only feature-ID`. A preview
   expires. An approved plan waiting for a decision persists across
   disconnects and restarts.

## User experience

| Collie Chat command | First screen |
| --- | --- |
| `/trails` | Runs, execution stages and details |
| `/collie-workflows` | Run, Library and History, including active and waiting runs |
| `/trail-review acme/widget#42 --depth full` | Pinned comparison, scope, reviewer and auditor assignments, call estimate and draft policy |
| `/trail-feature --story DEV-42 --gated` | Brief with missing acceptance criteria, repository, base, verification and plan approval |
| `/trail-epic DEV-10 --dry-run` | Existing Epic graph with proposed wave, blocked work, drift and reasons for deferral |

Keep the original Claude commands and Review shortcuts available for
side-by-side trials. Keep `/collie-workflows` for the dialog, the existing
`collie-hq workflow` API, SQLite history, stored programs and profile IDs.
Use Trails in navigation and search, with Workflows as a search term.
Only expose commands supported by the selected task host.

In Collie Chat, route completion selection and direct text submission
through one local parser before sending anything to a provider. Test
paste, keyboard, touch, quoted arguments, cancellation, retry, multiple
hosts, attachments and name collisions. Preserve the original input on
a validation failure. Leave unrelated commands alone. Keep native Chat
commands distinct from provider terminal discovery. Supply managed Claude
and Codex conversations with the same Collie-owned instructions and CLI
contracts, with no global install. Verify fresh and resumed launches.

## Command compatibility

All three launch commands accept `--profile NAME`. Choose provider, model and
effort in the execution profile. Feature and Epic use the reviewer route
for an unset worker role. Phase overrides address numbered JavaScript
batches. Each native worker uses its named role across retries. A host
can run up to six model workers at once. An Epic counts its own research
and every child call. Limits bound attempts, including retries, across
restores. Set dedicated Feature and Epic limits for larger plans.

| Original option | Trails behavior |
| --- | --- |
| Review number and `--repo` | Use `owner/repo#42`, or a number with the repository. A bare number uses the task checkout's origin. |
| `--depth`, `--focus`, `--urgency`, `--max-comments`, `--lenses` | Controls the pinned review, findings and draft. Quick and Full use the host's selected roles. |
| `--prepare-draft`, `--page`, `--no-ledger`, `--no-page-check` | Prepare a private report and optional local draft. GitHub creation requires confirmation. |
| `--no-codex` | Compatibility switch for skipping the audit and page check. It does not change the profile's provider. To avoid Codex use a Claude-only profile. |
| `--since-last-review`, `--at-base`, `--at-head` | Require a verifiable comparison. Missing delta history stops preview. Frozen replays cannot post. |
| Feature goal, `--story`, `--repo`, `--base`, `--context`, `--verify` | Edit the brief and review executable checks. Ticket commands are suggestions. Use `--jira` to opt in to story updates. |
| `--gated`, `--grill`, `--max-retries`, `--max-fix-rounds` | Plan approval, interview and bounded recovery. Resume an unfinished Feature from its run. |
| `--review-only feature-ID` | Open the existing native run. Add reviewer constraints before selecting Review again. |
| Feature or Epic `--codex`, Epic `--codex-effort` | Require the corresponding final reviewer route in the selected profile. A mismatch stops preview. |
| Epic key, `--repo`, `--only`, `--skip`, `--concurrency`, `--stack`, `--dry-run` | Calculate graph eligibility and preview the wave. Dry runs cannot launch work. |
| `--unattended` | Refill eligible slots without a wave approval. Human gates and remote delivery remain explicit. Use `--jira-updates` to opt in to Jira writes. |
| `--integrate`, `--refresh`, `--done KEY`, `--finish` | Reopen the active epic by key. An explicit `--repo` must match. The existing run keeps its approved profile and settings. Confirm each write. |

## Implementation and acceptance criteria

The sections below describe the behavior each port targets. The
[verification guide](../VERIFICATION.md#trails-and-built-in-workflows)
contains the runnable checks and their prerequisites.

### 1. Freeze behavior and extend the host

The current profile limits are 32 calls, six parallel workers and one
hour. Workers return review-shaped data and the decision bridge supports
one yes/no verification. Restart marks active work interrupted. Give
long-lived controllers durable checkpoints and typed stage results.
Keep bounded attempts and a visible parent budget across resumptions.

- Inventory every flag, default, output, failure and resume rule of the
  three originals. Map each to a native control, profile choice or documented
  incompatibility before claiming parity. Capture sanitized fixtures for a
  known PR, a small feature and a branching epic. Never copy private cases.
- Keep JavaScript for bounded coordination and user-authored analysis.
  Rust owns durable transitions, worktrees, verification, commits, approvals
  and external writes. Built-in Feature and Epic request typed operations.
  Existing custom programs retain read-only access. Test that an authored
  script cannot acquire a builder or perform a write by naming a role.
- Extend the profile editor and worker adapters with planner, researcher,
  builder and review roles as needed. Resolve provider, model and effort at
  preview, including the independent final reviewer. Express provider flags
  as explicit profile overrides, respect project restrictions and fail clearly
  if a required route is unavailable. Preview cumulative call and concurrency
  limits across children, retries and repairs. Never silently cross providers.
- Persist parent and child IDs, stage attempts, inputs, evidence, holds,
  owners, outputs and action receipts. Use one writer per worktree and one
  active controller per epic. Release worker capacity during human waits.
  Reconcile interrupted actions against actual Git and remote state before
  retrying. Show a recovery decision for ambiguous outcomes. Preserve
  long-lived epic state and referenced children beyond normal history cleanup.
- Test cancellation, restart and reattachment at each write boundary,
  concurrent launches, unavailable tools, quota exhaustion and old hosts.
  Show progress, evidence, costs where known and the next human action in
  Chat, Command and the relevant Review or Epic screen.

### 2. Review - finish both depths

Reuse the existing Quick and Full definitions, evidence snapshots, audit,
comparison and local report. Both depths have gaps against the original.

- Resolve PR number plus repo or full coordinates. Pin base, head,
  prior submitted review for delta, explicit revision replay, intent,
  threads, base rules, CI, file census and read-only checkout evidence.
  Distinguish unavailable evidence from a clean review. Preserve focus,
  selectable lenses, comment caps, urgency and audit options.
- Keep the low-call Quick path available. Add the original independent
  removed-behavior ledger and orientation where applicable at either
  depth, overview check, bounded correction and one recheck. Show the
  maximum calls before launch. Keep raw findings, exclusions, verified
  issues, disputes, audit misses, escalation and coverage by lens. Let the
  reviewer and auditor align disputed findings and record both positions
  for any they cannot settle. Let the reviewer move a finding cited off
  the changed lines, or confirm it concerns unchanged code. Only missing
  evidence or a failed core step makes a review incomplete. Worker
  caveats stay coverage notes.
- Derive Markdown, HTML and the native report from one editable finding
  set. Preserve legacy and current page behavior, report links and
  links to pinned lines. Re-render after a correction. Keep private
  evidence separate from author-facing comments. A failed renderer
  still leaves readable findings and blocks draft creation.
- Make the GitHub pending draft an explicit action. Apply urgency and
  comment limits to draft selection only. Resolve serious open disputes,
  verify an independent Quick audit, recheck head, anchor validity and
  existing pending reviews. Post findings about unchanged code in the body. Never
  overwrite a pending draft, post a replay or submit a review automatically.
- **Exit test** - Compare both implementations on identical pinned PRs
  with a known bug, a repair and a clean control. Score misses, false
  positives, disputed decisions, coverage, elapsed time and calls.
  Exercise head movement, missing CI, existing draft and interrupted
  draft creation on fixtures. Inspect the actual rendered report.

### 3. Feature - the critical path

- Accept free text or a Jira story, context files, repo, base and approved
  verification commands. Interview only for missing information, with an
  optional deeper interview. Record observable acceptance criteria and
  required proof, constraints and their origin, exclusions and deferred
  checks. Support plan-only, revision and approval before building.
- Create a unique branch and isolated worktree at a recorded base SHA.
  Record the install baseline. Stop on unexpected tracked changes.
  Keep host-owned verification configuration and evidence outside the
  builder's writable area. Support per-package focused tests, formatting,
  static checks, fresh full suites and approved verify-only work.
- Deliver one vertical slice first. Run a builder on either provider in
  the worktree, independently verify the diff and record the commit through
  the host. Detect branch, index, head and gate changes. Protect existing
  local work. Preserve the failing-test evidence across retries. Mark
  unchecked proof honestly. A broken runner is distinct from a failed test.
- Extend to ordered slices, bounded retries, repeated-failure short circuit,
  replanning, completeness and design review, independent final review,
  bounded repair rounds and a final gate audit against the exact reviewed
  head. Carry reviewer constraints into review-only reruns. Retain reports,
  notes, stage status, run statistics, unverified changes and residual risks.
- Register exactly one local tuicr review with the correct base and head.
  Review's registry currently handles local approval only for legacy
  entries. Define ownership for native reviews and test approval and
  reopening without an agent-flow controller.
  Label incomplete reviews explicitly. Preserve the worktree for review.
  Support authorized story updates with single-story attribution and no
  unintended Jira transitions. No automatic PR or story-branch push.
- **Exit test** - Build a disposable repository from failing test to local
  review with each provider and a mixed profile. Interrupt before and
  after commit, retry a stuck slice and rerun review only. Verify no
  duplicate commits, lost edits, false approvals or duplicate inbox rows.

### 4. Epic - drive Feature through the existing Epic workspace

- Reuse the Epic readers, graph, Jira and GitHub evidence, Review links
  and navigation. Keep legacy runs readable. Define one authoritative
  writer for native runs and reconcile external evidence on resume.
  Share eligibility rules from `server/src/epics/model.rs` between
  preview and dispatch. Dry-run must be side-effect free. Detect cycles
  and conflicting owners.
- Resolve filters, rank, downstream dependencies, labels, concurrency
  and overlap. Research ready stories in parallel, show proposed briefs
  and live-on-merge implications, then approve or edit a wave together.
  Reserve each story before starting its Feature child. Fill slots as
  work finishes. Defer contradictory assumptions in unattended mode.
- Separate built, agent-approved, human-reviewed, landed and human Done.
  Stack only on eligible clean blockers. Keep human gates closed until
  explicitly completed. Support continuation of unfinished slices,
  review-only recovery, provider interruption and escalation to a human.
  Continue independent stories. Queue Jira updates across outages.
- On main, observe owner-led PR merges including squash merges. On a
  named integration branch, support setup, drift, refresh review and
  explicit batch approval of exact heads and outstanding obligations.
  Verify candidate trees in dependency order, record receipts and
  fast-forward only if the approved remote tip still matches. Preserve
  conflicts for repair. Unattended mode never integrates or refreshes.
- Publish authorized status changes once. Produce a resumable summary,
  review and landing order, follow-ups, remaining human actions, cleanup
  candidates and final integration changes outside individual stories.
- **Exit test** - Use a disposable remote and Jira fixture with a dependency
  diamond, overlap, a human gate, a stuck child, a squash merge and a
  moving integration tip. Restart mid-wave and mid-integration. Verify
  no double launch, premature unblock, duplicate update or lost approval.

## Verification boundaries

The disposable checks use real Git worktrees, local remotes, server
processes and a rendered Collie client. Scripted provider, GitHub and
Jira responses exercise previews, usage accounting, decisions and
interrupted delivery. They do not measure provider quality, live
entitlements, organization-specific policies or actual remote latency.

For a work-machine comparison, use the same pinned PR revisions,
Feature base, or Epic filters on each side. Compare review evidence and
draft comments, acceptance coverage and verification results, or wave
order and deferrals. Record the active profile and provider usage with
the result. Avoid approving the same external operation twice.
