//! Ranked, independently checked overview. All provider text stays literal.
use super::*;

pub(super) fn introduction(v: &V, md: &mut String, html: &mut String) -> Result<()> {
    let items = v["items"].as_array().context("Missing overview items")?;
    section(md, html, "What changed", text(&v["overview"]))?;
    let effort = text(&v["effort"]);
    writeln!(md, "\n**Review effort** {}", literal(effort))?;
    write!(
        html,
        r#"<p class="effort"><b>Review effort</b> {}</p>"#,
        esc(effort)
    )?;
    html.push_str(r#"<nav aria-label="Key changes"><ol class="topics">"#);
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
            r#"<span class="meta">{}</span></div><div class="comparison">"#,
            esc(&label)
        )?;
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
            write!(html, "<p><b>{name}</b>{gap}{}</p>", esc(body))?;
            if key == "after" {
                html.push_str("</div>");
            }
        }
        if let Some(note) = notes.and_then(|list| list.iter().find(|n| n["id"] == item["id"])) {
            let verdict = text(&note["verdict"]);
            let state = if item["corrected"] == true {
                format!("Revised after check · originally {verdict} · not rechecked")
            } else {
                format!("Overview check · {verdict}")
            };
            let evidence = text(&note["evidence"]);
            writeln!(md, "\n**{}** {}", literal(&state), literal(evidence))?;
            let class = if verdict == "supported" || item["corrected"] == true {
                "note"
            } else {
                "attention"
            };
            write!(
                html,
                r#"<p class="{class}"><b>{}</b> {}"#,
                esc(&state),
                esc(evidence)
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
        }
        html.push_str("</article>");
    }
    html.push_str("</section>");
    Ok(())
}
