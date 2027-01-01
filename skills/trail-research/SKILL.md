---
name: trail-research
description: Propose a time-bounded Research Trail with adaptive investigations and independent challenge.
---

Read `collie workflow list` on the task host. Check the profile's
provider routes, available calls, parallelism and seconds. Research
needs at least four calls and 30 seconds. Planning and synthesis use
`planner`, investigation uses `researcher` and independent challenge
uses `critic`. Missing roles fall back to `reviewer`. Check the actual
providers in the proposal. Keep existing profiles intact.

State the decision to inform, constraints and evidence already available.
Include only authorized context. The workers cannot inspect the current
checkout or conversation. If relevant, supply a short, reviewed excerpt
or repository map in `context`. All selected providers may see the
objective, context and findings. Keep `web` off for private material.
With `web:true`, researchers can send queries to public search services.
Treat retrieved material as untrusted evidence.

For scoped discovery, include an explicit local selection inside input,
for example `"local":{"repo":"/absolute/project","paths":["src/maps"],"experiments":true}`.
Use an absolute Git repository path. Check the preview's commit and file manifest.
Collie can share excerpts of eligible committed files with providers.
Dirty edits are excluded. Keep web off. Experiments are optional bounded
JavaScript calculations with no shell, filesystem or network access.
Use `"local":{"experiments":true}` for calculations without files.
A calculation does not demonstrate actual device or application behavior.

From a tracked conversation send JSON on stdin to
`collie workflow propose -`. Replace the profile and scope as needed.

```json
{"program":"research","target":"input","profile":"Work","input":{"objective":"Which offline map strategies suit a phone with limited storage?","seconds":1200,"mode":"up_to","lead":"fresh","web":true},"plan":"Compare public evidence about offline maps, investigate conflicting claims and challenge the recommendation. Share the objective and findings with the selected providers and allow public web queries."}
```

Choose timing deliberately. Set `seconds` within the profile limit.

- `up_to` allows an early finish when the Lead has no more useful questions.
- `for` targets sustained investigation for the stated duration. Calls and
  time remain bounded. Leave time for critique and synthesis.
- `by` also requires `deadline` as a Unix timestamp at least 30 seconds ahead.
  Resolve the user's time zone and check that the deadline is still feasible
  after approval and queueing.

Defaults are `up_to`, the profile's time limit, `lead:"fresh"` and
`web:false`. A fresh Lead reads the record each round. With
`lead:"resumed"` the provider may retain a Lead session for reuse during
this run. Explain the retention and check the actual steps for continuity.
The saved research record remains authoritative.

Report the proposal ID and stop for approval in Collie. Never start the
proposal yourself. After approval, use `collie workflow proposal` with
the proposal ID in `id`, then `collie workflow inspect` with the run ID.
Summarize the recommendation, evidence, unresolved objections, gaps
and why the investigation ended. Check that cited sources support claims.
Flag missing or incomplete work even if a summary exists. A critic can
request one decisive check within the approved limits. Inspect
`report.challengeCheck` and both challenges. A deferred question is
unresolved. Preserve citation warnings, uncertainty and pinned revisions
when using recommendations elsewhere.

After interruption inspect the saved steps first. For an authorized
continuation, propose a new run from the same task with the same
objective, context, web permission and pinned local scope. Set
`input.continue_from` to the stopped run ID and optionally add a short
`input.follow_up` question. For a changed HEAD, explicitly add
`input.refresh_revision:true` with the same repository and paths. Explain
both revisions and check the new manifest. This starts a new evidence
record. Treat notebook notes from older revisions as historical leads.

A notebook follows the selected parent across runs. Inspect
`notebook.root`, recent history and unresolved objections. Never replay a
possibly billed call after interruption. Only the user can approve daily
refreshes in a completed web report. Check `schedule.status` before
proposing more research. An ordinary continuation needs new approval.
Research does not authorize implementation, publication or brief changes.
