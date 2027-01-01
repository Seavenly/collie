# Trail authoring contract

**Every predefined Trail must be reproducible as an ordinary custom
JavaScript Trail.** An agent must be able to copy its public definition,
rename it, change the strategy and run it through the Library with the
same capabilities available under the same conditions. A copy needs
its own approval. A preset may have a tailored form or renderer, but
its identity must never unlock execution behavior.

For runnable code today, check `collie workflow skill` on the target host.
The [workspace skill](../skills/workflow/SKILL.md) describes this checkout.

## Start with a decision the author needs to make

1. Describe what the Trail decides. Put the prompts, ordering, branches,
   parallel work, stopping conditions and choice of deliverable in JS.
2. Compose existing operations first. If one is missing, name the outcome
   an author needs and show a second use outside this preset. Prefer an
   option or a typed result over another top-level API.
3. Specify the input, result, failure behavior, required authority and
   resource cost. An author should be able to use a block from a short
   example without reading the scheduler or provider implementation.
4. Prove it with the [renamed-copy check](../VERIFICATION.md#renamed-copy-check).

For example, [investigate.js](../workflows/investigate.js) takes a survey,
selects up to five areas, investigates them in parallel and sends only
positive results to verification. An agent can change the selection rule
or replace verification without touching Rust. That is the level of
control to preserve.

## Where each decision belongs

| Author controls in JS | Host guarantees for every caller |
| --- | --- |
| Which questions to ask, which results to combine and when to stop | Worker isolation, role validation, provider routing and cancellation |
| Whether to maintain continuity for a worker | Session identity, retention, loss handling and disclosure |
| Which final steps need capacity and how many jobs to request | Remaining capacity, atomic reservations, queue accounting and deadlines |
| Which approved evidence to examine and which claims to cite | Scope and revision checks, isolated computation, observed sources and provenance |
| When to ask a person, propose a handoff or request a change | Ownership, consent, validation, execution, reconciliation and recovery |
| What the report says and which evidence supports it | Output validation, safe rendering, persistence and delivery |

**Research example.** The program should be able to reserve a critique
and synthesis, ask for the affordable batch width, choose questions,
inspect the results, then spend spare capacity on a decisive objection.
Rust can calculate the width and enforce the reservation. An author
should be able to swap the critic for two independent reviewers without
reimplementing time estimates. A single call that runs Research would
hide that choice. Exposing queue permits and provider counters would
force every author to implement the scheduler.

**Writable example.** JS may decide whether a checked change is ready
to propose. The host can own the entire transaction of checking the
approved base, applying a scoped change and recording its outcome.
Any authorized program must be able to use that operation independently.
Never expose arbitrary shell access, credentials or an approval bypass.

## Public definition and host boundary

A v2 definition contains source, roles, decisions and a declarative manifest.
The output selects the input and worker contracts. The manifest requests
capabilities. Run inputs define scope and profiles supply routes and ceilings. Use one public loader,
validator and execution path for bundled, saved and ad hoc definitions.
Pin the resolved definition, version, owner, inputs, permissions, routes
and limits in the preview. A changed definition needs a new approval.
The manifest requests authority. Only the host can grant it.

Keep the author surface small. Start with the existing work, phase,
artifact and decision calls. Let real ports demonstrate the need for
budget queries, evidence operations, bounded concurrency, scoped writes
or child work. Prefer agent options for continuity and typed outputs
for reports and handoffs. Scheduling and notebook retention are policies
attached to a definition or run, with separate user consent. A script
cannot extend its own lifetime or grant a child more authority.

Publish supported operations, examples, limits and platform availability
from one versioned contract. Keep the authoring skill synchronized with
what actually ships. Exercise each documented example. Do not advertise a
proposed API as callable or silently widen existing v1 scripts.

Validate each request at the host boundary, including malformed requests
sent without the JS helpers. Bind resource handles to the approved run
and scope. Before supporting durable effects, persist stable step identities,
inputs and outcomes. Resume from recorded state with consistent time and
branch decisions. Reconcile an uncertain effect or stop for inspection.
Never blindly replay a billable call, commit or publication.

## Copy and adapt a Trail

On a host with `dynamic: true`, open **Trails > Library** or read
`collie workflow list`. Choose an item in `definitions`. Preserve the whole
definition when saving with a fresh name, `create: true` and the current
configuration revision. Edit the body, preview with the new name and inspect
the resolved routes, limits, plan and scope. Leave approval in Collie.
`templates` contains the two simpler v1 examples. A host without dynamic
isolation can display source and run bundled definitions.

| Intent | Starting point | Change in JS |
| --- | --- | --- |
| Collect independent perspectives | [Perspectives](../workflows/perspectives.js) | Change the questions and reconcile results |
| Follow positive evidence | [Investigate](../workflows/investigate.js) | Change the branch or cap the areas |
| Audit or assess a PR | [Quick](../workflows/quick.js), [Full](../workflows/full.js) | Choose lenses and steps. The exported body includes [structured Review](../workflows/flock-review.js) for review options |
| Investigate within time and call limits | [Research](../workflows/research.js) | Reserve closing calls, select questions, change the stopping rule or ask a panel |
| Produce a news digest | [Engineering](../workflows/engineering.js) | Choose beats, challenge the shortlist and request a structured edition. Today owns publication |
| Prepare a change | [Feature](../workflows/feature.js) | Stop at planning, change assessment order or hold the proposal |
| Coordinate work | [Epic](../workflows/epic.js) | Prioritize stories, choose research width and compose the child plan |

The [workflow skill](../skills/workflow/SKILL.md) gives the calling conventions.
The [public catalog](../server/src/workflows/definitions.rs) supplies the
definitions used for validation and execution. Ordinary JS runs at execution
time. For workspace access the isolated body returns a bounded plan at
preview time. Recovery uses that recorded plan, including the child steps.
It never evaluates edited code to decide what a previous approval meant.

## Acceptance and compatibility

The [portability workflow](../.github/workflows/trail-portability.yml) runs
the catalog gate in [trail_portability.py](../scripts/trail_portability.py)
and the paired Review, Research, Feature and Epic fixtures. Add a paired
fixture before extending the gate. Review changed outcomes against the
[renamed-copy check](../VERIFICATION.md#renamed-copy-check). Treat a new
operation with only one possible caller as a reason to reconsider the API.

Keep manifest-free v1 scripts valid. Existing names continue to resolve to
saved programs. Stored legacy reviews retain their report semantics and
older workspace runs retain their recovery path. A queued legacy Research
marker has no executable JS to pin. It requires a fresh preview and approval.
Never silently substitute the latest definition for a previously approved one.
