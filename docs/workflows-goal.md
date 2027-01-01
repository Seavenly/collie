# Built-in Collie workflows

Implementation record · 27 December 2026

## Active goal

Deliver W0 through W8 as an opt-in Collie feature. Keep the existing
launch paths, credentials, user settings and review defaults. The initial
offline demonstration was a checkpoint. A checked item below means its
implementation and local evidence are present. An open item can contain
implemented parts with outstanding verification or a remaining design gap.

## What is available in this checkout

| Stage | Evidence and remaining work |
| --- | --- |
| W0 | The checked-in patch fixtures exercise an inverted permission check, its repair, a comment-only control and hostile head instructions. The harness uses temporary executables and state. It does not create a separate Git history. Linux resume checks the supervisor's group, executable, parent and ancestry after checking open transcripts. Concurrent Archive and Today with a real active worker still need dedicated verification. |
| W1 | The service owns a single scheduler lease and SQLite admission. Authenticated HTTP and local CLI use the same handler. The event handshake advertises v1. Attention carries a small count and title per owner. Details use revision polling. Steps show reported input and output tokens when available. Run-wide and per-provider caps are enforced. Shared typed operation DTOs remain open. |
| W2 | Quick Review and its fresh audit share the bounded process runner. Rust checks schema, finding identity, severity changes, disputes and misses. The offline practice worker runs inside the server binary. Separate executable fixtures exercise real adapter arguments and artifact parsing. |
| W3 | The connected Rune proof drives the actual client, server, cancel, linked retry, dialog close, reopen and pinned-line inspection. The width captures use CPU rendering. The Android ARM64 client passed a release-mode compile check. Android device interaction, simultaneous physical clients and an actual older server remain unverified. |
| W4 | Live read-only Codex reviewed a synthetic anonymous-access regression and retained it at audit. Both gpt-6-luna high calls on rust-lang/cargo#17820 completed at head 034e1c4c137d7c2e600c7c00b096dd24d9fc7955. Missing CI and base rules caused an incomplete result. No comments, drafts or human edits. No reliable token or elapsed-time comparison was recorded. Evidence is bounded GitHub API data. There is no general file-reading tool. |
| W5 | Work, Personal and Mixed fixtures use the same Full Review. Native profile editing, copy, defaults, allowed providers, limits and fresh preview are available. CLI authentication and model availability can still fail at execution. Live Claude-only and mixed Quick Review completed all four model calls on the same synthetic evidence. Full Review has only been exercised with simulated providers. |
| W6 | Both provider hook fixtures check the embedded instructions. Chat offers a local command. Claude gets a launch-scoped plugin on fresh and resumed managed launches. Codex uses hook guidance and Chat. Discovery in a separate App Server does not establish native discovery in the running TUI. No global installation or dotfile edits. |
| W7 | The eleven-call script combines five lenses and a behavior ledger, critique, verification, audit, explanation and correction. The inspector offers a branch view and an expandable step list. An explicit retry reuses unchanged valid siblings and invalidates later batches. Explicit dependency edges beyond batch order, separately revisioned pages and notes, urgency controls and a paired benchmark against the original workflow remain open. |
| W8 | The v1 API supports one-off and saved programs, supplied JSON or pinned PR evidence, bounded parallelism, named artifacts and one typed verification choice. The inbox requires a tracked conversation. The harness covers undeclared roles, forged requests, excessive fan-out, runaway CPU and allocation, positive and negative responses, cancellation and storage. Execution of generated code is limited to Linux x86-64 and arm64 with the required syscall support. Only x86-64 has been exercised here. |

### Inspector and runtime polish

A task with an active workflow opens its run by ID. The inspector groups
parallel branches by phase and keeps the step list available for details.
It shows queue state, elapsed time, instructions, bounded inputs, results
and token totals by provider and model. Larger step data is represented
by its digest. Practice and reused work add no new usage. A missing counter
stays unknown. Limits cover calls and time, with no currency or token cap.

Profiles can inherit selected routes while retaining local budgets and
allowed providers. Project restrictions still apply to an explicit choice.
One-off previews keep the draft available on Back. Save from a result to
capture its exact source. The library keeps the current version and up to
eight older versions. Both Chat fixtures preview and run a script without
model calls, then save it. Separate tests start tracked Claude Code and
Codex sessions with the opposite provider as worker.

The server checks repository identity and pins the delta ancestor before
approval. Missing CI, incomplete evidence and unanchored results affect
completion. Full review flags locations from reviewers and the critic
that disappear before the audit. A merge or a moved line may explain one.
This check compares locations and cannot establish semantic equivalence
or distinguish different issues reported at the same line.

### Native plans, provider policy and evaluation

The independent review identified stale task ownership, trusting a
preexisting plugin tree, anchoring delta findings against the full patch
alone, quarantining valid records after database errors and misleading
progress counts. The server now checks the latest session at admission
and dispatch, verifies the plugin tree and contents, requires delta
anchors, distinguishes database errors during recovery and projects
actual completed and running steps. The client discards old connection
responses and retries transient progress reads with bounded backoff.

A managed agent can submit a description and source through propose.
The server retains a single-use plan for 15 minutes. The CLI returns
pending status and declines proposal starts. The authenticated client
can start or dismiss the exact plan. Other authorized preview and start
commands remain available for compatibility. This is a user interaction
boundary within a trusted host, with no isolation from a process with direct
access to the server state. Workers have no general checkout reader.

Search uses bounded pages and preserves the query and filter across
Back, Older and Newer. A partial index keeps active runs first without
reading every stored report. The completion
feed uses a per-host cursor and emits in-app notices for newly completed
background runs. The first connection establishes a baseline.
The client can resume across a disconnect within one app session.
A replaced store or an out-of-range cursor starts a new baseline. Check
History after an app restart or to see more than eight missed notices. The server projects
totals from recorded terminal events and stores frozen evidence for
built-in reviews separately from public progress and inspect responses.

Fallback is decided before approval. A profile must opt in, the source
account must show a current exhausted window and both the selected
profile and project must allow the destination. Each provider adapter
marks account-wide windows explicitly. A label alone never authorizes a
switch. Model windows and monthly spend meters remain informational. Do not infer quota
refusal from a CLI exit status. The phase number is the synchronous
worker batch, independent of the script's display labels. Current
profiles, program bodies and call budgets remain separate.

### Launch and recovery

Run, Library and History separate the next launch from persistent host
settings and old results. Practice examples require no provider access.
The profile editor separates role assignments, limits, overrides and
defaults. Saving a program or previewing a custom run parses its body
in the same restricted QuickJS process used by the runtime. Syntax
checks never invoke workers or evaluate the supplied function body.
Programs must return JSON synchronously. A returned Promise or a missing
return fails with a short program diagnostic. Comparison groups findings
by file and line, ignoring local IDs and ordering while preserving duplicate
findings and differences in evidence, severity and audit decisions.

Every preview has a distinct receipt. A successful start consumes it in
the admission transaction. A retry with the exact same request and key
returns the original run. Changing a proposal's profile replaces the
receipt, even when returning to the first profile. The host preserves
source, scope, pinned evidence and deadline. Cleanup expires pending
invitations and retains links to approved runs until the runs age out.
The program editor can save the original source of a historical run as
a copy. A comparison rerun keeps the frozen evidence.

### Local checks

In the isolated workflow checkout, the locked server workspace passed
142 tests with 3 ignored. The client library passed 283 with 24 ignored. The disposable Review and Collie Server session
suites passed 52 and 86 checks respectively, including archive and resume
for both providers. The workflow harness exercised the connected dialog, defect and repair,
forced service death, prior-run reuse, a one-call Claude cap, simulated
token counters and rejection before dispatch. The investigation example
discovered two areas, checked both, verified only the positive result and
returned the same report after switching profiles. Both embedded skill
commands matched their source files byte for byte. The Chat proof selected
the local command for both providers and confirmed the draft and outbox
were empty afterward. The client renders at 390, 600 and 1100 points.
The phone proof demonstrates narrow layout on a desktop renderer.
An isolated launch captured the plugin path only inside a managed Claude
session. Claude's local plugin validator passed with metadata warnings.
Directory publication would require a README and license. This private
plugin is only intended for Collie-managed launches.

### Restart and history checks

Nine timed checks used disposable host state, simulated GitHub responses
and simulated provider executables. Each pair started with two proposals
and a fresh exhausted account window. One proposal ran on the opted-in
alternate route. After five minutes and a host restart, the second
required a fresh preview. After 15 minutes and another restart, unused
previews had expired and both approved links still opened the right runs.
The reconnect cursor delivered the missed completion once per pair.

The 18 Quick and Full runs made 108 simulated calls, 56 to Claude Code
and 52 to Codex. Logged providers and models matched the plans. The checks
covered both fallback directions, mixed profiles and phase overrides.
Each pair retained the same evidence and produced matching fixture
findings. Changing a named program while its proposal was pending blocked
both approval and a profile change. The final database integrity check
passed with 18 completion events and no pending proposals. These checks
exercise routing and recovery. They do not measure model quality or cost.
The regular harness ages the quota observation directly to test both
directions without waiting five minutes.

After restarting the same service, 85 polls over seven minutes returned
stable history and usage totals. The completion cursor produced no
duplicates and the worker log stayed unchanged. A separate usage-history
startup logged `table state already exists`. Both SQLite integrity checks
passed. The startup warning remains unresolved. One earlier server run
also failed the adoption fallback-title check. It passed in isolation
and in the subsequent workspace run.

A disposable history check loaded 1,200 synthetic completed reviews with
64,000 bytes of filler per result, plus 1,200 completion events split
between two profiles. The client API returned all results in 24 pages
and all events in 30 pages with no omissions or duplicates. A mixed-case
profile search returned 600 results. Both profiles' 30-day totals matched
the input, including when a search matched nothing. On this Linux host
the median of five local requests was 4.5 ms for the home list, 11 ms
for the first history page and 84 ms for a text search with no matches.
Text searches can still scan the whole history. These measurements
include the local HTTP round trip and exclude rendering.

### Runtime limits and recovery

The server uses the existing process group guard and a per-worker
supervisor. A failed model call consumes a slot. A retry starts a new
run. Unchanged valid siblings can be reused and all later batches are
invalidated after the first changed branch. Reuse conservatively counts
against the new run's call limits. A single scheduler admits up to
eight resident runs with six concurrent workers across them. A verification
wait occupies a run slot and releases the workers. A corrupt row is isolated
during recovery. The scheduler retries transient service failures.
An open detail view polls by revision. An unchanged reply omits source
and evidence. Offline history remains in the host's SQLite database.

### Live Claude Code comparison · 27 December 2026

Two Quick Reviews used disposable server state and a simulated GitHub
response. Both saw the same one-line Rust change from `signed_in` to
`!signed_in` in `auth.rs`, with a base rule forbidding anonymous access
and a stated intent to preserve behavior. The evidence digests matched.
Claude Code 2.1.318 used the `sonnet` alias at medium effort. The mixed
profile used `gpt-6-luna` at high effort for the audit.

| Reviewer | Fresh auditor | Elapsed | Result |
| --- | --- | --- | --- |
| Claude | Claude | 10 s | Kept critical and requested escalation |
| Claude | Codex | 13 s | Lowered critical to important and requested escalation |

Both auditors confirmed the access inversion at line 1. Codex found the
resource's sensitivity unspecified. Under the rubric, important is the
better supported tier until the likely harm is established. Both reports
retained the finding and marked coverage incomplete because the fixture
omitted tests, CI and callers. All four calls returned structured results
and usage counters. The test made no GitHub calls and saved no permanent
profiles. This single case does not establish a general quality ranking.

### Runtime choice

QuickJS through rquickjs 0.15 builds in the locked Rust workspace and
runs in a separate process. The v1 host API is synchronous inside the VM.
Rust runs parallel requests asynchronously, keeps the durable state and
revalidates each request. This keeps promise scheduling, provider policy
and credentials out of authored scripts. There is no Node dependency.
The Linux child closes inherited descriptors, clears the environment,
sets memory and CPU limits and installs a syscall allowlist before
evaluating code. Unsupported platforms reject custom programs. A direct
Boa benchmark, macOS packaging and an independent containment review
remain outstanding. Do not assume production parity from the fixtures.

See [verification commands](../VERIFICATION.md#built-in-workflows),
[operator instructions](../README.md#workflows) and the
[embedded skill](../skills/workflow/SKILL.md).

## Intended experience

A developer in a Codex conversation selects Quick Review, chooses Work and sees the exact routes before starting. The task shows preparation, review and audit as they happen. The developer can keep working, reopen the task on a phone, inspect evidence for a disputed finding and return to the same diff. Running the same definition under Personal can move the auditor to Claude. The conversation provider stays unchanged.

Later, either assistant can propose a one-off workflow that discovers subsystems, reviews them concurrently and verifies only the ones with findings. Collie shows the proposed code, permitted capabilities, routes and spending limits. The user can inspect the live branches and save the exact successful revision to run again. The definition follows the user-selected profile at the next launch.

## Ownership and limits

- **Collie Server** owns each run on the task host. Use the existing Rust service, Tokio, local storage, authenticated transport and event stream. Closing a client has no effect on scheduling. Keep graph execution independent of snapshot reads. Use one host-scoped run ID, an optional originating task and one report owner. Never invent a session for a standalone run. Workers never create Rex sessions or independent inbox identities.
- **Workflow code** describes order, branching, data and roles. Rust resolves routes, runs subprocesses, validates results, records progress and authorizes effects. Built-in review preparation and rendering are typed Rust operations. Scripted workflows cannot invoke arbitrary server commands.
- **Clients** share one task detail view for Command, Chat and Review. Start with a compact live phase list and expandable branches. Show a larger graph when fan-out warrants it. Keep Epic for story dependencies. A workflow step never becomes an Epic story merely to display progress.
- **Distribution** ships versioned definitions, instructions and fixtures with Collie. Use sanitized synthetic examples. Consult the existing review-flow command, workflow, personas, retro ledger and evaluator as behavioral references. Exclude private cases, real PR contents, secrets, personal defaults and machine-local paths. No installed dotfiles, Node, external workflow service or global plugin installation required.
- **Scope** covers Claude Code and Codex CLI. Keep workflow routing separate from Collie's server connection profile, terminal provider, existing turn briefs and personal login state. A routing profile does not switch accounts. Do not add a general provider registry, arbitrary shell steps, visual editor, cross-host scheduler, code-writing workers, automatic merges or public GitHub submissions.

## Routing contract

The server stores named workflow profiles scoped to its host. A profile maps each logical role to an exact provider, model and effort plus allowed providers and hard limits. Resolve an explicit permitted selection, then a project default, then a server default. Show the source of the selection. If none applies, ask for setup. A project restriction always wins over a broader profile. A checkout cannot grant itself permission by editing a file. Use the existing project identity and server-side settings. Store no login secrets.

| Role | Work example | Personal example |
| --- | --- | --- |
| Reviewer | Codex | Claude Code |
| Critic | Codex | Claude Code |
| Verifier | Codex | Claude Code |
| Auditor | Codex, fresh invocation | Codex, fresh invocation |
| Explainer | Codex | Claude Code |

These examples are editable choices. Each cell also needs a supported model and effort chosen in Settings. W3 needs reviewer and auditor only. An all-Claude profile must also work when the selected workflow permits same-provider verification.

1. A workflow declares the roles and output contracts it can request. The resolution preview lists routes, evidence access, provider diversity, maximum calls, elapsed time and concurrency. For dynamic fan-out display an upper bound. Reject unknown roles, unavailable providers, unsupported effort and incompatible schemas before dispatch. Never silently relax effort or route to another provider.
2. Revalidate the preview at launch. Pin the definition, prompt versions, input snapshot, selected profile revision, resolved routes and limits. A conflicting settings update requires a refreshed preview. Edits affect future runs. Recheck revocations before every dispatch. Pause or stop if access is withdrawn. A retry consumes budget under the same plan. Changing routes creates a new linked run.
3. Reserve each attempt atomically against run and provider caps before spawning. Bound parallelism on the host too. Count retries and failed spawns conservatively. Report provider-reported tokens and usage when available. Show unknown for missing data. Call limits and timeouts cannot guarantee a monetary or subscription quota. Do not try to infer account switching from remaining usage.
4. Keep independent context and cross-provider verification distinct. Mark the actual assurance on the report. A different-provider requirement fails preflight with a single-provider profile. A preference may use the same provider only when the preview says so. Refusals, rate limits and missing credentials are visible failures. No automatic provider fallback.

## Run contract

Use one versioned, typed API for native UI actions and agent commands. Proposed operations are preview, start, inspect, watch, cancel and retry. The server binds every operation to the authenticated host and task association and checks current ownership. Treat selectors provided by agents as untrusted. Workers cannot call back into the coordinator.

| Record | Minimum durable facts |
| --- | --- |
| Definition revision | Immutable source, origin, API version, declared roles, schemas and capability bounds |
| Run | ID, optional owner task, request key, input identity, definition and routing snapshots, status, limits and current revision |
| Step attempt | Stable logical key, parent and dependencies, attempt number, route, state, timestamps, usage, result or typed error |
| Artifact | Owning run, producer attempt, kind, size, digest and private storage handle |

Use a separate server-local workflows.sqlite3 under the state root with one writer, versioned migrations and owner-only artifact storage. The main attention database requires an exact schema version. Retain optional task references without cross-database transactions. Make a unique request key return the original run for an identical retry and conflict on different input. A deliberate rerun gets a new key. Persist admission before spawning. Commit result metadata and progress together after atomic artifact writes. Reject stale results after stop, retry or owner change. Keep a small revisioned summary in task updates, serve details on demand and resync from a snapshot after gaps. Cap output sizes, event rates, artifact retention and log exposure. Never stream raw prompts, credentials or full provider transcripts through the global snapshot.

Use queued, running, waiting, cancelling and terminal states. Distinguish success, incomplete coverage, failure, cancellation and interruption. A terminal run cannot become successful because a late worker returned. On server restart retain completed evidence and mark unresolved work interrupted. Require explicit retry after confirming prior workers stopped. Never infer safe replay from a missing PID. No automatic rerun of a potentially billed operation. Start with rerunning the entire read-only review on explicit request. Add selective step retry only once dependencies and invalidation are proven.

## Implementation sequence

The file locations below are starting points, subject to the current checkout. Keep changes small enough to verify and revert independently. Finish each user-visible path before expanding the API.

### W0 - Pin behavior and identify integration hazards

- [ ] Add a disposable synthetic Git repository and fixture PR with a real defect, repaired revision, clean control, stale anchor, misleading head instructions, base rules, changed-file census and prior comments. Record the expected finding IDs, severity, coverage gaps, decisions and escalation. Include hostile Markdown, paths and oversized output. No private replay data.
- [ ] Add fake provider executables and invocation logs under disposable state. Capture redacted args, model, effort, working directory, tool availability, start count, result and cleanup. Support blocking, malformed output, partial streams, a lingering descendant and an unavailable route. Make the forbidden provider fail the test on invocation. Isolate unrelated background features in this fixture.
- [ ] Exercise concurrent Archive and Today resume with a long ephemeral worker. Inspect server/src/launch/resume/process.rs. An ephemeral process without a distinct transcript can make the Linux ownership check ambiguous. Record baseline behavior and prove any exemption by positive server-owned process identity and lifecycle. Preserve refusal for genuine ambiguity, reused PIDs and matching live transcripts. Never trust a command name alone.
- [ ] Compare embedded QuickJS via rquickjs and Boa with one tiny asynchronous role call. Check locked Rust compatibility, supported server targets, licenses, interrupting a tight loop, memory bounds, promise handling and package footprint. Record a short decision. Choose one engine. If neither passes for packaged scripts, use a fixed Rust sequence to finish W3 and record the limitation. Do not expand into a language project.

**Exit** - reproducible fixtures with no credentials and a written engine choice or documented fallback. The quick-review acceptance cases are executable before building a general scheduler.

### W1 - One run, one role, one accountable owner

- [ ] Add server/src/workflows and shared DTOs under server/protocol/src. Register service startup and authenticated routes in server/src/lib.rs. Follow existing command dispatch and event delivery. Start recovery once with the service, independently of server/src/runtime.rs snapshot ticks. Expose a capability/version flag. Older clients ignore optional data. New clients hide unsupported controls on older servers.
- [x] Implement the store, run revision and idempotent admission described above. Restrict the first API to the packaged fixture and declared roles. Implement profile validation with two synthetic Codex-only profiles that use distinct model and effort pairs and no configured Claude route. Resolve settings again at launch to reject stale previews.
- [x] Build a Codex adapter around the bounded process patterns in server/src/provider.rs and server/src/terminal/hooks/briefs/writer.rs. Use explicit model and effort, ephemeral execution, a strict result schema, trusted working directory, sanitized environment and bounded stdin. Supply the fixture evidence as data. Disable tools for this fixture. Parse the final artifact independently of process exit. Use stage transitions for live progress even if output is buffered.
- [ ] Verify stop before dispatch, stop during execution, stale output, concurrent duplicate requests, shutdown, abrupt server death and restart. Use a supervisor or equivalent lifecycle mechanism that observes parent loss. Group cleanup on normal Rust drop alone cannot cover abrupt termination. If settlement is unknown, display interrupted and prevent unsafe retry. Confirm no surviving descendants before claiming cancellation.

**Exit** - a single validated attempt survives client disconnection, produces one result and cannot be double-started. A missing or revoked route starts no replacement process.

### W2 - Execute packaged Quick Review

- [x] Ship one trusted versioned definition, review instructions and schemas with the server. Prefer an embedded script calling a narrow typed Rust interface for phase and agent requests. For the first goal enforce two total starts, one at a time, a per-step deadline and a bounded result size. Repeating a partial workflow requires a new explicit run. Load only packaged code in this milestone. Keep the coordinator independent of the VM so every request passes the same policy checks.
- [x] Pin synthetic base and head, prepare the brief from base rules and candidate evidence, then run a single reviewer across security, correctness, design, tests and observability. Include the original researcher evidence standards, declared-intent rules and critical/important threshold. Distinguish missing coverage from no findings.
- [x] Run a fresh auditor even when the reviewer reports zero findings. On reviewer failure stop. Validate one audit verdict per known finding, reject missing, unknown or duplicate IDs and preserve original severity and evidence. Support keep, down-tier, strengthen and contested findings. Preserve up to three auditor-only misses separately. A missing audit leaves an incomplete review. Surface escalation for critical findings and high-risk changes.
- [ ] Rust owns the final finding set, posture calculation and local report. Render safe native content with file anchors against the pinned diff. Confine all writes to run storage. Ensure the fixture cannot publish, replace a live report or create a draft. Exercise invalid JSON, schema mismatch, empty findings with a missed issue, contested severity and partial coverage.

**Exit** - deterministic fake runs use exactly two Codex calls on the happy path, including the clean control. No invocation of Claude, GitHub or user scripts. The repaired revision removes the original defect. A failed audit cannot display a clean verdict.

### W3 - Native demonstration and first stopping point

- [x] Add a gated entry in the existing Review launch surface and a disposable demo fixture. Reuse src/command_ui/launch.rs, src/review_ui, src/server_api and src/proof patterns. Show the selected profile, reviewer and auditor routes and maximum calls. Allow changing the profile before starting. Keep existing Quick, Detailed, Walkthrough and feedback actions intact.
- [ ] Show a compact phase list, active step, coverage, stop action and report link. Expand a step to inspect route, elapsed time, validated evidence and failure reason. Put task-linked progress in the same shared component. Keep review file-reading progress separate. Restore selection and scroll after reconnect. Show interrupted state and an explicit retry that creates a linked run. Switch between the two Codex profiles and check the invocation logs while the definition digest stays fixed.
- [ ] Drive the UI against the real server with offline providers. Pause a worker, inspect progress on a second client, disconnect both, let the worker finish and reopen the report. Repeat with cancellation and server death. Open a finding at the correct line. Test an old server and an older client. Confirm no fake Rex block, new global settings or repeated model invocation.
- [ ] Capture and inspect wide desktop, folded and phone layouts in idle, working, incomplete, failed, interrupted and complete states. Follow DESIGN.md for the shared ring, Stop, keyboard navigation, accessible icon actions, reduced motion, stable header and 44-point targets. Include the exact commands and inspected captures in VERIFICATION.md.

**Exit** - demonstrate start, progress, stop, retry, reconnect and report entirely offline through the actual Collie UI. Record any limitations. Stop the first goal here. Passing fixtures proves the execution path, not model quality.

### W4 - Live Codex Quick Review

- [ ] Add read-only preparation using server/src/review, git.rs and the launch/review.rs checkout checks. Resolve repository and PR explicitly. Retain base, head, comparison, intent, prior threads, CI, changed-file census, base rules and coverage exclusions. Treat PR text and head instructions as data. Neither read mutable worktree changes into a pinned comparison nor alter the user's checkout. Handle force-push, closed PR, missing checkout, stale head, large diff and missing authentication.
- [ ] Keep the provider in a trusted scratch directory. First pass bounded excerpts as data. For deeper inspection expose scoped read-only evidence, with path and symlink checks, no candidate startup hooks, project MCP servers, credentials in prompts or arbitrary command execution. Record omitted files and insufficient context. Keep workers out of interactive registration and turn-brief generation.
- [ ] Add an opt-in workflow action alongside current Review routes. Show the live PR and head, focus and coverage plan. Reuse an existing task only when its association is verified. A changed head makes an older result visibly stale. A distinct head must never reuse a completed result by PR number alone. Reuse report and diff navigation where owner checks allow it.
- [ ] Compare an authorized real Codex run with the fixture expectations on a safe sample. Record model, elapsed time, reported usage, misses, false positives and human edits. Keep live calls out of CI. Record verification gaps if access is unavailable.

**Exit** - a developer can use Quick Review on an actual PR from Collie with no Claude dependency. No draft, comment, push or merge. A second client can monitor the run.

### W5 - Claude Code and editable profiles

- [ ] Implement the Claude adapter via print mode with explicitly selected model, effort, bounded JSON result and restricted tools. Use the same evidence and validation contracts. Test provider-specific wrappers, refusals, CLI version drift, missing auth, unexpected hooks, corrupted artifacts and cancellation. Keep interactive credentials in place.
- [x] Add Settings for creating, duplicating and editing server-owned execution profiles, project defaults and provider restrictions. Provide route validation, per-role overrides, supported effort choices, explicit save and a preview of effective settings. No hardcoded model names in definitions. Editing a profile from a second client cannot silently alter an active run.
- [ ] Run the same definition and evidence under Codex-only, Claude-only and mixed profiles. Check the resolved argv and actual reported model where available. Reject an incompatible combination and demonstrate a rate-limited route without fallback. Exercise a restrictive Work project with a more permissive Personal server default.

**Exit** - switching profile alone changes provider, model and effort. A denied provider receives zero workflow prompts. Live verification is scoped to authorized accounts and data.

### W6 - Launch and follow from either assistant

- [ ] Bundle server-owned skill content. Provide a namespaced workflow entry, definition listing, preview, start, status, wait, stop and report access through collie. Keep native UI and CLI on the same service contract. Use one durable completion per run revision. Waiting must tolerate disconnection, timeout and repeated requests. Preserve the initiating task's handoff, decisions and existing report until explicit replacement.
- [ ] Start with primary-session hook guidance and a Collie Chat command backed by the installed server skill. For Claude verify a launch-scoped plugin via --plugin-dir. For Codex verify skills/extraRoots/set in the actual App Server serving the TUI. Probe a local managed connection separately before changing session ownership. The disposable discovery experiment established visibility in one process only. If native discovery is unavailable keep the explicit Collie command functional and mark that integration incomplete.
- [ ] Check server/src/launch/settings.rs configuration fingerprints, fresh and resumed launches, server/src/transcript/completions.rs cache invalidation, installer and rollback behavior. No shared CODEX_HOME changes, global plugin installs, shadowing the user's /review-flow or injection into workflow workers. Keep the terminal usable while the run proceeds. Prevent an accidental second launch when a completion arrives twice.
- [ ] Follow AGENTS.md for skills/collie/SKILL.md, hook text, README examples, server/tests/decisions.py and registration.py. Verify installed collie skill output and both provider fixtures. Launch outside Collie in a clean home to prove absence. Inspect actual terminal and Chat invocation on both providers, including restored sessions and concurrent Archive/Today resume.

**Exit** - both assistants can start the same named review, return control immediately and inspect its progress and results later. Distinguish native skill discovery from the fallback in the verification record.

### W7 - Full Review Flow and parity

- [ ] Implement bounded parallel reviewers with stable keys, concurrent orientation and a secondary overview path. Start the critic as soon as lenses settle. Feed a fresh verifier the reconciled set, then run the profile-selected audit. Show parent, dependencies, queue and active branches in the shared native inspector. Add a graph for expanded inspection without duplicating Epic state.
- [ ] Port the critic rubric, evidence checks, behavior ledger, explainer, page validation and correction pass. Recompute posture and summary after every correction. Render the report from validated data, retaining contested items, audit-only discoveries, coverage, links, local notes and previous revisions. Never let an older renderer overwrite a newer revision.
- [ ] Add delta reviews since the user's last qualifying review, urgency and focus. Keep delta scope distinct from full-diff anchors. Preserve partial results on failure. Zero successful lenses fails before critique. Missing required verification prevents a clean verdict. A page failure cannot erase findings. Selective retry invalidates all dependent results and leaves unrelated evidence intact.
- [ ] Evaluate against paired defect and repair cases, known false alarms, clean negative controls and unseen changes. Compare pre-audit and final outputs, disputed findings, incorrect page claims, coverage, elapsed time and usage with the existing Claude workflow when available. Adjudicate against code and stated intent. Record disagreements and address consequential regressions before replacing defaults.

**Exit** - full review works under each profile and the user can inspect why a verdict changed. Keep current routes available. GitHub pending drafts are a separate future decision requiring explicit intent, fresh head and existing pending checks, valid anchors, audit and dispute gates and permanent replay exclusion.

### W8 - Dynamic creation and reuse

- [x] Promote the proven script interface to a versioned authoring API. Expose JSON inputs, phase, agent, bounded parallel work, structured results and run-local artifacts. Add typed decisions through the existing inbox only for verified live owners. Standalone runs need their own authorized decision target before enabling that capability. Preserve native provider permission handling.
- [ ] Before accepting generated source, isolate execution in a restricted process with host-enforced limits and platform containment. Clear inherited environment, descriptors and credentials. Deny ambient files, imports, network, subprocesses and arbitrary host calls. Validate every IPC request against role, input, schema, output, depth, deadline and attempt bounds in Rust. Disable generated execution on unsupported hosts. Test malformed requests, infinite loops, unbounded allocation, excessive fan-out, forbidden roles, forged handles and cancellation.
- [x] Let either assistant propose a program. Show source, declared capabilities, effective routes and limits before first execution. Approve the exact revision and input scope. Keep generated content local by default. Save, name, inspect, revise, rerun and delete through Collie. A saved revision cannot expand privileges. Resolve the selected profile anew at each new launch.
- [ ] Demonstrate an investigation which discovers N subsystems, fans out within limits, verifies only positive results and returns one report. Save the program, reopen it from the other provider and rerun with a different profile. Confirm completed evidence survives a crash without implicit reruns. Transparent VM replay and nested workflows remain separate design work.

**Exit** - users can create and reuse dynamic workflows in both providers without editing dotfiles, compiling Rust, installing Node or granting workflow code ambient host access.

## Verification and rollout

Use the current AGENTS.md, DESIGN.md, README.md and VERIFICATION.md at implementation time. Run builds sequentially on a development host with disposable disk-backed state. Where installed, wrap the outer command once with collie-build-safe. Baseline checks for relevant changes include the following.

```sh
collie-build-safe cargo test --locked --manifest-path server/Cargo.toml --workspace
collie-build-safe cargo test --locked --lib
collie-build-safe cargo build --locked --manifest-path server/Cargo.toml --bin collie-server
collie-build-safe cargo build --locked --bin collie-desktop
collie-build-safe python3 scripts/test-review.py ./target/debug/collie-desktop
collie-build-safe python3 scripts/test-server-sessions.py ./target/debug/collie-desktop
```

Add focused server cases, a disposable end-to-end workflow harness and a native proof switch with the first slice. Run the Chat network and interaction checks when wiring task events and skills. Record snapshot size, reconnect traffic and behavior under many completed steps. Inspect the actual rendered states on desktop and Android where available. Record unavailable targets explicitly. Validate Linux and macOS server packaging before enabling new engines there. Release builds remain delegated to the normal release process.

Roll out behind a server capability and opt-in action. Disabling new starts must leave existing status, stop and result access usable. Drain or explicitly settle workers before server downgrade. Verify the previous release ignores the new store, previous profiles and credentials still work, and existing Quick and Detailed launches still behave as before. No production data migration, public release or automatic switch of review defaults is part of this plan.

## Review record

GPT-6.3 Astra at high effort independently reviewed the proposed architecture against the repository. Its key changes to this plan were standalone run identity, a rollback-compatible store, service-start scheduling, a concurrent resume regression case, honest same-provider audit labeling and an offline first milestone. The review covered the design before this plan was written. Runtime feasibility, skill injection in live terminals and model quality still need the demonstrations above.
