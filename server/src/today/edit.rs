//! `collie-server inbox`: agent-facing edits and validation for the notes
//! inbox. Each command reads wiki/inbox.md once, applies all of its
//! operations or none, checks the result and replaces the file atomically.
//! The caller commits, so an ingest can commit its pages and inbox together.
use super::splice::{self, Close, Document};
use crate::notes::{self, inbox};
use anyhow::{Context, Result, bail, ensure};
use clap::{Args, Subcommand};
use jiff::civil::Date;
use regex::Regex;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::LazyLock,
};

#[derive(Args)]
pub(crate) struct Inbox {
    /// Notes checkout with wiki/inbox.md. Defaults to the checkout around the
    /// current directory, then notes_root in today.json.
    #[arg(long, global = true, value_name = "DIR")]
    notes: Option<PathBuf>,
    /// Print JSON
    #[arg(long, global = true)]
    json: bool,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Check the inbox format. --fix adds missing IDs and moves misplaced ones
    Validate {
        #[arg(long)]
        fix: bool,
    },
    /// List open items with their IDs
    List {
        /// Only items with this tag: mine, waiting or fyi
        #[arg(long)]
        tag: Option<String>,
    },
    /// Add an open item and print its new ID
    Add {
        /// mine, waiting or fyi
        #[arg(long)]
        tag: String,
        /// The raised or due date, YYYY-MM-DD. Defaults to today
        #[arg(long)]
        date: Option<String>,
        /// The wiki page the item came from, without brackets
        #[arg(long)]
        source: Option<String>,
        #[arg(required = true)]
        text: Vec<String>,
    },
    /// Append a dated update to an open item
    Update {
        id: String,
        #[arg(long)]
        date: Option<String>,
        #[arg(required = true)]
        text: Vec<String>,
    },
    /// Move an open item to Done
    Done {
        id: String,
        #[arg(long)]
        date: Option<String>,
    },
    /// Close an open item that will not be done, with an optional reason
    Drop {
        id: String,
        #[arg(long)]
        reason: Option<String>,
        #[arg(long)]
        date: Option<String>,
    },
    /// Change an open item's tag and move it into that group
    Retag { id: String, tag: String },
    /// Apply a JSON array of operations from a file or standard input, all or none
    Apply {
        #[arg(default_value = "-")]
        file: String,
    },
}

/// One operation in an `apply` batch. Field names match the subcommands.
#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "lowercase", deny_unknown_fields)]
enum Op {
    Add {
        tag: String,
        text: String,
        date: Option<String>,
        source: Option<String>,
    },
    Update {
        id: String,
        text: String,
        date: Option<String>,
    },
    Done {
        id: String,
        date: Option<String>,
    },
    Drop {
        id: String,
        reason: Option<String>,
        date: Option<String>,
    },
    Retag {
        id: String,
        tag: String,
    },
}

pub(crate) fn run(args: Inbox) -> Result<()> {
    let root = root(args.notes.as_deref())?;
    let content = inbox::contents(&root)?;
    let today = jiff::Zoned::now().date();
    let ops = match args.command {
        Command::Validate { fix } => return validate(&root, &content, fix, args.json),
        Command::List { tag } => return list(&content, tag.as_deref(), args.json),
        Command::Add {
            tag,
            date,
            source,
            text,
        } => vec![Op::Add {
            tag,
            text: text.join(" "),
            date,
            source,
        }],
        Command::Update { id, date, text } => vec![Op::Update {
            id,
            text: text.join(" "),
            date,
        }],
        Command::Done { id, date } => vec![Op::Done { id, date }],
        Command::Drop { id, reason, date } => vec![Op::Drop { id, reason, date }],
        Command::Retag { id, tag } => vec![Op::Retag { id, tag }],
        Command::Apply { file } => {
            let mut raw = String::new();
            if file == "-" {
                std::io::stdin().lock().read_to_string(&mut raw)?;
            } else {
                raw = std::fs::read_to_string(&file)
                    .with_context(|| format!("Could not read {file}."))?;
            }
            let ops: Vec<Op> =
                serde_json::from_str(&raw).context("Pass a JSON array of inbox operations.")?;
            ensure!(!ops.is_empty(), "The batch has no operations.");
            ops
        }
    };
    let (updated, results) = batch(&content, &ops, today)?;
    save(&root, &content, &updated)?;
    if args.json {
        println!("{}", json!({ "results": results }));
    } else {
        for result in &results {
            println!("{}", result["summary"].as_str().unwrap_or_default());
        }
    }
    Ok(())
}

/// Apply every operation in order to `content`, or fail without a result.
fn batch(content: &str, ops: &[Op], today: Date) -> Result<(String, Vec<Value>)> {
    let errors = |text: &str| check(text).iter().filter(|i| i.error).count();
    let before = errors(content);
    let mut text = content.to_owned();
    let mut results = Vec::new();
    for (n, op) in ops.iter().enumerate() {
        let (next, result) = apply(&text, op, today).map_err(|e| {
            let step = if ops.len() > 1 {
                format!("Operation {}: ", n + 1)
            } else {
                String::new()
            };
            anyhow::anyhow!("{step}{e:#} Nothing was changed.")
        })?;
        text = next;
        results.push(result);
    }
    ensure!(
        errors(&text) <= before,
        "The edit would leave the inbox invalid. Nothing was changed. Run collie-server inbox validate."
    );
    Ok((text, results))
}

fn day(date: Option<&str>, today: Date) -> Result<String> {
    Ok(match date {
        Some(d) => d
            .parse::<Date>()
            .ok()
            .filter(|_| d.len() == 10)
            .with_context(|| format!("Use a date as YYYY-MM-DD, not {d}."))?
            .to_string(),
        None => today.to_string(),
    })
}

fn tag_name(raw: &str) -> Result<&'static str> {
    match raw
        .trim()
        .trim_start_matches('#')
        .to_ascii_lowercase()
        .as_str()
    {
        "mine" => Ok("mine"),
        "waiting" => Ok("waiting"),
        "fyi" => Ok("fyi"),
        _ => bail!("Use the tag mine, waiting or fyi."),
    }
}

/// Text for one line: no line breaks, IDs, tags or emphasis markers that
/// would change how the line parses.
fn text(raw: &str, what: &str) -> Result<String> {
    let text = inbox::line(raw, 4000);
    ensure!(!text.is_empty(), "The {what} is empty.");
    ensure!(
        inbox::blocks(&text).is_empty(),
        "Leave the ^ID out of the {what}; the command manages IDs."
    );
    ensure!(
        !inbox::TAG.is_match(&text),
        "Leave tags out of the {what}; use --tag or retag."
    );
    Ok(text)
}

fn find(doc: &Document, id: &str) -> Result<(usize, inbox::Task)> {
    let key = id.trim().trim_start_matches('^');
    let mut found = doc
        .items()?
        .into_iter()
        .filter(|(_, t)| t.block.as_ref().is_some_and(|b| b.id == key) || t.id == key)
        .collect::<Vec<_>>();
    match found.len() {
        1 => Ok(found.pop().unwrap()),
        0 => bail!("No open item has the ID ^{key}. Run collie-server inbox list."),
        _ => bail!(
            "The ID ^{key} is on more than one open line. Run collie-server inbox validate --fix."
        ),
    }
}

/// Replace line `index`, keeping its original line ending.
fn replace(doc: &mut Document, index: usize, line: String) {
    let ending = splice::eol(&doc.lines[index]).unwrap_or_default();
    doc.lines[index] = format!("{line}{ending}");
}

fn with_block(body: &str, block: Option<&str>) -> String {
    match block {
        Some(id) => format!("{} ^{id}", body.trim_end()),
        None => body.trim_end().to_owned(),
    }
}

static LEAD: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(\s*- \[ \][ \t]+(?:\d{4}-\d{2}(?:-\d{2})?[ \t]+)?)").unwrap());

fn apply(content: &str, op: &Op, today: Date) -> Result<(String, Value)> {
    let mut doc = Document::new(content);
    Ok(match op {
        Op::Add {
            tag,
            text: raw,
            date,
            source,
        } => {
            let tag = tag_name(tag)?;
            let body = text(raw, "text")?;
            let mut line = format!("- [ ] {} #{tag} {body}", day(date.as_deref(), today)?);
            if let Some(source) = source {
                let page = inbox::line(
                    source
                        .trim()
                        .trim_start_matches("[[")
                        .trim_end_matches("]]"),
                    180,
                );
                ensure!(
                    !page.is_empty() && !page.contains(['[', ']']),
                    "Pass the source as a page title, such as \"2026-11-24 Planning\"."
                );
                line.push_str(&format!(" - [[{page}]]"));
            }
            let items = doc.items()?;
            let same = splice::text_id(&line);
            if let Some((i, _)) = items.iter().find(|(i, _)| {
                same.is_some() && splice::text_id(splice::strip(&doc.lines[*i])) == same
            }) {
                bail!(
                    "Line {} already has this text. Use update to add to it.",
                    i + 1
                );
            }
            let id = inbox::fresh_block(&doc.taken())?;
            line = with_block(&line, Some(&id));
            let at = splice::slot(&doc, &items, tag)?;
            doc.insert(at, line);
            (
                doc.finish(),
                json!({"op":"add","id":id,"line":at+1,"summary":format!("Added ^{id} on line {}", at + 1)}),
            )
        }
        Op::Update {
            id,
            text: raw,
            date,
        } => {
            let (i, task) = find(&doc, id)?;
            let note = text(raw, "update")?;
            let (body, block) = inbox::split_block(splice::strip(&doc.lines[i]));
            let line = format!(
                "{} **Update {}:** {note}",
                body.trim_end(),
                day(date.as_deref(), today)?
            );
            let block = block.map(|b| b.id);
            replace(&mut doc, i, with_block(&line, block.as_deref()));
            let shown = label(&task);
            (
                doc.finish(),
                json!({"op":"update","id":block,"line":i+1,"summary":format!("Updated {shown}")}),
            )
        }
        Op::Done { id, date } | Op::Drop { id, date, .. } => {
            let (i, task) = find(&doc, id)?;
            let reason = match op {
                Op::Drop {
                    reason: Some(r), ..
                } => Some(splice::reason(r).context("The reason has no text after cleanup.")?),
                _ => None,
            };
            let how = match op {
                Op::Done { .. } => Close::Done,
                _ => Close::Drop(reason.as_deref()),
            };
            let item = json!({"line": i + 1, "id": task.id});
            let (updated, _) = splice::close(content, &item, &day(date.as_deref(), today)?, how)?;
            let (verb, name) = match how {
                Close::Done => ("Done", "done"),
                Close::Drop(_) => ("Dropped", "drop"),
            };
            let shown = label(&task);
            (
                updated,
                json!({"op":name,"id":task.block.map(|b| b.id),"summary":format!("{verb} {shown}")}),
            )
        }
        Op::Retag { id, tag } => {
            let (i, task) = find(&doc, id)?;
            let tag = tag_name(tag)?;
            let shown = label(&task);
            if task.tag == tag && inbox::TAG.is_match(&doc.lines[i]) {
                return Ok((
                    content.to_owned(),
                    json!({"op":"retag","id":task.block.map(|b| b.id),"summary":format!("{shown} is already #{tag}")}),
                ));
            }
            let raw = splice::strip(&doc.lines[i]).to_owned();
            let line = if let Some(m) = inbox::TAG.captures(&raw).and_then(|c| c.get(1)) {
                format!("{}#{tag}{}", &raw[..m.start()], &raw[m.end()..])
            } else {
                let lead = LEAD.find(&raw).context("That line has no checkbox.")?;
                format!("{}#{tag} {}", lead.as_str(), &raw[lead.end()..])
            };
            doc.lines.remove(i);
            let items = doc.items()?;
            let at = splice::slot(&doc, &items, tag)?;
            doc.insert(at, line);
            (
                doc.finish(),
                json!({"op":"retag","id":task.block.map(|b| b.id),"line":at+1,"summary":format!("Retagged {shown} as #{tag}")}),
            )
        }
    })
}

fn label(task: &inbox::Task) -> String {
    let title = inbox::line(&task.title, 60);
    match &task.block {
        Some(b) => format!("^{} {title}", b.id),
        None => title,
    }
}

/// Pick the checkout: --notes, then the nearest directory above the current
/// one with wiki/inbox.md, then notes_root from today.json.
fn root(explicit: Option<&Path>) -> Result<PathBuf> {
    let has = |p: &Path| p.join("wiki").join("inbox.md").is_file();
    if let Some(path) = explicit {
        let path = path
            .canonicalize()
            .with_context(|| format!("{} does not exist.", path.display()))?;
        ensure!(has(&path), "{} has no wiki/inbox.md.", path.display());
        return Ok(path);
    }
    if let Ok(cwd) = std::env::current_dir()
        && let Some(dir) = cwd.ancestors().find(|d| has(d))
    {
        return Ok(dir.canonicalize()?);
    }
    if let Some(root) = notes::settings()?.root
        && has(&root)
    {
        return Ok(root);
    }
    bail!("No wiki/inbox.md found. Pass --notes or set notes_root in today.json.")
}

/// Replace the inbox atomically, refusing if it changed since it was read.
fn save(root: &Path, before: &str, after: &str) -> Result<()> {
    if before == after {
        return Ok(());
    }
    ensure!(
        after.len() <= 1024 * 1024,
        "The updated inbox would exceed the notes file limit."
    );
    let wiki = root.join("wiki");
    let target = wiki.join("inbox.md");
    let meta = std::fs::symlink_metadata(&target)?;
    ensure!(
        meta.file_type().is_file(),
        "wiki/inbox.md must be a regular file."
    );
    let mut file = tempfile::Builder::new()
        .prefix(".inbox.md.")
        .tempfile_in(&wiki)?;
    file.write_all(after.as_bytes())?;
    file.as_file().set_permissions(meta.permissions())?;
    file.as_file().sync_all()?;
    ensure!(
        inbox::contents(root)? == before,
        "wiki/inbox.md changed while editing. Nothing was changed; run the command again."
    );
    file.persist(&target)?;
    Ok(())
}

#[derive(Debug, PartialEq, Eq)]
struct Issue {
    line: usize,
    error: bool,
    message: String,
}

fn check(content: &str) -> Vec<Issue> {
    let doc = Document::new(content);
    let mut issues = Vec::new();
    let mut flag = |line: usize, error: bool, message: String| {
        issues.push(Issue {
            line,
            error,
            message,
        })
    };
    let mut headings = HashMap::<&str, Vec<usize>>::new();
    let mut seen = HashMap::<String, usize>::new();
    let mut texts = HashMap::<String, usize>::new();
    let mut open = false;
    for (index, raw) in doc.lines.iter().enumerate() {
        let n = index + 1;
        let line = splice::strip(raw);
        if let Some(heading) = line.strip_prefix("## ") {
            let heading = heading.trim();
            open = heading.eq_ignore_ascii_case("open");
            for name in ["Open", "Done"] {
                if heading.eq_ignore_ascii_case(name) {
                    headings.entry(name).or_default().push(n);
                }
            }
            continue;
        }
        let ids = inbox::blocks(line);
        if ids.len() > 1 {
            flag(n, true, "has more than one ^ID.".into());
        }
        for (_, id) in &ids {
            match seen.get(*id) {
                Some(first) => flag(n, true, format!("repeats the ID ^{id} from line {first}.")),
                None => {
                    seen.insert((*id).to_owned(), n);
                }
            }
        }
        if !open {
            continue;
        }
        let trimmed = line.trim_start();
        if ["- [x]", "- [X]", "- [-]"]
            .iter()
            .any(|m| trimmed.starts_with(m))
        {
            flag(n, false, "is closed but still under ## Open.".into());
            continue;
        }
        if !trimmed.starts_with("- [ ]") {
            continue;
        }
        let Some(task) = splice::task(line) else {
            flag(n, true, "has a checkbox but no task text.".into());
            continue;
        };
        match &task.block {
            None => flag(
                n,
                true,
                "has no ^ID. Run collie-server inbox validate --fix.".into(),
            ),
            Some(b) if !b.trailing => flag(
                n,
                true,
                format!(
                    "must end with its ID ^{}. Run collie-server inbox validate --fix.",
                    b.id
                ),
            ),
            _ => (),
        }
        if task.raised.is_none() && task.due.is_none() {
            flag(n, false, "has no date.".into());
        }
        if !inbox::TAG.is_match(line) {
            flag(n, false, "has no tag, so Today treats it as #fyi.".into());
        }
        if let Some(same) = splice::text_id(line) {
            match texts.get(&same) {
                Some(first) => flag(n, false, format!("has the same text as line {first}.")),
                None => {
                    texts.insert(same, n);
                }
            }
        }
    }
    match headings.get("Open").map_or(0, Vec::len) {
        0 => flag(0, true, "needs a ## Open section.".into()),
        1 => (),
        _ => flag(
            headings["Open"][1],
            true,
            "is a second ## Open section.".into(),
        ),
    }
    if let Some(done) = headings.get("Done").filter(|d| d.len() > 1) {
        flag(done[1], true, "is a second ## Done section.".into());
    }
    issues.sort_by_key(|i| i.line);
    issues
}

/// The result of `fix`: the new text, the Today IDs that changed (old to
/// new) and how many lines were rewritten.
struct Fixed {
    text: String,
    remap: Vec<(String, String)>,
    changed: usize,
}

/// Give every open task an ID at the end of its line and re-ID repeats.
fn fix(content: &str) -> Result<Fixed> {
    let mut doc = Document::new(content);
    let open = doc.open()?;
    let mut taken = doc.taken();
    let mut seen = HashSet::new();
    let mut remap = Vec::new();
    let mut changed = 0;
    for index in 0..doc.lines.len() {
        let line = splice::strip(&doc.lines[index]).to_owned();
        let ids = inbox::blocks(&line);
        let task = (open.contains(&index) && line.trim_start().starts_with("- [ ]"))
            .then(|| splice::task(&line))
            .flatten();
        let (body, block) = inbox::split_block(&line);
        let mut fresh = || -> Result<String> {
            let id = inbox::fresh_block(&taken)?;
            taken.insert(id.clone());
            Ok(id)
        };
        let updated = match block {
            _ if ids.len() > 1 => None,
            Some(b) if seen.contains(&b.id) => Some(with_block(&body, Some(&fresh()?))),
            Some(b) => {
                seen.insert(b.id.clone());
                (!b.trailing).then(|| with_block(&body, Some(&b.id)))
            }
            None if task.is_some() => Some(with_block(&line, Some(&fresh()?))),
            None => None,
        };
        let Some(updated) = updated else {
            continue;
        };
        if let Some(b) = inbox::split_block(&updated).1 {
            seen.insert(b.id);
        }
        changed += 1;
        if let (Some(old), Some(new)) = (&task, splice::task(&updated))
            && old.id != new.id
        {
            remap.push((old.id.clone(), new.id));
        }
        replace(&mut doc, index, updated);
    }
    Ok(Fixed {
        text: doc.finish(),
        remap,
        changed,
    })
}

fn validate(root: &Path, content: &str, fix_it: bool, as_json: bool) -> Result<()> {
    let (content, remap, changed) = if fix_it {
        let Fixed {
            text,
            remap,
            changed,
        } = fix(content)?;
        save(root, content, &text)?;
        (text, remap, changed)
    } else {
        (content.to_owned(), Vec::new(), 0)
    };
    let issues = check(&content);
    let errors = issues.iter().filter(|i| i.error).count();
    if as_json {
        let list = |error: bool| {
            issues
                .iter()
                .filter(|i| i.error == error)
                .map(|i| json!({"line":i.line,"message":i.message}))
                .collect::<Vec<_>>()
        };
        let remap: serde_json::Map<_, _> = remap
            .into_iter()
            .map(|(a, b)| (a, Value::String(b)))
            .collect();
        println!(
            "{}",
            json!({"errors":list(true),"warnings":list(false),"fixed":changed,"today_ids":remap})
        );
    } else {
        if fix_it {
            println!("Fixed {changed} line(s).");
        }
        for issue in &issues {
            let kind = if issue.error { "error" } else { "warning" };
            println!(
                "wiki/inbox.md:{}: {kind}: Line {} {}",
                issue.line, issue.line, issue.message
            );
        }
        println!("{errors} error(s), {} warning(s).", issues.len() - errors);
    }
    if errors > 0 {
        std::process::exit(1);
    }
    Ok(())
}

fn list(content: &str, tag: Option<&str>, as_json: bool) -> Result<()> {
    let tag = tag.map(tag_name).transpose()?;
    let doc = Document::new(content);
    let items: Vec<_> = doc
        .items()?
        .into_iter()
        .filter(|(_, t)| tag.is_none_or(|g| t.tag == g))
        .collect();
    if as_json {
        let rows: Vec<_> = items
            .iter()
            .map(|(i, t)| {
                json!({"id":t.block.as_ref().map(|b| &b.id),"today_id":t.id,"line":i+1,"tag":t.tag,
                "title":t.title,"raised":t.raised.map(|d| d.to_string()),"due":t.due.map(|d| d.to_string()),
                "source":t.source,"updates":t.updates.len()})
            })
            .collect();
        println!("{}", Value::Array(rows));
        return Ok(());
    }
    for (i, t) in &items {
        let id = t
            .block
            .as_ref()
            .map_or_else(|| "(no ID)".to_owned(), |b| format!("^{}", b.id));
        let date = t
            .due
            .or(t.raised)
            .map(|d| d.to_string())
            .unwrap_or_default();
        println!(
            "{id:<8} #{:<7} {date:<10} {} (line {})",
            t.tag,
            inbox::line(&t.title, 80),
            i + 1
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const INBOX: &str = "# Inbox\n\n## Open\n\n- [ ] 2026-11-02 #mine Renew the staging certificate - [[2026-11-02 Planning]]\n- [ ] 2026-11-03 #waiting Ask ops about DNS ^ab12cd\n- [ ] 2026-11-04 #fyi Watch the release train\n\n## Done\n\n- [x] 2026-10-01 #mine Ship the beta **Done 2026-10-20.**\n";

    fn day() -> Date {
        "2026-11-24".parse().unwrap()
    }

    #[test]
    fn fix_adds_ids_and_validate_then_passes() -> Result<()> {
        let errors = check(INBOX).into_iter().filter(|i| i.error).count();
        assert_eq!(errors, 2);
        let Fixed {
            text: fixed,
            remap,
            changed,
        } = fix(INBOX)?;
        assert_eq!(changed, 2);
        assert_eq!(remap.len(), 2);
        assert!(check(&fixed).iter().all(|i| !i.error));
        assert!(fixed.contains("Ask ops about DNS ^ab12cd\n"));
        // Fixing again is a no-op.
        assert_eq!(fix(&fixed)?.text, fixed);
        Ok(())
    }

    #[test]
    fn fix_moves_misplaced_ids_and_reids_repeats() -> Result<()> {
        let text = "## Open\n- [ ] 2026-11-02 #mine First ^aa11bb - [[Page]]\n- [ ] 2026-11-03 #mine Second ^aa11bb\n";
        let issues = check(text);
        assert!(issues.iter().any(|i| i.message.contains("must end")));
        assert!(issues.iter().any(|i| i.message.contains("repeats")));
        let fixed = fix(text)?.text;
        assert!(fixed.contains("First - [[Page]] ^aa11bb\n"));
        assert!(!fixed.contains("Second ^aa11bb"));
        assert!(check(&fixed).iter().all(|i| !i.error));
        Ok(())
    }

    #[test]
    fn batch_edits_keep_ids_last_and_fail_as_a_whole() -> Result<()> {
        let base = fix(INBOX)?.text;
        let ops: Vec<Op> = serde_json::from_value(json!([
            {"op":"add","tag":"waiting","text":"Hear back on the vendor quote","source":"[[2026-11-20 Sync]]"},
            {"op":"update","id":"ab12cd","text":"Ops replied; waiting on the record change","date":"2026-11-21"},
            {"op":"retag","id":"ab12cd","tag":"mine"}
        ]))?;
        let (text, results) = batch(&base, &ops, day())?;
        let added = results[0]["id"].as_str().unwrap();
        assert!(text.contains(&format!(
            "- [ ] 2026-11-24 #waiting Hear back on the vendor quote - [[2026-11-20 Sync]] ^{added}\n"
        )));
        assert!(text.contains(
            "- [ ] 2026-11-03 #mine Ask ops about DNS **Update 2026-11-21:** Ops replied; waiting on the record change ^ab12cd\n"
        ));
        // #mine items come first, so the retagged line moved above #waiting.
        let mine = text.find("Ask ops").unwrap();
        assert!(mine < text.find("vendor quote").unwrap());
        assert!(check(&text).iter().all(|i| !i.error));
        let parsed = inbox::parse(&text);
        let dns = parsed
            .values()
            .find(|t| t.title.starts_with("Ask ops"))
            .unwrap();
        assert_eq!(dns.id, inbox::block_identifier("ab12cd"));
        assert_eq!(dns.updates.len(), 1);

        let failing: Vec<Op> = serde_json::from_value(json!([
            {"op":"done","id":"ab12cd"},
            {"op":"done","id":"zz99zz"}
        ]))?;
        let error = batch(&base, &failing, day()).unwrap_err();
        assert!(format!("{error:#}").starts_with("Operation 2: No open item"));
        Ok(())
    }

    #[test]
    fn done_and_drop_move_lines_and_reopen_restores_them() -> Result<()> {
        let base = fix(INBOX)?.text;
        let ops: Vec<Op> = serde_json::from_value(json!([
            {"op":"drop","id":"ab12cd","reason":"Ops **moved** DNS ^zz11zz elsewhere","date":"2026-11-24"}
        ]))?;
        let (text, _) = batch(&base, &ops, day())?;
        assert!(text.contains(
            "- [-] 2026-11-03 #waiting Ask ops about DNS **Dropped 2026-11-24:** Ops moved DNS elsewhere ^ab12cd\n"
        ));
        let id = inbox::block_identifier("ab12cd");
        let doc = Document::new(&base);
        let index = doc
            .items()?
            .into_iter()
            .find(|(_, t)| t.id == id)
            .unwrap()
            .0;
        let item = json!({"line": index + 1, "id": id});
        for how in [
            Close::Done,
            Close::Drop(None),
            Close::Drop(Some("Not needed")),
        ] {
            let (closed, edit) = splice::close(&base, &item, "2026-11-24", how)?;
            assert_eq!(splice::reopen(&closed, &id, &edit)?, base);
        }
        Ok(())
    }

    #[test]
    fn add_refuses_duplicates_and_inline_tags() -> Result<()> {
        let base = fix(INBOX)?.text;
        for op in [
            json!({"op":"add","tag":"mine","text":"Renew the staging certificate"}),
            json!({"op":"add","tag":"mine","text":"Fix it #waiting"}),
            json!({"op":"add","tag":"later","text":"Something"}),
            json!({"op":"add","tag":"mine","text":"Something ^ab12cd"}),
        ] {
            let ops: Vec<Op> = serde_json::from_value(json!([op]))?;
            assert!(batch(&base, &ops, day()).is_err(), "{op}");
        }
        Ok(())
    }
}
