//! Run the same pr-v2 renderer as review-flow. This VM has no host callbacks,
//! imports, filesystem or network. Provider data enters exclusively via JSON.
use super::*;

fn run(input: &V, operation: &'static str) -> Result<String> {
    let runtime = rquickjs::Runtime::new()?;
    runtime.set_memory_limit(32 << 20);
    runtime.set_max_stack_size(512 << 10);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    runtime.set_interrupt_handler(Some(Box::new(move || {
        std::time::Instant::now() >= deadline
    })));
    let context = rquickjs::Context::full(&runtime)?;
    context.with(|ctx| -> Result<String> {
        ctx.globals()
            .set("shell", include_str!("page/shell.html"))?;
        ctx.globals().set("data", input.to_string())?;
        ctx.eval::<(), _>(concat!(
            include_str!("page/overview.js"),
            "\n",
            include_str!("page/trails.js"),
            "\nconst input = JSON.parse(data);"
        ))?;
        ctx.eval::<String, _>(operation).map_err(|error| {
            let exc = ctx.catch();
            let reason = exc
                .as_exception()
                .and_then(|e| e.message())
                .unwrap_or_else(|| error.to_string());
            anyhow::anyhow!("Review page: {reason}")
        })
    })
}

pub(super) fn validate(out: &V, job: &V) -> Result<()> {
    let entries = out.get("entries").unwrap_or(&job["data"]["entries"]);
    run(
        &json!({"overview":out,"ledger":{"entries":entries}}),
        "validatePage(normalizePage(input.overview),input.ledger); 'ok'",
    )?;
    Ok(())
}

pub(super) fn html(view: &V, evidence: &str) -> Result<String> {
    let mut input = view.clone();
    // Never promote a disputed or unchecked chart to the first screen.
    if view["presentation"].is_null() {
        if let Some(notes) = view["page_check"]["annotations"].as_array() {
            for (i, item) in view["items"].as_array().into_iter().flatten().enumerate() {
                let key = format!("item.{}", item["id"].as_str().unwrap_or_default());
                if notes.iter().any(|n| {
                    n["id"] == key
                        && (n["state"] == "aligned"
                            || n["state"] == "supported"
                            || n["state"] == "reverted")
                }) && let Some(chart) = render::figures::diagram(item, i + 1)
                {
                    input["saved_chart"] = json!(chart);
                    break;
                }
            }
        }
    }
    let page = run(&input, "trails(input)")?;
    // Preserve the full native evidence, pinned lines, correction history and
    // execution details without putting a second report on the first screen.
    let (before, after) = page
        .rsplit_once("<footer>")
        .context("Missing review footer")?;
    let head = format!(
        r#"<head>{}<meta name="referrer" content="no-referrer"><meta http-equiv="Content-Security-Policy" content="default-src 'none'; style-src 'unsafe-inline'; base-uri 'none'; form-action 'none'">"#,
        render::VERSION
    );
    let style = concat!(
        "<style>",
        include_str!("page/evidence.css"),
        "</style></head>"
    );
    let mut html = before
        .replacen("<head>", &head, 1)
        .replacen("</head>", style, 1);
    html.push_str(
        r#"<details id="trail-evidence"><summary>Full findings, evidence and execution</summary>"#,
    );
    html.push_str(evidence);
    html.push_str("</details><footer>");
    html.push_str(after);
    Ok(html)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn inert_markup_only() {
        for bad in [
            "<script>alert(1)</script>",
            "<svg onload='bad()'></svg>",
            "<div></figure>",
            "<svg><rect fill='url(https://example.org)'/></svg>",
            "<p id='review'>text</p>",
        ] {
            assert!(run(&json!(bad), "safeFigure(input,new Set(PAGE_IDS)); 'ok'").is_err());
        }
        assert_eq!(
            run(
                &json!("<svg viewBox='0 0 80 24'><text x='2'>Hello</text></svg>"),
                "safeFigure(input,new Set(PAGE_IDS)); 'ok'"
            )
            .unwrap(),
            "ok"
        );
    }

    #[test]
    #[ignore = "Driven by scripts/test-review-page.py with isolated reference data"]
    fn reference_page() -> Result<()> {
        let dir = std::path::PathBuf::from(std::env::var("COLLIE_PAGE_FIXTURE")?);
        let input: V = serde_json::from_slice(&std::fs::read(dir.join("input.json"))?)?;
        let html = run(
            &input,
            r#"
            // Round trip the reference data through the Trails worker envelope.
            const {title,structure,proof,units,open_questions,terms,items,effort,takeaway,absence_checks}=input.items;
            const page={title,structure,proof,units,open_questions,terms,dimensions:effort.dimensions,note:effort.note};
            const normalized=normalizePage({page,items,effort:effort.level,reason:effort.deciding,
              summary:takeaway,absences:(absence_checks||[]).map(c=>({...c,evidence:c.result}))});
            validatePage(normalized,input.ledger);
            reviewLink = r => input.links[JSON.stringify([r.path,r.side,String(r.lines||"")])]||null;
            renderPage(normalized,input.block,input.brief,input.diff,input.ledger,input.check,input.candidates)
        "#,
        )?;
        std::fs::write(dir.join("collie.html"), html)?;
        Ok(())
    }
}
