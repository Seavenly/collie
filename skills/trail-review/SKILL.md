---
name: trail-review
description: Propose a Collie Trails pull request review on the current task host.
---

Use a Claude-only profile to exclude Codex. The old `--no-codex` switch
is rejected. Skipping an audit or overview check changes review coverage
and does not exclude a provider. Full Review can verify and audit while
the walkthrough runs. Its overview check waits for both branches.
The same verifier checks a dark screenshot of the figures when a local
Chrome or Chromium is available. A missed preview is a coverage note.

Use `collie workflow list` to check the execution profile and project
policy. Resolve a bare PR number against the repository identified by
the user. Ask for missing scope. Preserve focus, urgency, depth and
specific comparison revisions. Full is the default. Never change profile
settings without authorization. Explain which providers will see this PR.

From a tracked conversation pass one JSON object on stdin to
`collie workflow propose -`. For example

```json
{"program":"full","target":"owner/repo#42","profile":"Work","focus":"Compatibility","input":{"review":{"urgency":"standard","page":"v2"}},"plan":"Review the pinned PR, verify findings and prepare a local report."}
```

Use `quick` for the smaller review, `delta:true` for changes since the
last submitted review. In the review object set lenses, max_comments,
no_ledger, no_page_check, no_audit or prepare_draft only when requested.
Use at_base and at_head together for a read-only replay. Never turn a
replay into a live draft. Provider and effort come from the profile.

Report the proposal ID and stop for approval in Collie. Use
`collie workflow proposal` with the id after approval, then inspect or
wait with the resulting run id. Check `collie workflow review_report`
with the run id for coverage gaps, open disputes and draft blockers.
When sharing the review, inspect the trail and include `data.run.report`
if present. It opens the report even for a standalone run. On a v2 page,
distinguish the effort assessment from the review verdict and a test
assertion read from a test that actually ran. Read diagram
labels and timings as part of the associated claim. Distinguish expected
timings from measured behavior and preserve unresolved checks.

For a presentation update on a saved snapshot, use **Run actions →
Regenerate report** in Trails. Leave approval to the user. Follow the
original Report step and its history. The approved budget includes one
walkthrough validation retry. Failed updates keep the last report. Check the
original trail report for the updated overview and any unresolved claims.
A new PR head requires a new review.

The reviewer and auditor align disputed findings themselves. Report
agreed outcomes as settled and only open disputes, with both positions,
as needing the user. The reviewer moves a finding cited off the changed
lines onto its changed line, or confirms it concerns unchanged code. A
draft posts the latter in the review body. It is not a gap. A dispute
without a valid agent position stays open and needs the user. Worker
coverage notes and unavailable optional steps never make a review
incomplete. Mention them without calling them gaps. Separate unverified
ledger entries from established regressions. Report open overview
claims. File coverage identifies schema snapshots compared structurally
with their linked predecessors. Cite changes from a real patch, never a
synthetic line in a snapshot comparison. An ignored correction reply
does not settle a dispute. A claim marked not rechecked has had no second check. Keep page
observations local. Editing a Quick finding's text, tier or evidence
makes its audit stale. Restore the audited content, exclude the finding
or propose a new review before including it in a draft. A request to
prepare a draft leaves posting to the user in Collie. Never overwrite an
existing review or submit findings automatically.