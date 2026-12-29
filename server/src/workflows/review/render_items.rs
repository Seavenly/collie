//! Ranked, independently checked overview. All provider text stays literal.
use super::*;

pub(super) fn introduction(v: &V, md: &mut String, html: &mut String) -> Result<()> {
    let items = v["items"].as_array().context("Missing overview items")?;
    let overview = text(&v["overview"]);
    writeln!(md, "\n## What changed\n\n{}", literal(overview))?;
    let (lead, rest) = overview.split_once("\n\n").unwrap_or((overview, ""));
    write!(html, r#"<p class="lead">{}</p>"#, esc(lead))?;
    if !rest.is_empty() {
        write!(
            html,
            "<details><summary>Full walkthrough</summary><p>{}</p></details>",
            esc(rest)
        )?;
    }
    let notes = v["page_check"]["annotations"].as_array();
    let open = notes
        .into_iter()
        .flatten()
        .filter(|n| n["state"] == "open")
        .collect::<Vec<_>>();
    if !open.is_empty() {
        html.push_str(r#"<details class="attention"><summary>Disputed claims ("#);
        write!(html, "{})</summary>", open.len())?;
        for note in open {
            let id = text(&note["id"]);
            let name = items
                .iter()
                .find(|item| format!("item.{}", text(&item["id"])) == id)
                .map(|item| text(&item["title"]))
                .unwrap_or(id);
            let evidence = note["recheck"]["evidence"]
                .as_str()
                .unwrap_or(text(&note["evidence"]));
            write!(html, "<p><b>{}</b> {}</p>", esc(name), esc(evidence))?;
        }
        html.push_str("</details>");
    }
    if let Some((_, figure)) = featured(v) {
        write!(html, r#"<div id="picture">{figure}</div>"#)?;
    }
    html.push_str("<details><summary>Review effort and overview checks</summary>");
    annotation(v, md, html, "takeaway")?;
    let effort = text(&v["effort"]);
    writeln!(md, "\n**Review effort** {}", literal(effort))?;
    write!(
        html,
        r#"<p class="effort"><b>Review effort</b> {}</p>"#,
        esc(effort)
    )?;
    annotation(v, md, html, "effort")?;
    html.push_str(
        r#"</details><h2>Key changes</h2><nav aria-label="Key changes"><ol class="topics">"#,
    );
    for (i, item) in items.iter().take(4).enumerate() {
        write!(
            html,
            r##"<li><a href="#change-{}">{}</a></li>"##,
            i + 1,
            esc(text(&item["title"]))
        )?;
    }
    html.push_str("</ol></nav>");
    Ok(())
}

// A disputed diagram must stay beside its evidence, never in the lead.
fn featured(v: &V) -> Option<(usize, String)> {
    let notes = v["page_check"]["annotations"].as_array()?;
    v["items"]
        .as_array()?
        .iter()
        .enumerate()
        .find_map(|(i, item)| {
            let key = format!("item.{}", text(&item["id"]));
            let note = notes.iter().find(|n| n["id"] == key)?;
            if note["state"] == "aligned"
                || (note["verdict"] == "supported" && note["state"] != "open")
            {
                Some((i, figures::diagram(item, i + 1)?))
            } else {
                None
            }
        })
}

pub(super) fn changes(v: &V, md: &mut String, html: &mut String) -> Result<()> {
    let items = v["items"].as_array().context("Missing overview items")?;
    writeln!(md, "\n## Changes and evidence")?;
    html.push_str(r#"<section id="changes"><h2>Changes and evidence</h2>"#);
    let notes = v["page_check"]["annotations"].as_array();
    if notes.is_none() {
        let status = if v["check_requested"] == true {
            "Overview check unavailable. These claims need inspection."
        } else {
            "Overview check disabled."
        };
        writeln!(md, "\n{status}")?;
        write!(html, r#"<p class="note">{status}</p>"#)?;
    }
    let lead = featured(v).map(|(i, _)| i);
    for (index, item) in items.iter().enumerate() {
        let n = index + 1;
        let title = text(&item["title"]);
        writeln!(md, "\n### {n}. {}\n", literal(title))?;
        write!(
            html,
            r#"<article id="change-{n}"><h3>{n}. {}</h3><div class="row">"#,
            esc(title)
        )?;
        let mut label = match text(&item["declared"]) {
            "declared" => "Declared in PR",
            "partly" => "Partly declared",
            "undeclared" => "Undeclared change",
            _ => "Intent unclear",
        }
        .to_string();
        if let Some(by) = item["raised_by"].as_str().filter(|s| !s.trim().is_empty()) {
            write!(label, " · Already raised by {by}")?;
        }
        let file = format!("{}:{}", text(&item["path"]), item["line"]);
        if item["anchored"] == true
            && let Ok(pin) = reference(v, item, true)
        {
            writeln!(md, "[{}](<{pin}>) · {}", literal(&file), literal(&label))?;
            write!(html, r#"<a href="{}">{}</a>"#, esc(&pin), esc(&file))?;
            if v["replay"] != true
                && let Ok(link) = reference(v, item, false)
            {
                write!(html, r#"<a href="{}">Open diff</a>"#, esc(&link))?;
            }
        } else {
            writeln!(
                md,
                "{} (unverified line) · {}",
                literal(&file),
                literal(&label)
            )?;
            write!(html, "<code>{} (unverified line)</code>", esc(&file))?;
        }
        write!(
            html,
            r#"<span class="meta">{}</span></div>"#,
            esc(&label)
        )?;
        if lead == Some(index) {
            html.push_str(r##"<a class="return" href="#picture">See comparison above</a>"##);
        } else if let Some(chart) = figures::diagram(item, n) {
            html.push_str(&chart);
        }
        html.push_str(r#"<div class="comparison">"#);
        for (name, key) in [
            ("Before", "before"),
            ("After", "after"),
            ("Decision", "decision"),
            ("Proof", "proof"),
        ] {
            let body = text(&item[key]);
            writeln!(md, "\n**{name}** {}", literal(body))?;
            let gap = if matches!(key, "before" | "after") {
                ""
            } else {
                " "
            };
            if key == "proof" {
                html.push_str("<details><summary>Proof and verification</summary>");
            }
            write!(html, "<p><b>{name}</b>{gap}{}</p>", figures::inline(body))?;
            if key == "proof" {
                html.push_str("</details>");
            }
            if key == "after" {
                html.push_str("</div>");
            }
        }
        if let Some(note) = notes.and_then(|list| {
            list.iter().find(|n| {
                n["id"] == format!("item.{}", text(&item["id"]))
                    || (n["state"].is_null() && n["id"] == item["id"])
            })
        }) {
            let verdict = text(&note["verdict"]);
            let kept = note["state"] == "kept" || note["response"] == "kept";
            let mut state = if kept {
                format!(
                    "Overview check · {verdict} · kept because {}",
                    text(&note["reason"])
                )
            } else if item["corrected"] == true {
                format!("Revised after check · originally {verdict}")
            } else if note["state"] == "reverted" {
                "Overview check · supported · original kept after a correction changed it"
                    .to_string()
            } else {
                format!("Overview check · {verdict}")
            };
            state.push_str(recheck(note));
            let mut evidence = text(&note["evidence"]).to_owned();
            if let Some(reply) = note["recheck"]["evidence"].as_str() {
                write!(evidence, " · Recheck: {reply}")?;
            }
            writeln!(md, "\n**{}** {}", literal(&state), literal(&evidence))?;
            let class = if note["state"] == "open" {
                "attention"
            } else if verdict == "supported"
                || item["corrected"] == true
                || note["state"] == "aligned"
            {
                "note"
            } else {
                "attention"
            };
            if class == "note" {
                html.push_str("<details><summary>Overview check</summary>");
            }
            write!(
                html,
                r#"<p class="{class}"><b>{}</b> {}"#,
                esc(&state),
                esc(&evidence)
            )?;
            if let Some(i) = v["findings"]
                .as_array()
                .and_then(|a| a.iter().position(|f| f["id"] == note["finding"]))
            {
                let n = i + 1;
                writeln!(
                    md,
                    "\nRelated finding {n} · {}",
                    literal(text(&note["finding"]))
                )?;
                write!(html, r##"<a href="#finding-{n}">Finding {n}</a>"##)?;
            }
            html.push_str("</p>");
            if class == "note" {
                html.push_str("</details>");
            }
        }
        html.push_str("</article>");
    }
    html.push_str("</section>");
    Ok(())
}

pub(super) fn ledger(v: &V, md: &mut String, html: &mut String) -> Result<()> {
    let entries = v["entries"].as_array().context("Missing entries")?;
    let total = v["candidate_total"]
        .as_u64()
        .unwrap_or(entries.len() as u64);
    let title = if v["ledger_corrected"] == true {
        "Behavior ledger · revised"
    } else {
        "Behavior ledger"
    };
    let count = if total == 1 && entries.len() == 1 {
        "1 removal candidate traced".to_owned()
    } else {
        format!("{} of {total} removal candidates traced", entries.len())
    };
    section(md, html, title, &count)?;
    for (label, statuses) in [
        ("Changed or lost guarantees", &["changed", "lost"][..]),
        ("Unverified guarantees", &["unverified"][..]),
        ("Retained or inapplicable", &["kept", "moot", "noise"][..]),
    ] {
        let mut group = entries
            .iter()
            .filter(|e| statuses.contains(&text(&e["status"])))
            .peekable();
        if group.peek().is_none() {
            continue;
        }
        writeln!(md, "\n### {label}")?;
        write!(html, "<h3>{label}</h3>")?;
        let quiet = statuses.contains(&"noise");
        if quiet {
            html.push_str("<details><summary>Show retained and inapplicable entries</summary>");
        }
        for entry in group {
            let path = text(&entry["path"]);
            let line = entry["old_line"].as_u64().unwrap_or_default();
            let file = format!("{path}:{line}");
            let status = format!("{} · {}", text(&entry["status"]), text(&entry["declared"]));
            html.push_str("<article>");
            if let Ok(url) = blob(v, &v["diff_base"], path, line) {
                write!(html, r#"<a href="{}">{}</a>"#, esc(&url), esc(&file))?;
                writeln!(md, "\n[{}](<{url}>) · {status}", literal(&file))?;
            } else {
                write!(html, "<code>{}</code>", esc(&file))?;
                writeln!(md, "\n{} · {status}", literal(&file))?;
            }
            let mut detail = format!(
                "{}\n{}",
                text(&entry["guarantee"]),
                text(&entry["evidence"])
            );
            if entry["status"] == "unverified" {
                write!(detail, "\nTo verify: {}", text(&entry["next_check"]))?;
            }
            write!(html, " · {}<p>{}</p>", esc(&status), esc(&detail))?;
            writeln!(md, "\n{}", literal(&detail))?;
            annotation(v, md, html, &format!("ledger.{}", text(&entry["id"])))?;
            html.push_str("</article>");
        }
        if quiet {
            html.push_str("</details>");
        }
    }
    Ok(())
}

pub(super) fn checks(v: &V, md: &mut String, html: &mut String) -> Result<()> {
    let notes = v["absences"].as_array().filter(|a| !a.is_empty());
    if let Some(rows) = notes {
        write!(
            html,
            "<details><summary>Absence checks ({})</summary>",
            rows.len()
        )?;
    }
    for a in notes.into_iter().flatten() {
        section(
            md,
            html,
            "Absence check",
            &format!("{}\n{}", text(&a["claim"]), text(&a["evidence"])),
        )?;
        annotation(v, md, html, &format!("absence.{}", text(&a["id"])))?;
    }
    if notes.is_some() {
        html.push_str("</details>");
    }
    Ok(())
}

fn annotation(v: &V, md: &mut String, html: &mut String, key: &str) -> Result<()> {
    let Some(note) = v["page_check"]["annotations"]
        .as_array()
        .and_then(|notes| notes.iter().find(|n| n["id"] == key))
    else {
        return Ok(());
    };
    let response = if note["response"].is_string() {
        &note["response"]
    } else {
        &note["state"]
    };
    let mut status = match (text(&note["state"]), text(response)) {
        ("reverted", _) => "Original kept · a correction changed this supported claim".to_string(),
        (_, "kept") => format!("Kept · {}", text(&note["reason"])),
        (_, "changed") => "Revised after check".to_string(),
        ("open", _) => "Open".to_string(),
        _ => return Ok(()),
    };
    status.push_str(recheck(note));
    let class = if note["state"] == "open" {
        "attention"
    } else {
        "note"
    };
    let mut detail = format!(
        "{status} · Originally {} · {}",
        text(&note["verdict"]),
        text(&note["evidence"])
    );
    if let Some(reply) = note["recheck"]["evidence"].as_str() {
        write!(detail, " · Recheck: {reply}")?;
    }
    write!(html, r#"<p class="{class}">{}</p>"#, esc(&detail))?;
    writeln!(md, "\n{}", literal(&detail))?;
    Ok(())
}

// Whether the verifier rechecked a revised or retained claim, and agreed.
fn recheck(note: &V) -> &'static str {
    match (text(&note["state"]), note["recheck"].is_object()) {
        ("aligned", _) => " · confirmed on recheck",
        ("open", true) => " · still disputed on recheck",
        ("changed" | "kept", _) => " · not rechecked",
        _ => "",
    }
}
