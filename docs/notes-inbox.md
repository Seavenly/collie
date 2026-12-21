# Notes inbox format

Collie reads and edits one markdown file, `wiki/inbox.md`, in a notes checkout.
This page is the contract between Collie, the agents that maintain the notes,
and anyone editing the file by hand. It covers structure, identity and
lifecycle. Which items to capture, when to archive them and how a team names
its pages are personal policy. Keep those rules with the notes, not here.

Format version: 1.

## Structure

The file has one `## Open` section and at most one `## Done` section. Other
headings and prose are allowed and left alone.

```markdown
## Open

- [ ] 2026-11-24 #mine Renew the staging certificate - [[2026-11-24 Planning]] ^k3f9a2
- [ ] 2026-11-20 #waiting Ask ops about DNS - [[2026-11-20 Sync]] **Update 2026-11-23:** Ops is checking the record ^p7m2x4
- [ ] 2026-11-18 #fyi Watch for the release train on 2026-12-02 - [[2026-11-18 Standup]] ^r4t8v1

## Done

- [x] 2026-11-02 #mine Rotate the deploy key - [[2026-11-02 Planning]] **Done 2026-11-21.** ^d2c6b9
- [-] 2026-10-28 #mine Draft the migration plan - [[2026-10-28 Review]] **Dropped 2026-11-21:** Replaced by the vendor tool ^h5n1q3
```

An open line is, in order:

1. `- [ ]`
2. A date, `YYYY-MM-DD`. It is the day the item was raised, or the due date
   when it is later than the date of the source page.
3. One tag: `#mine` (the reader owns it), `#waiting` (blocked on someone
   else), or `#fyi` (an event to notice). A line without a tag is `#fyi`.
4. The task text. Text in `**bold**` at the start is the title.
5. Optionally ` - [[Source page]]`, the page the item came from.
6. Optionally one or more `**Update YYYY-MM-DD:** text` notes. An update is
   movement: it resets how long the item has been quiet.
7. The block ID, last.

## Identity

Every open line ends with a block ID: a space, a caret and six lowercase
letters or digits with at least one digit, such as `^k3f9a2`. The ID is the
item's identity. Rewording the text, adding updates or changing the tag keeps
it the same item, so snoozes, history and undo follow it. Obsidian can link to
the line as `[[inbox#^k3f9a2]]`.

IDs are unique across the whole file and stay on the line when it moves to
`## Done`. Never reuse or copy an ID onto another line. A line without an ID
still works: Collie falls back to a hash of its text, which changes whenever
the text does. `collie-server inbox validate` reports such lines as errors and
`--fix` gives them IDs.

## Lifecycle

| State | Marker | Stamp |
|---|---|---|
| Open | `- [ ]` under `## Open` | none |
| Done | `- [x]` under `## Done` | `**Done YYYY-MM-DD.**` |
| Dropped | `- [-]` under `## Done` | `**Dropped YYYY-MM-DD.**` or `**Dropped YYYY-MM-DD:** reason` |

Dropped means the item will not be done. It is an outcome, not a storage
move: archiving to another file is separate housekeeping. The stamp goes
before the block ID. New closed lines go to the top of `## Done`.

Collie's Today keeps a snooze or a dismissal for the day in its own database.
Those are about what Today shows, not about the task, so they never change
the file.

## Editing from agents

Agents should edit the inbox with `collie-server inbox` (also available as
`collie-hq inbox`) instead of rewriting lines by hand. The commands check the
format, keep IDs last, refuse duplicates and replace the file atomically.
They never commit. An ingest commits its pages and the inbox together.

```sh
collie-server inbox list [--tag mine|waiting|fyi] [--json]
collie-server inbox add --tag mine [--date YYYY-MM-DD] [--source "Page title"] "Renew the staging certificate"
collie-server inbox update k3f9a2 [--date YYYY-MM-DD] "Ops renewed it in staging"
collie-server inbox done k3f9a2 [--date YYYY-MM-DD]
collie-server inbox drop k3f9a2 [--reason "Replaced by the vendor tool"]
collie-server inbox retag k3f9a2 waiting
collie-server inbox validate [--fix] [--json]
```

`add` prints the new ID. IDs may be given with or without the caret. Dates
default to today on the host.

`apply` runs a batch from a file or standard input and changes nothing unless
every operation succeeds:

```sh
collie-server inbox apply - <<'JSON'
[
  {"op": "add", "tag": "waiting", "text": "Hear back on the vendor quote", "source": "2026-11-24 Planning"},
  {"op": "update", "id": "p7m2x4", "text": "Ops is checking the record", "date": "2026-11-23"},
  {"op": "done", "id": "k3f9a2"},
  {"op": "drop", "id": "h5n1q3", "reason": "Replaced by the vendor tool"},
  {"op": "retag", "id": "r4t8v1", "tag": "mine"}
]
JSON
```

The commands find the checkout from `--notes DIR`, then the nearest directory
above the current one that has `wiki/inbox.md`, then `notes_root` in the
host's `today.json`. Add `--json` for machine-readable output.

`validate` exits with status 1 when errors remain, which makes it suitable
for a pre-commit hook in the notes checkout:

```sh
#!/bin/sh
git diff --cached --quiet -- wiki/inbox.md || exec collie-server inbox validate
```

`validate --fix --json` also prints `today_ids`, mapping each Today ID that
changed to its new value, for migrating saved Today state.

## Today policy

Today ranks open items with these defaults. Override any of them in the
host's `today.json`:

```json
{
  "triage": {
    "slots": 7,
    "due_ahead_days": 2,
    "overdue_days": 14,
    "new_days": 3,
    "waiting_days": 5,
    "stale_days": 14
  }
}
```

`slots` is how many items Today picks each day. An item due within
`due_ahead_days`, or overdue by at most `overdue_days`, ranks first. Items
raised within `new_days` come next. A `#waiting` item with no update for
`waiting_days` and a `#mine` item with no update for `stale_days` fill the
rest. Unknown keys and out-of-range values are errors, so a typo never
silently changes Today.
