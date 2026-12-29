//! Short human-readable projections. Execution details retain the original
//! plan and evidence for cases where the projected fields are insufficient.
use super::*;

pub(super) fn markdown(source: &str) -> El {
    let style = crate::ui::markdown::style(font(13., 400.).lh(19.));
    col()
        .w_full()
        .min_w(0.)
        .child(crate::ui::markdown::document(source).render(&style))
}

fn present(v: &V) -> bool {
    !matches!(v, V::Null) && v != "" && v != &json!([]) && v != &json!({})
}

fn describe(v: &V) -> String {
    if let Some(b) = v.as_bool() {
        return if b { "Yes" } else { "No" }.into();
    }
    if let Some(s) = v.as_str() {
        return s.to_string();
    }
    if let Some(s) = v["text"].as_str() {
        return match v["id"].as_str() {
            Some(key) => format!("{key} · {s}"),
            None => s.to_owned(),
        };
    }
    if let Some(items) = v.as_array() {
        return items.iter().map(describe).collect::<Vec<_>>().join("\n");
    }
    if let Some(fields) = v.as_object() {
        return fields
            .iter()
            .filter(|(_, x)| present(x))
            .map(|(key, x)| format!("{key} · {}", describe(x)))
            .collect::<Vec<_>>()
            .join("\n");
    }
    v.to_string()
}
pub(super) fn gate(mut body: El, g: &V) -> El {
    if !g.is_object() {
        return body;
    }
    body = body.child(heading("Commands on this host"));
    for (key, title) in [
        ("install", "Install"),
        ("normalizeCmds", "Format changed files"),
        ("staticCmds", "Static checks"),
        ("focusedTestCmd", "Focused tests"),
        ("focusedTestCmds", "Package tests"),
        ("suiteCmd", "Full suite"),
        ("verifyCmds", "Verification"),
        ("ignorePaths", "Ignored paths"),
        ("testPathPatterns", "Test paths"),
    ] {
        if present(&g[key]) {
            body = body.child(label(title)).child(code(&describe(&g[key])));
        }
    }
    if let Some(seconds) = g["timeoutSec"].as_u64() {
        let duration = if seconds > 0 && seconds.is_multiple_of(60) {
            format!("{} min", seconds / 60)
        } else {
            format!("{seconds} s")
        };
        body = body.child(label(format!("Timeout · {duration}")));
    }
    body
}
fn reading(s: &str) -> El {
    text(s.to_owned())
        .font(crate::ui::type_scale::body().lh(19.))
        .color(color(theme::TEXT))
        .wrap()
}

fn description(source: &str) -> El {
    // Issue trackers often send plain text with standalone section names.
    // Preserve unknown lines, including paths and literal markup.
    let mut body = col().w_full().gap(6.).key("flock-description-body");
    for line in source.lines().filter(|line| !line.trim().is_empty()) {
        let name = line
            .trim()
            .trim_start_matches('#')
            .trim()
            .trim_end_matches(':');
        if matches!(
            name.to_ascii_lowercase().as_str(),
            "context"
                | "goal"
                | "acceptance criteria"
                | "scope"
                | "out of scope"
                | "notes"
                | "tests cover"
                | "constraints"
                | "background"
                | "requirements"
                | "testing"
        ) || line.starts_with("# ")
            || line.starts_with("## ")
            || line.starts_with("### ")
        {
            body = body.child(
                text(name.to_owned())
                    .font(crate::ui::type_scale::section())
                    .color(color(theme::ACCENT))
                    .wrap()
                    .pt(6.),
            );
        } else {
            body = body.child(reading(line));
        }
    }
    body
}

fn brief_section(title: &str, data: &V) -> El {
    let mut section = col().w_full().gap(8.).pt(6.).child(heading(title));
    let Some(items) = data.as_array() else {
        return section.child(reading(&describe(data)));
    };
    for item in items {
        let (mark, content) = match (item["id"].as_str(), item["text"].as_str()) {
            (Some(id), Some(s)) => (id, s.to_owned()),
            _ => ("•", describe(item)),
        };
        section = section.child(
            row()
                .w_full()
                .gap(8.)
                .child(
                    text(mark.to_owned())
                        .font(crate::ui::type_scale::section().lh(19.))
                        .color(color(theme::ACCENT))
                        .max_w(76.)
                        .wrap(),
                )
                .child(reading(&content).w(0.).grow(1.)),
        );
    }
    section
}

pub(super) fn brief(mut body: El, brief: &V) -> El {
    if present(&brief["goal"]) {
        body = body
            .child(heading("Goal"))
            .child(label(describe(&brief["goal"])).wrap());
    }
    brief_details(body, brief)
}
pub(super) fn brief_details(mut body: El, brief: &V) -> El {
    if present(&brief["description"]) {
        body = body
            .child(heading("Description"))
            .child(description(&describe(&brief["description"])));
    }
    structured(body, brief)
}

pub(super) fn preview(mut body: El, panel: &Panel, h: f32) -> El {
    let brief = &panel.data["brief"];
    if present(&brief["goal"]) && brief["goal"] != panel.data["goal"] {
        body = body.child(brief_section("Goal", &brief["goal"]));
    }
    body = structured(body, brief);
    if present(&brief["description"]) {
        let source = describe(&brief["description"]);
        if present(&brief["acceptance"]) && (source.len() > 480 || source.lines().count() > 5) {
            let title = if panel.description_open {
                "Hide full description"
            } else {
                "Show full description"
            };
            body = body.child(
                controls::secondary_button("flock-description", title, h >= 44., |s, _| {
                    let p = current(s);
                    p.description_open = !p.description_open;
                })
                .h(h),
            );
            if !panel.description_open {
                return body;
            }
        } else {
            body = body.child(heading("Description"));
        }
        body = body.child(description(&source));
    }
    body
}

fn structured(mut body: El, brief: &V) -> El {
    for (key, title) in [
        ("acceptance", "Acceptance criteria"),
        ("areas", "Affected areas"),
        ("satisfied", "Already satisfied"),
        ("contradictions", "Contradictions"),
        ("why", "Rationale"),
        (
            "suggestedChecks",
            "Suggested checks · not approved for execution",
        ),
        ("constraints", "Constraints"),
        ("exclusions", "Out of scope"),
        ("risks", "Risks"),
        ("assumptions", "Assumptions"),
        ("liveOnMerge", "Live on merge"),
        ("verification", "Verification"),
    ] {
        if present(&brief[key]) {
            body = body.child(brief_section(title, &brief[key]));
        }
    }
    if present(&brief["context"]) {
        body = body.child(heading("Files shared with workers"));
        for item in brief["context"].as_array().into_iter().flatten() {
            body = body.child(
                label(
                    item["path"]
                        .as_str()
                        .unwrap_or_else(|| value(item))
                        .to_owned(),
                )
                .wrap(),
            );
        }
    }
    body
}
pub(super) fn plan(mut body: El, v: &V) -> El {
    if present(&v["question"]) {
        body = body.child(label(describe(&v["question"])).wrap());
    }
    let Some(slices) = v["plan"]["slices"].as_array() else {
        return body;
    };
    body = body.child(heading("Proposed plan"));
    for (i, slice) in slices.iter().enumerate() {
        let mut card = col()
            .w_full()
            .gap(6.)
            .padding(10.)
            .fill(color(theme::FIELD))
            .key(format!("flock-slice-{i}"))
            .child(heading(format!("{}. {}", i + 1, value(&slice["title"]))));
        for key in ["behavior", "reason", "testIdea", "tests", "files"] {
            if present(&slice[key]) {
                card = card.child(label(describe(&slice[key])).wrap());
            }
        }
        let mut evidence = vec![value(&slice["verificationMode"]).to_string()];
        if let Some(ids) = slice["criteria"].as_array() {
            evidence.extend(ids.iter().map(describe));
        }
        card = card.child(label(evidence.join(" · ")).wrap());
        body = body.child(card);
    }
    body
}
pub(super) fn outcome(mut body: El, v: &V) -> El {
    let outcome = &v["outcome"];
    for (key, title) in [
        ("reason", "Reason"),
        ("escalate", "Needs attention"),
        ("stuck", "Stuck slices"),
        ("notAttempted", "Unstarted"),
        ("uncoveredAcceptance", "Uncovered criteria"),
        ("openFindings", "Open findings"),
        ("deferredProof", "Deferred proof"),
        ("unverifiedCommits", "Unverified changes"),
        ("unknownCommits", "Unrecognized commits"),
        ("postReviewFixes", "Changes after review"),
        ("followups", "Follow-ups"),
    ] {
        if present(&outcome[key]) && outcome[key] != false {
            body = body
                .child(heading(title))
                .child(label(describe(&outcome[key])).wrap());
        }
    }
    if let Some(report) = v["report"].as_str() {
        let summary = report
            .split("\n\n## Recorded outcome\n")
            .next()
            .unwrap_or("")
            .trim();
        if !summary.is_empty() {
            body = body.child(heading("Report")).child(markdown(summary));
        }
    }
    body
}
