# Collie decision pilot

**Keep fresh Leads as the default.** All 36 decisions matched the expected
behavior and arrived within the allowance. Resuming beat fresh twice on
the blind rubric and tied ten times. The two differences concerned
alternative checks for saving a plan and counting repeated excerpts.
Neither approach reached eight wins over ordinary conversations.

| Strategy | Correct | Blind score / 108 | Wins over ordinary | Median seconds | Input + output tokens | Of which cached input |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Ordinary | 12/12 | 107 | - | 47.73 | 1,304,187 | 794,123 |
| Fresh | 12/12 | 106 | 0 | 34.25 | 667,594 | 186,318 |
| Resumed | 12/12 | 108 | 1 | 35.80 | 808,014 | 298,632 |

**Only two provisional decisions reversed.** Both fresh and resumed
investigators initially treated a 930-second Engineering generation as
expired based on the 900-second timeout. The challenge exposed a separate
60-second grace period. Both final answers retained the existing job and
proposed tests at the exact boundary. The ordinary agent had withheld
judgment. Across all cases, 27 other changes resolved uncertainty, seven
correct answers held, and no correct choice reversed. All final answers
agreed with the challenge. The grader flagged no unsupported claims.

**All eight follow-ups handled changed facts correctly.** Written state
alone took a median 4.22 seconds and 43,144 total tokens. Restoring the
session took 4.06 seconds and 135,697 tokens including 86,489 cached input
tokens. This small sample gives no clear reason to rely on provider
history for continuation.

### Implementation review

In a separate qualitative review I read three unlabeled sets of answers
and checked their proposed tests against the source. For the duplicate
plan case I would implement the two-pass check that verifies the
alternative after the counterexample. For the provider limit I would
vary the allowance and confirm the width shrinks. Both suggestions came
from resumed Leads. For the stale Engineering completion all three
proposed effectively the same regression test. This small review is
separate from the model grades above. It measures the usefulness of
suggested tests, with no evidence of a difference in final choices.

### Limits

The pilot used 144 participant calls, 12 grading calls and eight follow-ups.
All requested Codex `gpt-6.3-astra` at low effort, with tools disabled and
up to four cases running concurrently. The grader used the same model
family and rated 33 of 36 recommendations at the ceiling. These code
questions leave little room to measure open-ended exploration or editorial
judgment. Timing includes provider delays. Calls and time budgets matched,
actual compute differed, and dollar costs were unavailable. Cached input
accounts for much of the token difference. Subtracting cached input leaves
481,276 tokens for fresh and 509,382 for resumed.

This study exercises provider conversations outside the production
controller. It cannot establish crash recovery, live search quality or
the value of a critic in isolation. To isolate the critic's contribution,
give a control arm the same late evidence without a critique.

## What the comparison measures

The [first pilot](research-pilot.md) used fictional cases. This follow-up
uses 12 decisions tied to actual Rust code in the working tree on January 1,
2027. It tests how well an agent applies a constraint that appears late in
an investigation. The cases have code-derived answers so a grader's taste
in prose cannot decide factual accuracy.

Each strategy gets the same initial extracts for planning and a provisional
decision. The challenge and final turns get additional implementation
details. All four calls share a 120-second wall-clock allowance per case.
The ordinary arm keeps one conversation throughout. The fresh arm starts
a new conversation each turn and carries forward written answers. The
resumed arm restores the planner for synthesis. In the latter two arms
the critic gets only the provisional decision and the evidence. The
ordinary agent can also see its own plan.

The [pilot script](../scripts/research-decisions.py) sets the expected
yes or no before asking any agent. It also asks a separate grader to
evaluate the randomly ordered, unlabeled final recommendations without
that answer key. The grader scores decision and rationale out of five,
an alternative out of two and a concrete verification step out of two.
It flags unsupported statements separately. An uncertain response does
not count as correct. A decision change is any change from provisional
choice to final choice, including uncertainty. The critic and additional
evidence arrive together, so a change cannot establish which caused it.

Four follow-ups change one fact after the original decision. Both branches
get the same saved final answer, code and changed question. One uses
a fresh process without provider history. The other also resumes the
original Lead session. This tests a later invocation of the provider CLI.
It does not reopen a completed Trail or simulate a service restart.

### Decision key

| Case | Expected behavior at capture |
| --- | --- |
| Provider diversity | A different researcher cannot satisfy the Lead-versus-critic check. |
| Engineering generation | An unfinished edition is still active after 930 seconds. |
| Late completion | Discard an older result even if the newer run failed. |
| Save plan | A byte-identical existing regular plan file permits a repeat save. |
| Recommendation references | Omit the recommendation if any finding ID is missing. |
| Duplicate plan | Try a distinct fallback angle in a sustained run. |
| Brief link | Exclude the sole link containing a query string. |
| Corroboration | Repeated identical excerpts count as one origin in this case. |
| Continuation | A Lead mode change is permitted. A different owner is rejected. |
| Session reuse | A different model route blocks reuse. The same valid route allows it. |
| Brief freshness | The investigation expires at 24 hours. It remains eligible at 23. |
| Provider allowance | Two investigators and one critic fit three calls but exceed two. |

## Reproduction

Keep answer files in a private directory outside the checkout. The commands
below use the build guard and a disk-backed temporary directory. The
preparation step makes no provider calls. Inspect the question, excerpts
and expected answers before approving a new run. The captured packets for
this comparison have SHA-256
`b7a465feb8b854f42b355cf56f5afce7509e77c831eb864f353fc61324bda079`.
The [frozen source excerpts](../scripts/fixtures/research-decisions.json)
use paths relative to `server/src` and line numbers at capture. New edits
to the checkout do not enter the prompts. The script refuses a changed
packet digest. For a different study, review the excerpts, question ranges,
answer key and digest together.

```sh
out="$HOME/.cache/collie-decision-pilot-$(date +%s)"
collie-build-safe python3 scripts/research-decisions.py "$out" --prepare
```

Only use the live option when up to 164 paid Codex calls are intended.
Completed decisions and grades are reused. An outstanding `.active`
file requires manual inspection to avoid repeating a possibly billed
attempt. Running without an option summarizes the saved answers offline.
The ordinary and resumed strategies save conversations in the provider's
normal local history. Temporary directories are removed after each arm.

```sh
collie-build-safe python3 scripts/research-decisions.py "$out" --live
collie-build-safe python3 scripts/research-decisions.py "$out"
```
