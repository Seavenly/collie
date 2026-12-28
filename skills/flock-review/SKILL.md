---
name: flock-review
description: Propose a Collie Flock pull request review on the current task host.
---

Use `collie-hq workflow list` to check the execution profile and project
policy. Resolve a bare PR number against the repository identified by
the user. Ask for missing scope. Preserve focus, urgency, depth and
specific comparison revisions. Full is the default. Never change profile
settings without authorization. Explain which providers will see this PR.

From a tracked conversation pass one JSON object on stdin to
`collie-hq workflow propose -`. For example

```json
{"program":"full","target":"owner/repo#42","profile":"Work","focus":"Compatibility","input":{"review":{"urgency":"standard","page":"v2"}},"plan":"Review the pinned PR, verify findings and prepare a local report."}
```

Use `quick` for the smaller review, `delta:true` for changes since the
last submitted review. In the review object set lenses, max_comments,
no_ledger, no_page_check, no_audit or prepare_draft only when requested.
Use at_base and at_head together for a read-only replay. Never turn a
replay into a live draft. Provider and effort come from the profile.

Report the proposal ID and stop for approval in Collie. Use
`collie-hq workflow proposal` with the id after approval, then inspect or
wait with the resulting run id. Check `collie-hq workflow review_report`
with the run id for coverage, disputed findings and draft blockers.
Separate unverified ledger entries from established regressions. Report
missing checks and open corrections. A changed claim has not been rechecked.
Keep page observations local. Editing a Quick finding's text, tier or
evidence makes its audit stale. Restore the audited content, exclude the
finding or propose a new review before including it in a draft.
A request to prepare a draft leaves posting to the user in Collie.
Never overwrite an existing review or submit findings automatically.
