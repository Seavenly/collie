use super::run::{action, show};
use super::*;

pub(super) fn view(d: &Dialog, h: f32) -> El {
    let p = &d.native;
    let v = &p.data;
    let id = &v["id"];
    let revision = &v["revision"];
    let mut body = col().w_full().gap(10.);
    if let Some(target) = v["target"].as_str() {
        body = body.child(heading(target.to_owned()));
    }
    if p.approval() {
        let payload = &v["payload"];
        body=body.child(heading("Pending GitHub review"))
            .child(label(format!("Account {} · Your comments stay private until you submit the review on GitHub.",show(&v["account"]))).wrap())
            .child(label(format!("Commit · {:.12}",value(&payload["commit_id"]))).wrap());
        let overview = value(&payload["body"]);
        let visible = overview
            .rsplit_once("<!-- flock-review:")
            .map_or(overview, |(s, _)| s)
            .trim();
        if !visible.is_empty() {
            body = body
                .child(heading("Review body"))
                .child(summary::markdown(visible));
        }
        for comment in payload["comments"].as_array().into_iter().flatten() {
            body = body
                .child(heading(format!(
                    "{} · line {} · {}",
                    value(&comment["path"]),
                    comment["line"],
                    value(&comment["side"])
                )))
                .child(summary::markdown(value(&comment["body"])));
        }
        body = body.child(
            buttons().child(
                chrome_button("flock-payload", "Exact request", p.details, |s, _| {
                    let panel = current(s);
                    panel.details = !panel.details;
                })
                .h(h),
            ),
        );
        if p.details {
            body = body.child(code(&show(payload)));
        }
        return body;
    }
    if v["state"] == "pending" || v["url"].is_string() {
        body = body.child(heading("Pending review created")).child(
            label("Your review is private. Check the comments on GitHub before submitting.").wrap(),
        );
        if let Some(link) = v["url"]
            .as_str()
            .filter(|v| v.starts_with("https://github.com/"))
        {
            let url = link.to_string();
            body = body
                .child(
                    buttons().child(
                        primary_button("flock-open-draft", "Open on GitHub", move |s, tx| {
                            if let Err(e) = tx.open_url(&url) {
                                s.workflows.as_mut().unwrap().error = Some(e.to_string());
                            }
                        })
                        .h(h),
                    ),
                )
                .child(label(link.to_owned()).wrap());
        }
        return body;
    }
    if let Some(title) = v["title"].as_str() {
        body = body.child(label(title.to_owned()).wrap());
    }
    if let Some(observed) = v["census"]["observed"].as_u64() {
        let count = v["census"]["reported"].as_u64().map_or_else(
            || observed.to_string(),
            |total| format!("{observed} of {total}"),
        );
        body = body.child(label(format!("{count} files in scope")).wrap());
    }
    if let Some(effort) = v["effort"].as_str() {
        body = body.child(label(effort.to_string()).wrap());
    }
    if v["votes"].is_object() {
        let counts = ["kept", "strengthened", "lowered", "contested", "raised"]
            .iter()
            .filter_map(|key| {
                v["votes"][key]
                    .as_u64()
                    .filter(|n| *n > 0)
                    .map(|n| format!("{n} {key}"))
            })
            .collect::<Vec<_>>();
        if !counts.is_empty() {
            body = body.child(label(counts.join(" · ")).wrap());
        }
    }
    let mut bar = buttons().child(label("Draft urgency"));
    for key in ["standard", "fast", "hotfix"] {
        bar = bar.child(
            action(
                &format!("urgency-{key}"),
                key,
                h,
                json!({"action":"review_edit","id":id,"revision":revision,"urgency":key}),
            )
            .disabled(v["urgency"] == key),
        );
    }
    body = body.child(bar).child(heading(format!(
        "{} · {} draft {}",
        value(&v["posture"]),
        v["draft_total"],
        if v["draft_total"] == 1 {
            "comment"
        } else {
            "comments"
        }
    )));
    let gaps = v["usage"]["gaps"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(V::as_str)
        .filter(|s| !s.trim().is_empty())
        .collect::<Vec<_>>();
    if let Some((first, more)) = gaps.split_first() {
        let mut gap = col()
            .key("flock-gaps")
            .w_full()
            .gap(4.)
            .child(heading("Coverage gaps"))
            .child(label(first.to_string()).wrap());
        if !more.is_empty() {
            gap = gap.child(label(format!("{} more in Review coverage", more.len())).wrap());
        }
        body = body.child(gap);
    }
    let mut blockers = col().w_full().key("flock-blockers").gap(6.);
    for blocker in v["draft_blockers"].as_array().into_iter().flatten() {
        blockers = blockers.child(label(show(blocker)).wrap());
    }
    body = body.child(blockers);
    if matches!(value(&v["delivery"]["state"]), "sending" | "unknown") {
        body = body.child(buttons().child(action(
            "reconcile",
            "Check GitHub for pending review",
            h,
            json!({"action":"review_reconcile","id":id,"revision":revision}),
        )));
        if v["delivery"]["started"]
            .as_u64()
            .is_some_and(|at| crate::ui::unix_time() >= at + 120)
        {
            body=body.child(buttons().child(action("confirmed-absent","I verified there is no pending review",h,json!({"action":"review_reconcile","id":id,"revision":revision,"confirm_absent":true}))));
        }
    } else if v["draft_blockers"].as_array().is_some_and(Vec::is_empty)
        && v["draft_total"].as_u64().unwrap_or(0) > 0
    {
        body = body.child(buttons().child(action(
            "draft",
            "Preview GitHub draft",
            h,
            json!({"action":"review_preview_draft","id":id,"revision":revision}),
        )));
    }
    for (i, f) in v["findings"].as_array().into_iter().flatten().enumerate() {
        let key = value(&f["id"]).to_string();
        body = body
            .child(divider())
            .child(heading(format!(
                "{} · {}:{}",
                value(&f["tier"]),
                value(&f["path"]),
                f["line"]
            )))
            .child(label(value(&f["body"])).wrap())
            .child(label(value(&f["evidence"])).wrap());
        if let Some(confidence) = f["confidence"].as_f64() {
            body = body
                .child(label(format!("Reviewer confidence · {:.0}%", confidence * 100.)).wrap());
        }
        if let Some(reason) = f["excluded"].as_str() {
            body = body.child(label(format!("Excluded · {reason}")).wrap());
        }
        if f["audit"].is_object() {
            body = body.child(label(value(&f["audit"]["evidence"])).wrap())
        }
        if f["group"] == "missed" {
            body = body.child(label("Local audit observation"));
            continue;
        }
        let mut q = json!({"action":"review_edit","id":id,"revision":revision,"finding":key});
        let mut bar = buttons();
        if f["group"] == "contested" {
            for resolve in ["restore", "strike"] {
                let mut edit = q.clone();
                edit["resolution"] = json!(resolve);
                bar = bar.child(
                    action(&format!("{resolve}-{i}"), resolve, h, edit)
                        .disabled(f["resolution"] == resolve),
                )
            }
        }
        let mut draft = q.clone();
        draft["draft"] = json!(f["draft"] == false);
        bar = bar.child(action(
            &format!("draft-{i}"),
            if f["draft"] == false {
                "Include in draft"
            } else {
                "Exclude from draft"
            },
            h,
            draft,
        ));
        let selected = p.selected.as_ref() == Some(&key);
        let text = value(&f["body"]).to_string();
        body = body.child(
            bar.child(
                chrome_button(&format!("flock-edit-{i}"), "Edit", selected, move |s, _| {
                    let p = current(s);
                    p.selected = (!selected).then(|| key.clone());
                    p.finding = TextEdit::new(&text);
                })
                .h(h),
            ),
        );
        if selected {
            body = body.child(field!(p, "Comment for the author", finding, true));
            let mut tiers = buttons();
            for tier in ["critical", "important", "recommended", "nit"] {
                let mut edit = q.clone();
                edit["tier"] = json!(tier);
                tiers = tiers.child(
                    action(&format!("tier-{tier}"), tier, h, edit).disabled(f["tier"] == tier),
                );
            }
            q["body"] = json!(p.finding.text.trim());
            body = body.child(tiers).child(
                buttons().child(
                    action("correct", "Save comment", h, q)
                        .disabled(p.finding.text.trim().is_empty() || q_is_same(f, p)),
                ),
            );
        }
    }
    body = body.child(
        buttons().child(
            chrome_button("flock-markdown", "Markdown report", p.details, |s, _| {
                let p = current(s);
                p.details = !p.details;
            })
            .h(h),
        ),
    );
    if let Some(checks) = v["ci_annotations"].as_array().filter(|a| !a.is_empty()) {
        body = body.child(heading("CI annotations"));
        for issue in checks.iter().take(25) {
            body = body
                .child(heading(format!(
                    "{} · {} · {}",
                    value(&issue["check"]),
                    value(&issue["path"]),
                    issue["line"]
                )))
                .child(label(value(&issue["message"]).to_owned()).wrap());
        }
    }
    let coverage = v["coverage"].as_array().map_or(&[][..], Vec::as_slice);
    if !coverage.is_empty() || gaps.len() > 1 {
        body = body.child(heading("Review coverage"));
        for gap in gaps.into_iter().skip(1) {
            body = body.child(label(gap.to_owned()).wrap());
        }
        for lens in coverage {
            body = body
                .child(heading(format!(
                    "{} · {}",
                    value(&lens["name"]),
                    value(&lens["state"])
                )))
                .child(label(value(&lens["summary"]).to_owned()).wrap());
        }
    }
    if p.details {
        body = body.child(summary::markdown(value(&v["markdown"])))
    }
    body
}
fn q_is_same(f: &V, p: &Panel) -> bool {
    value(&f["body"]) == p.finding.text.trim()
}
