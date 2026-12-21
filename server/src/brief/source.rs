//! Match the notes editor's read rules for existing JSON and Markdown briefs.
//! Only publication of a new JSON document requires full schema validation.
use super::Producer;
use crate::notes;
use anyhow::{Result, ensure};
use jiff::civil::{Date, Weekday};
use rustix::fs::{AtFlags, statat};
use serde_json::Value;
use std::{
    fs,
    io::Read,
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

pub(super) fn inbox(root: &Path) -> Result<()> {
    let folder = notes::folder(root, Path::new("wiki"))?;
    notes::read_at(&folder, "inbox.md", 1024 * 1024)?;
    Ok(())
}

pub(super) fn signature(root: &Path, day: &str) -> Result<Option<String>> {
    let folder = match notes::folder(root, Path::new("briefs")) {
        Ok(dir) => dir,
        Err(err) if err.downcast_ref::<rustix::io::Errno>() == Some(&rustix::io::Errno::NOENT) => {
            return Ok(None);
        }
        Err(err) => return Err(err),
    };
    for suffix in [".json", ".md"] {
        let meta = match statat(&folder, format!("{day}{suffix}"), AtFlags::SYMLINK_NOFOLLOW) {
            Ok(m) => m,
            Err(rustix::io::Errno::NOENT) => continue,
            Err(e) => return Err(e.into()),
        };
        let stamp = i128::from(meta.st_mtime) * 1_000_000_000 + i128::from(meta.st_mtime_nsec);
        return Ok(Some(format!(
            "{suffix}:{}:{}:{}:{stamp}",
            meta.st_dev, meta.st_ino, meta.st_size
        )));
    }
    Ok(None)
}

pub(super) fn readable(root: &Path, day: &str, signature: &str) -> Result<()> {
    let folder = notes::folder(root, Path::new("briefs"))?;
    let json = signature.starts_with(".json:");
    let suffix = if json { "json" } else { "md" };
    let body = notes::read_at(&folder, &format!("{day}.{suffix}"), 1024 * 1024)?;
    if json {
        let data: Value = serde_json::from_str(&body)?;
        ensure!(
            data["version"].as_i64() == Some(1) && data["date"] == day,
            "Invalid saved brief"
        );
    }
    Ok(())
}

fn scan(root: &Path, now: i64) -> Result<Vec<String>> {
    let cutoff =
        SystemTime::UNIX_EPOCH + Duration::from_secs(now.saturating_sub(30 * 86400).max(0) as u64);
    let mut candidates = Vec::new();
    let mut dirs = vec![PathBuf::from("raw")];
    while let Some(folder) = dirs.pop() {
        let dir = root.join(&folder);
        if !dir.symlink_metadata()?.is_dir() {
            continue;
        }
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            let path = folder.join(entry.file_name());
            let meta = entry.metadata()?;
            if meta.is_dir() {
                dirs.push(path)
            } else if meta.is_file()
                && path.extension().is_some_and(|s| s == "md")
                && meta.modified()? >= cutoff
            {
                candidates.push((meta.modified()?, path.to_string_lossy().into_owned()))
            }
        }
    }
    candidates.sort();
    let mut pending: Vec<_> = candidates.into_iter().map(|(_, s)| s).collect();
    let sources = root.join("wiki/sources");
    if !pending.is_empty() && sources.is_dir() && !sources.is_symlink() {
        for page in fs::read_dir(sources)? {
            let page = page?;
            if !page.file_type()?.is_file() || page.path().extension().is_none_or(|s| s != "md") {
                continue;
            }
            let mut file = fs::OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
                .open(page.path())?;
            ensure!(file.metadata()?.is_file(), "Invalid source page");
            // Preserve enough overlap to match a citation crossing a read
            // boundary without retaining an entire source page in memory.
            let overlap = pending.iter().map(String::len).max().unwrap_or_default();
            let mut bytes = vec![0; 65536 + overlap];
            let mut kept = 0;
            while !pending.is_empty() {
                let n = file.read(&mut bytes[kept..])?;
                if n == 0 {
                    break;
                }
                let end = kept + n;
                let text = String::from_utf8_lossy(&bytes[..end]);
                pending.retain(|path| !text.contains(path.as_str()));
                kept = end.min(overlap);
                bytes.copy_within(end - kept..end, 0);
            }
            if pending.is_empty() {
                break;
            }
        }
    }
    Ok(pending)
}

pub(super) fn pending(root: &Path, now: i64) -> Vec<String> {
    scan(root, now).unwrap_or_default()
}

pub(super) fn prompt(config: &Producer, day: Date, identifier: &str, ingest: &[String]) -> String {
    let brief = config.root.join("briefs").join(format!("{day}.json"));
    let brief = brief.display();
    let skill = config.skill.display();
    let extra = if day.weekday() == Weekday::Monday {
        " Use a 72-hour look-back on Monday."
    } else {
        ""
    };
    let beyond = if ingest.is_empty() {
        ""
    } else {
        " beyond the ingest above"
    };
    let first = if ingest.is_empty() {
        String::new()
    } else {
        let (count, object) = if ingest.len() == 1 {
            ("a note has".to_owned(), "it")
        } else {
            (
                format!("{} notes have", ingest.len()),
                "them, oldest first,",
            )
        };
        let listing = format!("- {}", ingest.join("\n- "));
        format!(
            r#"First, before the brief: {count} come in that no source page cites yet. Ingest {object} with the auto-ingest workflow in CLAUDE.md (read CLAUDE.md first), committing as it says, so the wiki and wiki/inbox.md are current when you gather the brief:
{listing}
This run is unattended. Where CLAUDE.md would have you stop and ask me (a source you are unsure is in scope), leave that source out, carry on with the rest and name it in sources_note; give the workflow's report in chat without waiting for me. Then write the brief. Its did rows cover these meetings too, through their source pages.

"#
        )
    };
    format!(
        r#"{first}Write my standup brief for {day} in the Rex host's local timezone.{extra}
Follow the instructions in {skill} for gathering and synthesis. Its chat-only output rule is overridden for this one brief.

Write version 1 JSON. Run `collie-hq brief-example --date {day}` for a valid example and the required fields. The window and generated_at need timezone offsets.
Use did for work themes, one row per theme with a two-to-six-word title and concise plain sentences. Put calendar events with offset times in outlook.meetings and other next steps in outlook.next. Put action items in items with a mine, waiting or fyi tag and a source, excluding items already in wiki/inbox.md and PRs only awaiting my review. Use sources_note to mention unavailable sources.
Rows and items have a refs array, empty when no evidence link is available. A session ref has kind, label, full lowercase session_id and optional session_name. A PR ref has kind pr, label, repo, number and optional url. A Jira ref has kind jira, label, key and url. Use kind slack, meeting, doc or url with a label and HTTP(S) URL. A meeting has title, at and optional note and url.
Write a private temporary file outside the notes repository. Run `collie-hq check-brief --date {day} FILE` and fix any errors. Then run `collie-hq publish-brief --run {identifier} FILE` once to save it atomically to {brief}. Do not change any other notes files{beyond}, commit the brief, or send it anywhere. After publication, say it is saved."#
    )
}
