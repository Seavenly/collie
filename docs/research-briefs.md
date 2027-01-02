# Use Research sources in a brief

In a completed web Research Trail, choose **Use in engineering brief** or
**Use in morning brief**. Today opens on the same host and shows which
producer would receive the links. Choose **Generate with sources** to
start it once, or **Cancel** to remove the selection. The ordinary brief
controls remain available after cancellation. If another run is already
writing the brief, the selection cannot change that run's sources.

The preview lists the links, recipient and expiration time in UTC.
The host checks eligibility again when you generate. Both the Trail and
its sources must be less than 24 hours old. A selection expires when its
oldest eligible investigation does. Generation rejects expired selections.
The host supplies up to eight distinct HTTPS links cited by researchers and
observed in the provider's search results. It puts sources behind eligible
recommendations first. It skips credentials, query strings, fragments, IP
literals and common local domain suffixes. A continuation can supply links
from its own investigations. Earlier imported investigations are excluded.

## Optional recommendations

**Include recommendations and caveats** starts off. When available, turn
it on to inspect the additional text before generating. The host can share
up to three recommendations alongside the links and independent critique.
Each recommendation must cite findings supported by this run's observed
sources, claims and evidence. Unverified or mixed citations and incomplete
critique prevent sharing affected recommendations. A matching URL proves
the researcher found that page. Verify the claim itself separately.

Review the selection before sharing. URLs and generated text can contain
sensitive information. The handoff omits the original question, raw
context, project files, provider transcripts and full report. The brief
retains its usual inputs and permissions. Engineering runs a fresh [Engineering Trail](../workflows/engineering.js).
Only the reviewed links can go to the search workers. The offline editor
also receives any selected conclusions and caveats. Publication requires
fresh citations from completed searches and the usual Today checks.
Morning uses the configured standup skill, notes ingest and terminal-bound
publication. Neither action continues the selected notebook.

## Follow engineering research

A generation started from Today appears in the host's normal Trails list.
Use Run actions to cancel. Current research and the last published edition
can point to different runs. The optional `trail` field identifies the
latest attempt and `edition_trail` identifies the visible edition's source.
The Trail's `engineeringEdition` is set only after publication. Older
editions and expired runs may have no link. A cancellation or failed
source check keeps the prior edition.

Authenticated viewers can inspect public search questions, including any
selected links, and model outputs. Raw story history, topic scores and
selected conclusions are supplied to the editor in memory. As with any
model output, inspect the draft for sensitive details before sharing it.

## Optional scheduled morning brief

In the task host's `today.json`, choose exactly one of the following
settings for an existing automatic morning brief.

- `brief_research_run` pins one reviewed Research run UUID.
- `brief_research_notebook` follows the latest completed web run in one
  notebook. Use the notebook root UUID. This can include new branches
  of that notebook after you configure it.

For example, to follow a notebook and share links only, add these fields
to the existing JSON object. Replace the ID with your notebook root.

```json
{
  "brief_research_notebook": "91b8d917-2b72-48f2-88ff-3df7d1e7a0db",
  "brief_research_conclusions": false
}
```

Set `brief_research_conclusions` to `true` only to consent to including
eligible recommendations and critique in future automatic briefs. Keep
the other settings, including `brief_automatic`, unchanged. The scheduler
resolves the selection once after claiming a new morning brief. If the
run has expired, settings conflict or requested evidence is unavailable,
the usual morning brief proceeds without Research and a notification
explains the fallback. Remove all three Research fields to stop sharing.
This setting does not authorize new Trail runs or additional searches.

Manual generation ignores automatic settings. From a report, the preview
always pins the exact run you reviewed. Engineering remains manual.

## API and verification

Authenticated manual requests can add a top-level `research_run` or
`research_notebook` UUID to `POST /v1/today/brief` with the current
notes scope, or to `POST /v1/today/engineering` with `action` set to
`generate` and the current `run`. The optional boolean
`research_conclusions` requests recommendations and caveats. Its default
is false. Omit all three keys for a normal request. An invalid selection
returns HTTP 409 before the producer claims work.

Use disposable state for both checks. The first exercises both producer
endpoints, including stale selections, repeat requests and missing search
evidence. The second checks both previews and cancellation.

```sh
collie-build-safe python3 scripts/test-research-briefs.py server/target/debug/collie-server
mkdir -p artifacts/research-briefs
collie-build-safe python3 scripts/test-engineering.py target/debug/collie-desktop artifacts/research-briefs
```

Inspect `research-morning-brief.png` and `research-engineering-brief.png`.
Compare with `research-morning-recommendations.png` and
`research-engineering-recommendations.png`. Check the recipient, expiry,
links, consent switch and expanded text, including the disabled morning
action when the fixture has no notes producer.
