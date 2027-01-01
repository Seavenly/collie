//! File totals describe recorded edit requests, not the current working tree.
use super::*;
use crate::{
    theme,
    ui::{self, chrome_button, color, type_scale},
};
use collie_protocol::chat::Kind;
use rune::{El, col, row, text};
use std::collections::BTreeMap;

#[derive(Default)]
struct Counts {
    added: usize,
    removed: usize,
    edits: usize,
}
fn files(entries: &[&Entry]) -> BTreeMap<String, Counts> {
    let mut files = BTreeMap::new();
    for e in entries.iter().filter(|e| e.kind == Kind::Patch) {
        let mut current = None;
        for (i, line) in e.text.lines().enumerate() {
            let name = if e.title == "Patch" {
                ["*** Update File: ", "*** Add File: ", "*** Delete File: "]
                    .into_iter()
                    .find_map(|s| line.strip_prefix(s))
            } else {
                (i == 0).then_some(line)
            };
            if let Some(path) = name.filter(|p| !p.is_empty() && p.len() < 4096) {
                let entry = files.entry(path.to_owned()).or_insert_with(Counts::default);
                entry.edits += 1;
                current = Some(entry);
            } else if let Some(count) = &mut current {
                if e.title == "Write" || line.starts_with('+') {
                    count.added += 1;
                } else if line.starts_with('-') {
                    count.removed += 1;
                }
            }
        }
    }
    files
}

pub(super) fn summary(entries: &[&Entry], a: &server_api::Agent, archive: bool, h: f32) -> El {
    let files = files(entries);
    let mut summary = col().w_full().min_w(0.).gap(3.);
    if files.is_empty() {
        return summary;
    }
    let count = files.len();
    summary = summary.child(ui::label(if count == 1 {
        "1 file in these edits".to_owned()
    } else {
        format!("{count} files in these edits")
    }));
    for (i, (path, totals)) in files.iter().enumerate() {
        let file = path.clone();
        let owner = a.id.clone();
        let root = a.checkout_root.clone();
        let relative = root.as_ref().and_then(|r| {
            let p = std::path::Path::new(&file);
            let p = if p.is_absolute() {
                p.strip_prefix(r).ok()?
            } else {
                p
            };
            p.components()
                .all(|c| matches!(c, std::path::Component::Normal(_)))
                .then(|| p.to_str().unwrap_or_default().to_owned())
        });
        let can_open = !archive && relative.is_some();
        let line = row()
            .w_full()
            .min_w(0.)
            .gap(6.)
            .items_center()
            .child(
                text(&file)
                    .font(type_scale::body())
                    .color(color(if can_open { theme::LINK } else { theme::TEXT }))
                    .grow(1.)
                    .min_w(0.)
                    .truncate_middle()
                    .help_when_truncated(&file),
            )
            .child(
                text(format!("+{}", totals.added))
                    .font(type_scale::metadata())
                    .color(color(theme::ANSI_BRIGHT_GREEN)),
            )
            .child(
                text(format!("-{}", totals.removed))
                    .font(type_scale::metadata())
                    .color(color(theme::ERROR_TEXT)),
            );
        if can_open {
            summary = summary.child(
                chrome_button(&format!("chat-file/{i}"), "", false, move |s, tx| {
                    if visible(s)
                        && let Some(a) =
                            agent(s).filter(|a| a.id == owner && a.checkout_root == root)
                        && let Some(root) = &root
                    {
                        s.open_local_diff(
                            a.target.clone(),
                            root.clone(),
                            collie::worktree::DiffScope::Unstaged,
                            relative.clone(),
                            tx,
                        );
                    }
                })
                .label(format!("Review unstaged changes to {path}"))
                .w_full()
                .h(h)
                .child(line),
            );
        } else {
            summary = summary.child(line.h(24.));
        }
    }
    summary.child(ui::divider())
}
