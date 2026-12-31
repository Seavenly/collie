//! Script-free, offline report. Both renderers use the same ordered and
//! explicitly selected findings as the pending review preview.
use super::*;
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use std::fmt::Write;
#[path = "figures.rs"]
pub(super) mod figures;
#[path = "render_items.rs"]
mod items;

fn esc(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

fn literal(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if "\\`*_[]<>|~".contains(c) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

fn blob(view: &V, revision: &V, path: &str, line: u64) -> Result<String> {
    let (repo, _) = coordinate(view["target"].as_str().context("Missing target")?)?;
    let commit = sha(revision)?;
    ensure!(valid_path(path) && line > 0, "Invalid file reference");
    let mut url = url::Url::parse(&format!("https://github.com/{repo}/blob/{commit}/"))?;
    url.path_segments_mut()
        .unwrap()
        .pop_if_empty()
        .extend(path.split('/'));
    url.set_fragment(Some(&format!("L{line}")));
    Ok(url.to_string())
}

fn reference(view: &V, f: &V, pinned: bool) -> Result<String> {
    let path = f["path"].as_str().context("Missing path")?;
    ensure!(valid_path(path), "Invalid file reference");
    let line = f["line"].as_u64().context("Invalid line")?;
    if pinned || view["replay"] == true {
        return blob(view, &view["head"], path, line);
    }
    let enc = |s: &str| utf8_percent_encode(s, NON_ALPHANUMERIC).to_string();
    let mut url = format!(
        "#collie-review?pr={}&file={}",
        enc(view["target"].as_str().unwrap()),
        enc(path)
    );
    if f["context"].is_string() || f["anchored"] == true {
        write!(url, "&line={line}&side=new")?;
    }
    Ok(url)
}

fn text(v: &V) -> &str {
    v.as_str().unwrap_or_default()
}

pub(super) fn fallback(v: &V) -> String {
    let mut md = format!(
        "# {}\n\n{}\n",
        literal(text(&v["target"])),
        literal(text(&v["warning"]))
    );
    for finding in v["findings"].as_array().into_iter().flatten() {
        md.push_str(&format!(
            "\n## {} · {}:{}\n\n{}\n\n{}\n",
            literal(text(&finding["tier"])),
            literal(text(&finding["path"])),
            finding["line"],
            literal(text(&finding["body"])),
            literal(text(&finding["evidence"]))
        ));
    }
    md
}

fn lines(v: &V) -> Vec<&str> {
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(V::as_str)
        .filter(|s| !s.trim().is_empty())
        .collect()
}

fn section(md: &mut String, html: &mut String, title: &str, content: &str) -> Result<()> {
    if !content.trim().is_empty() {
        writeln!(md, "\n## {}\n\n{}", literal(title), literal(content))?;
        write!(
            html,
            "<section><h2>{}</h2><p>{}</p></section>",
            esc(title),
            esc(content)
        )?;
    }
    Ok(())
}

// A provider may return unstructured prose or a sequence of named sections.
// Parse headings only. All other model output stays literal.
fn walkthrough(md: &mut String, html: &mut String, body: &str) -> Result<()> {
    let mut title = "What changed";
    let mut lines = Vec::new();
    for line in body.lines() {
        if let Some(name) = line
            .strip_prefix("## ")
            .map(str::trim)
            .filter(|s| !s.is_empty() && s.len() <= 80)
        {
            section(md, html, title, lines.join("\n").trim())?;
            lines.clear();
            title = name;
        } else {
            lines.push(line);
        }
    }
    section(md, html, title, lines.join("\n").trim())
}

fn overview(v: &V, md: &mut String, html: &mut String) -> Result<()> {
    if v["findings_edited"] == true && v["overview"].is_string() {
        section(
            md,
            html,
            "Reviewer edits",
            "The walkthrough predates the reviewer’s edits. The Findings section includes those edits.",
        )?;
    }
    if v["items"].is_array() {
        items::changes(v, md, html)?;
    } else if v["page"] == "legacy" {
        section(md, html, "Walkthrough", text(&v["overview"]))?;
    } else {
        walkthrough(md, html, text(&v["overview"]))?;
    }
    if v["entries"].is_array() {
        items::ledger(v, md, html)?;
    } else {
        let ledger_title = if v["ledger_corrected"] == true {
            "Behavior ledger · revised"
        } else {
            "Behavior ledger"
        };
        section(md, html, ledger_title, text(&v["ledger"]))?;
    }
    items::checks(v, md, html)?;
    section(
        md,
        html,
        if v["page_check"]["status"] == "partial" {
            "Overview check · partial"
        } else if v["corrected"] == true {
            "Overview check · correction applied"
        } else if v["page_check"]["annotations"].as_array().is_some_and(|a| {
            a.iter()
                .any(|n| n["state"] == "kept" || n["response"] == "kept")
                && !a.iter().any(|n| n["state"] == "open")
        }) {
            "Overview check · retained with reasons"
        } else if v["page_check"]["escalate"] == true {
            "Overview check · unresolved"
        } else {
            "Overview check"
        },
        if v["page_check"].is_object() && text(&v["page_check"]["summary"]).trim().is_empty() {
            "See individual claim checks."
        } else {
            text(&v["page_check"]["summary"])
        },
    )?;
    for f in v["page_check"]["findings"].as_array().into_iter().flatten() {
        section(
            md,
            html,
            "Overview observation · local only",
            &format!(
                "{}:{}\n{}\n{}",
                text(&f["path"]),
                f["line"],
                text(&f["body"]),
                text(&f["evidence"])
            ),
        )?;
    }
    Ok(())
}

fn evidence(v: &V, md: &mut String, html: &mut String) -> Result<()> {
    let census = &v["census"];
    if let Some(count) = census["observed"].as_u64() {
        let mut detail = format!("{count} changed files observed");
        if let Some(total) = census["reported"].as_u64()
            && count != total
        {
            write!(detail, " of {total} reported")?;
        }
        for path in census["structured_snapshots"]
            .as_array()
            .into_iter()
            .flatten()
        {
            write!(
                detail,
                "\nCompared with its preceding schema snapshot: {}",
                text(path)
            )?;
        }
        if let Some(paths) = census["unreviewable"].as_array().filter(|a| !a.is_empty()) {
            write!(detail, "\n{} without a reviewable patch", paths.len())?;
            for path in paths.iter().take(20) {
                write!(detail, "\n{}", text(path))?;
            }
            if paths.len() > 20 {
                write!(detail, "\n… and {} more", paths.len() - 20)?;
            }
        }
        section(md, html, "File coverage", &detail)?;
    }
    if let Some(rows) = v["ci_annotations"].as_array().filter(|a| !a.is_empty()) {
        writeln!(md, "\n## CI annotations ({})", rows.len())?;
        write!(html, "<section><h2>CI annotations ({})</h2>", rows.len())?;
        for a in rows {
            let title = format!(
                "{} · {} · {}:{}",
                text(&a["check"]),
                text(&a["level"]),
                text(&a["path"]),
                a["line"]
            );
            let message = [text(&a["title"]), text(&a["message"])].join("\n");
            let label = literal(&title);
            let heading = esc(&title);
            if let Ok(pin) = reference(v, a, true) {
                writeln!(md, "\n### [{label}](<{pin}>)")?;
                write!(
                    html,
                    r#"<details><summary>{heading}</summary><a href="{}">Pinned line</a>"#,
                    esc(&pin)
                )?;
            } else {
                writeln!(md, "\n### {label}")?;
                write!(html, "<details><summary>{heading}</summary>")?;
            }
            writeln!(md, "\n{}", literal(message.trim()))?;
            write!(html, "<p>{}</p></details>", esc(message.trim()))?;
        }
        html.push_str("</section>");
    }
    Ok(())
}

fn route(v: &V) -> String {
    format!(
        "{} / {} / {}",
        if v["provider"] == "claude" {
            "Claude Code"
        } else {
            "Codex"
        },
        text(&v["model"]),
        text(&v["effort"])
    )
}

pub(super) const VERSION: &str = r#"<meta name="collie-review" content="3">"#;

pub(super) fn report(v: &V) -> Result<(String, String)> {
    let target = text(&v["target"]);
    let head = sha(&v["head"])?;
    let comparison = sha(&v["comparison"])?;
    let scope = if v["replay"] == true {
        "Replay"
    } else if v["delta"] == true {
        "Delta"
    } else {
        "Full diff"
    };
    let title = format!("{target} · {}", text(&v["posture"]));
    let mut info = format!(
        "{} review · {} · {scope} · {:.10} → {:.10}",
        if v["program"] == "full" {
            "Full"
        } else {
            "Quick"
        },
        text(&v["profile"]),
        comparison,
        head
    );
    if let Some(base) = v["diff_base"].as_str()
        && base != comparison
    {
        write!(info, " · Diff base {base:.10}")?;
    }
    let mut md = format!("# {}\n\n{}\n", literal(&title), literal(&info));
    let mut html = format!(
        r#"<!doctype html><html lang="en"><head><meta charset="utf-8">{VERSION}<meta name="viewport" content="width=device-width,initial-scale=1"><meta name="referrer" content="no-referrer"><title>{}</title><style>{}</style></head><body><main><header><div class="brand">Collie · Trails Review · {}</div><h1>{}</h1><div class="meta">{}</div><h2>{}</h2></header>"#,
        esc(&title),
        include_str!("report.css"),
        esc(target),
        esc(v["title"]
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(target)),
        esc(&info),
        esc(text(&v["posture"]))
    );
    if let Some(title) = v["title"].as_str() {
        writeln!(md, "\n{}", literal(title))?;
    }
    let gaps = lines(&v["coverage_gaps"]);
    if let Some((first, more)) = gaps.split_first() {
        section(&mut md, &mut html, "Coverage gaps", first)?;
        if !more.is_empty() {
            let rest = more.join("\n");
            writeln!(md, "\n{}", literal(&rest))?;
            write!(
                html,
                "<details><summary>Show {} more</summary><p>{}</p></details>",
                more.len(),
                esc(&rest)
            )?;
        }
    }
    section(
        &mut md,
        &mut html,
        "Optional steps unavailable",
        &lines(&v["optional_failures"]).join("\n"),
    )?;
    if v["stale"] == true {
        section(
            &mut md,
            &mut html,
            "Stale review",
            "The pull request changed or freshness could not be confirmed.",
        )?;
    }
    if v["escalate"] == true {
        section(
            &mut md,
            &mut html,
            "Escalation",
            "A reviewer recommends closer inspection before landing this change.",
        )?;
    }
    if v["audit_status"] == "stale" {
        section(
            &mut md,
            &mut html,
            "Audit predates edits",
            "Edited Quick findings need a fresh audit before inclusion in a draft.",
        )?;
    }
    if v["ledger_requested"] == true && !v["entries"].is_array() && !v["ledger"].is_string() {
        section(
            &mut md,
            &mut html,
            "Behavior ledger unavailable",
            "Removed guarantees have not been traced.",
        )?;
    }
    let structured = v["items"].is_array();
    if v["overview_requested"] == true && !v["overview"].is_string() {
        section(
            &mut md,
            &mut html,
            "Walkthrough unavailable",
            "The explanation failed. Review the findings and coverage below.",
        )?;
    }
    if structured {
        items::introduction(v, &mut md, &mut html)?;
        html.push_str(r##"<nav class="jump" aria-label="Report"><a href="#findings">Findings</a><a href="#changes">Changes and evidence</a><a href="#coverage">Coverage</a></nav>"##);
    } else if v["page"] != "legacy" {
        overview(v, &mut md, &mut html)?;
    }
    if structured {
        html.push_str("<details><summary>Review reasoning and vote history</summary>");
    }
    section(
        &mut md,
        &mut html,
        if v["audit_status"] == "applied" {
            "Audit summary"
        } else {
            "Review summary"
        },
        text(&v["summary"]),
    )?;
    if v["audit_status"] == "applied" {
        let votes = &v["votes"];
        let decisions = format!(
            "{} kept · {} strengthened · {} lowered · {} contested · {} raised",
            votes["kept"],
            votes["strengthened"],
            votes["lowered"],
            votes["contested"],
            votes["raised"]
        );
        writeln!(md, "\n{decisions}")?;
        write!(html, r#"<p class="meta">{}</p>"#, esc(&decisions))?;
        let agreed = v["alignment"]["agreed"].as_u64().unwrap_or_default();
        let open = v["alignment"]["open"].as_u64().unwrap_or_default();
        if agreed + open > 0 {
            let mut aligned = format!(
                "{agreed} {} aligned by the reviewer and auditor",
                if agreed == 1 { "dispute" } else { "disputes" }
            );
            if open > 0 {
                write!(aligned, " · {open} unresolved, with both positions shown")?;
            }
            writeln!(md, "\n{aligned}")?;
            write!(html, r#"<p class="meta">{}</p>"#, esc(&aligned))?;
        }
    }
    if let Some(themes) = v["cluster"].as_object().filter(|o| !o.is_empty()) {
        let body = themes
            .iter()
            .map(|(theme, count)| format!("{count} findings · {theme}"))
            .collect::<Vec<_>>()
            .join("\n");
        section(&mut md, &mut html, "Common causes", &body)?;
    }
    let findings = v["findings"].as_array().context("Missing findings")?;
    let totals = format!(
        "{} local · {} selected · {} urgency",
        findings.len(),
        v["draft_total"],
        text(&v["urgency"])
    );
    if structured {
        html.push_str("</details>");
    }
    writeln!(md, "\n## Findings\n\n{totals}")?;
    write!(
        html,
        r#"<section id="findings"><h2>Findings</h2><div class="meta">{}</div>"#,
        esc(&totals)
    )?;
    if let Some(counts) = v["counts"].as_array() {
        let active = counts
            .iter()
            .zip(options::TIERS)
            .map(|(n, tier)| format!("{n} {tier}"))
            .collect::<Vec<_>>()
            .join(" · ");
        writeln!(md, "\nCurrent assessment · {active}")?;
        write!(
            html,
            r#"<div class="meta">Current assessment · {active}</div>"#
        )?;
    }
    for (index, f) in findings.iter().enumerate() {
        let n = index + 1;
        let file = format!("{}:{}", text(&f["path"]), f["line"]);
        let (mut md_file, mut html_file) = match reference(v, f, false) {
            Ok(link) => (
                format!("[{}]({link})", literal(&file)),
                format!(r#"<a href="{}">{}</a>"#, esc(&link), esc(&file)),
            ),
            // An unusable citation should block that draft, not prevent the
            // reviewer from inspecting the report or excluding the finding.
            Err(_) => (literal(&file), format!("<code>{}</code>", esc(&file))),
        };
        if v["replay"] != true
            && f["context"].is_string()
            && let Ok(pin) = reference(v, f, true)
        {
            write!(md_file, " · [Pinned line](<{pin}>)")?;
            write!(html_file, r#"<a href="{}">Pinned line</a>"#, esc(&pin))?;
        }
        let tier = text(&f["tier"]);
        let mut selection = f["excluded"]
            .as_str()
            .unwrap_or("Selected for draft")
            .to_string();
        if let Some(confidence) = f["confidence"].as_f64() {
            write!(selection, " · {:.0}% confidence", confidence * 100.)?;
        }
        writeln!(
            md,
            "\n### {n}. {} · {md_file}\n\n{}\n\n{}\n",
            literal(tier),
            literal(&selection),
            literal(text(&f["body"]))
        )?;
        write!(
            html,
            r#"<article id="finding-{n}"><div class="row"><strong class="tier {}">{n}. {}</strong>{html_file}<span class="meta">{}</span></div><div class="finding-body">{}</div>"#,
            esc(if f["excluded"] == "Struck" {
                "struck"
            } else {
                tier
            }),
            esc(tier),
            esc(&selection),
            if f["excluded"] == "Struck" {
                format!(
                    "<details><summary>Withdrawn finding</summary><p>{}</p></details>",
                    figures::inline(text(&f["body"]))
                )
            } else {
                figures::inline(text(&f["body"]))
            }
        )?;
        let mut notes: Vec<(&str, String)> = vec![];
        for (name, value) in [
            ("Evidence", &f["evidence"]),
            (
                if f["audit_stale"] == true {
                    "Prior audit · before edits"
                } else {
                    "Audit"
                },
                &f["audit"]["evidence"],
            ),
        ] {
            if let Some(message) = value.as_str() {
                notes.push((name, message.to_owned()));
            }
        }
        if let Some(status) = f["dispute"]["status"].as_str() {
            notes.push(("Resolution", status.to_owned()));
        }
        if let Some(status) = f["placement"]["status"].as_str() {
            notes.push(("Placement", status.to_owned()));
        }
        for position in f["dispute"]["positions"].as_array().into_iter().flatten() {
            notes.push((
                text(&position["name"]),
                text(&position["evidence"]).to_owned(),
            ));
        }
        if !notes.is_empty() {
            html.push_str("<details><summary>Evidence and review history</summary>");
        }
        for (name, message) in &notes {
            writeln!(md, "**{name}**\n\n{}\n", literal(message))?;
            write!(
                html,
                r#"<p class="note"><b>{}</b> {}</p>"#,
                esc(name),
                esc(message)
            )?;
        }
        if !notes.is_empty() {
            html.push_str("</details>");
        }
        if let Some(context) = f["context"].as_str() {
            for row in context.lines() {
                writeln!(md, "    {row}")?;
            }
            figures::excerpt(&mut html, context)?;
        }
        html.push_str("</article>");
    }
    html.push_str("</section>");
    if structured || v["page"] == "legacy" {
        overview(v, &mut md, &mut html)?;
    }
    html.push_str(r#"<div id="coverage">"#);
    evidence(v, &mut md, &mut html)?;
    let notes = lines(&v["coverage_notes"]);
    if !notes.is_empty() {
        let title = format!(
            "Coverage notes ({}) · reported by workers, not counted as gaps",
            notes.len()
        );
        let body = notes.join("\n");
        writeln!(md, "\n## {}\n\n{}", literal(&title), literal(&body))?;
        write!(
            html,
            "<section><details><summary>{}</summary><p>{}</p></details></section>",
            esc(&title),
            esc(&body)
        )?;
    }
    if let Some(steps) = v["coverage"].as_array().filter(|s| !s.is_empty()) {
        writeln!(md, "\n## Review coverage")?;
        html.push_str("<section><h2>Review coverage</h2>");
        for step in steps {
            let mut title = format!("{} · {}", text(&step["name"]), text(&step["state"]));
            if let Some(count) = step["findings"].as_u64() {
                write!(
                    title,
                    " · {count} candidate{}",
                    if count == 1 { "" } else { "s" }
                )?;
            }
            if step["gaps"].as_u64().unwrap_or_default() > 0 {
                title.push_str(" · partial coverage");
            }
            if step["escalate"] == true {
                title.push_str(" · escalation");
            }
            let message = text(&step["summary"]);
            writeln!(md, "\n### {}\n\n{}", literal(&title), literal(message))?;
            write!(
                html,
                "<details><summary>{}</summary><p>{}</p></details>",
                esc(&title),
                esc(message)
            )?;
        }
        html.push_str("</section>");
    }
    let blockers = v["draft_blockers"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(V::as_str)
        .collect::<Vec<_>>()
        .join("\n");
    section(&mut md, &mut html, "Draft unavailable", &blockers)?;
    if let Some(status) = v["delivery"]["state"].as_str() {
        section(
            &mut md,
            &mut html,
            "GitHub pending review",
            &format!("{status} {}", text(&v["delivery"]["url"])),
        )?;
    }
    html.push_str("</div>");
    let auditor = if v["auditor"].is_object() {
        route(&v["auditor"])
    } else {
        "Disabled".into()
    };
    let usage = &v["usage"];
    let summary = format!(
        "Review · {}\nAudit · {auditor} · {}\n{} calls · {}s · {} input and {} output tokens · {} calls without usage data",
        route(&v["reviewer"]),
        text(&v["audit_status"]),
        usage["calls"],
        usage["seconds"],
        usage["input"],
        usage["output"],
        usage["unknown"]
    );
    section(&mut md, &mut html, "Execution", &summary)?;
    write!(
        html,
        "<footer>Trails Review · revision {}</footer></main></body></html>",
        v["revision"]
    )?;
    if structured {
        let evidence = html
            .split_once("</header>")
            .and_then(|(_, body)| body.split_once("<footer>"))
            .context("Missing review evidence")?
            .0;
        html = page::html(v, evidence)?;
    }
    Ok((md, html))
}

fn atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    use std::io::Write;
    let mut f = tempfile::NamedTempFile::new_in(path.parent().context("Missing directory")?)?;
    f.write_all(bytes)?;
    f.as_file().sync_all()?;
    f.persist(path)?;
    Ok(())
}

pub(super) fn folder(root: &Path, id: &str) -> Result<std::path::PathBuf> {
    ensure!(uuid::Uuid::parse_str(id).is_ok(), "Invalid review id");
    let base = root.canonicalize()?.join("flock-reviews");
    host::create(&base)?;
    ensure!(base.canonicalize()? == base, "Invalid review folder");
    let folder = base.join(id);
    host::create(&folder)?;
    ensure!(folder.canonicalize()? == folder, "Invalid review directory");
    Ok(folder)
}

pub(super) fn save(root: &Path, run: &V, view: &V) -> Result<()> {
    let id = run["id"].as_str().context("Missing review id")?;
    let dir = folder(root, id)?;
    let lock = fs::File::open(&dir)?;
    rustix::fs::flock(&lock, rustix::fs::FlockOperation::LockExclusive)?;
    if read(&db(root)?, id)?["revision"] != run["revision"] {
        return Ok(());
    }
    atomic(&dir.join("review.md"), text(&view["markdown"]).as_bytes())?;
    let failure;
    let page_html = if view["html"].is_null() {
        let page = dir.join("overview.html");
        if page.symlink_metadata().is_ok_and(|m| m.is_file()) {
            fs::remove_file(page)?;
        }
        failure = format!(
            "<!doctype html><meta charset=utf-8><title>Review unavailable</title><h1>Review unavailable</h1><p>{} · revision {}</p><p>{}</p><p>Open the findings in Flock. Draft creation is blocked.</p>",
            esc(text(&view["target"])),
            view["revision"],
            esc(text(&view["warning"]))
        );
        &failure
    } else {
        let html = text(&view["html"]);
        atomic(&dir.join("overview.html"), html.as_bytes())?;
        html
    };
    let Some(owner) = run["owner"].as_str().filter(|_| view["replay"] != true) else {
        return Ok(());
    };
    owner_live(root, owner)?;
    let mut c = crate::database::open(root, rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    let address: [String; 2] = c.query_row(
        "SELECT session, block FROM agent_sessions WHERE id=? AND archived_at IS NULL",
        [owner],
        |r| Ok([r.get(0)?, r.get(1)?]),
    )?;
    let dest = crate::publish::directory(root, &mut c, address.clone())?;
    let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    ensure!(
        crate::terminal::active_agent(&tx, &address[0], &address[1])?.as_deref() == Some(owner),
        "Conversation changed"
    );
    if let Some(reason) =
        crate::commands::links::pull(&tx, owner, &json!({"pr":view["target"]}), true)?
    {
        bail!("{reason}");
    }
    atomic(&dest.join("index.html"), page_html.as_bytes())?;
    tx.commit()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn script_and_url_metacharacters_are_literal_in_local_reports() {
        let view = json!({"head":"a".repeat(40),"comparison":"b".repeat(40),"target":"org/name#1",
            "overview":"## Design\n<script>alert(1)</script>\n## <script>\nBody","findings":[{"path":"src/a & b.rs","line":3,
            "body":"</p><script>bad</script>","tier":"important","context":"> 3 <html>"}]});
        let (md, html) = report(&view).unwrap();
        assert!(!html.contains("<script>"));
        assert!(html.contains("<h2>Design</h2>"));
        assert!(html.contains("<h2>&lt;script&gt;</h2>"));
        assert!(html.contains("file=src%2Fa%20%26%20b%2Ers&amp;line=3&amp;side=new"));
        assert!(!md.contains("<script>"));
    }
}
