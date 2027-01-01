# Research session pilot

Keep fresh Leads as the default. On 12 fixed evidence packets, resumed
Leads beat fresh Leads twice and tied ten times. Neither research strategy
met the proposed threshold of eight wins over a continuous ordinary agent.

| Strategy | Score / 108 | Wins over ordinary | Grader flags | Median seconds | Input + output tokens |
| --- | ---: | ---: | ---: | ---: | ---: |
| Ordinary | 105 | - | 1 | 19.69 | 1,249,594 |
| Fresh | 106 | 3 | 0 | 19.48 | 497,407 |
| Resumed | 108 | 3 | 0 | 19.48 | 622,555 |

All 36 answers arrived within 120 seconds. The ordinary agent beat fresh
twice and tied seven times. It tied resumed nine times. On recovery, the
grader preferred discussion of how to match durable results to interrupted
jobs. On adoption criteria, it penalized a fresh Lead's suggestion to relax
a requirement. The one unsupported-claim flag is debatable. The ordinary
agent described a receipt as confirmation, but also recommended checking
remote status before reconciling. Treat these as grader judgments.

## Method and limitations

On December 31, 2026, each arm used four Codex calls with gpt-6.3-astra at
low effort for planning, investigation, challenge and synthesis. One arm
kept a single session throughout. Fresh used independent calls with written
notes. Resumed kept just the planning session for synthesis. A separate
same-model call graded each randomly ordered, unlabeled trio on usefulness
(5), alternatives (2) and premise correction (2), with unsupported claims
counted separately. There were 144 participant calls and 12 grading calls.
Totals include reported cached input. Actual token use differed and dollar
costs were unavailable.

The questions cover four broad decisions, four focused checks and four
conflicting accounts. They use fictional evidence without live search.
The scores cluster near the maximum. This tests one round of session reuse
outside the production controller. Longer open-ended investigations,
real goals, independent human grading and matched spend remain untested.
Use the broader protocol in VERIFICATION.md before changing defaults.

To recompute from a saved set of JSON outputs, run the command below.
Only add `--live` for an authorized paid run in a new private directory.
Existing results are reused by case number.

```sh
collie-build-safe python3 scripts/research-pilot.py artifacts/research-pilot
```
