use super::run::{action, show};
use super::*;

pub(super) fn view(d: &Dialog, h: f32) -> El {
    let p = &d.native;
    let v = &p.data;
    let id = &v["id"];
    let revision = &v["revision"];
    if let Some(editor) = &p.finding {
        return editor.view(h, v);
    }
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
        body = body.child(controls::settings_disclosure(
            "flock-payload",
            "Exact request",
            p.details,
            h,
            |s, _| {
                let p = current(s);
                p.details = !p.details;
            },
        ));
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
    let agreed = v["alignment"]["agreed"].as_u64().unwrap_or_default();
    let unresolved = v["alignment"]["open"].as_u64().unwrap_or_default();
    if agreed + unresolved > 0 {
        let mut text = format!(
            "{agreed} {} aligned by the reviewer and auditor",
            if agreed == 1 { "dispute" } else { "disputes" }
        );
        if unresolved > 0 {
            text.push_str(&format!(" · {unresolved} need your decision"));
        }
        body = body.child(label(text).key("flock-alignment").wrap());
    }
    body = body.child(heading(format!(
        "{} · {} draft {}",
        value(&v["posture"]),
        v["draft_total"],
        if v["draft_total"] == 1 {
            "comment"
        } else {
            "comments"
        }
    )));
    let gaps = strings(&v["coverage_gaps"]);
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
    let optional = strings(&v["optional_failures"]);
    if !optional.is_empty() {
        let mut steps = col()
            .key("flock-optional")
            .w_full()
            .gap(4.)
            .child(heading("Optional steps unavailable"));
        for line in optional {
            steps = steps.child(label(line.to_owned()).wrap());
        }
        body = body.child(steps);
    }
    let notes = strings(&v["coverage_notes"]);
    let mut blockers = col().w_full().key("flock-blockers").gap(6.);
    for blocker in v["draft_blockers"].as_array().into_iter().flatten() {
        blockers = blockers.child(label(show(blocker)).wrap());
    }
    body = body.child(blockers);
    let mut bar = controls::segmented_group("Draft urgency").flex_wrap();
    for (key, title) in [
        ("standard", "Standard"),
        ("fast", "Fast"),
        ("hotfix", "Hotfix"),
    ] {
        let selected = v["urgency"] == key;
        let q = json!({"action":"review_edit","id":id,"revision":revision,"urgency":key});
        bar = bar.child(controls::segment(
            "flock-urgency",
            &format!("flock-urgency-{key}"),
            title,
            selected,
            h >= 44.,
            move |s, tx| {
                if !selected {
                    send(s, tx, q.clone());
                }
            },
        ));
    }
    body = body.child(buttons().child(label("Draft urgency")).child(bar));
    body = body.child(controls::settings_disclosure(
        "flock-review-context",
        "Review details",
        p.review_context,
        h,
        |s, _| {
            let p = current(s);
            p.review_context = !p.review_context;
        },
    ));
    if p.review_context {
        let mut context = col().key("review-context").w_full().gap(6.);
        if let Some(observed) = v["census"]["observed"].as_u64() {
            let count = v["census"]["reported"].as_u64().map_or_else(
                || observed.to_string(),
                |total| format!("{observed} of {total}"),
            );
            context = context.child(label(format!("{count} files in scope")).wrap());
        }
        if let Some(effort) = v["effort"].as_str() {
            context = context.child(label(effort.to_string()).wrap());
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
                context = context.child(label(counts.join(" · ")).wrap());
            }
        }
        if let Some(text) = overview_states(&v["page_check"]) {
            context = context.child(label(text).key("flock-overview-check").wrap());
        }
        body = body.child(context);
    }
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
        body = body.child(buttons().key("flock-draft-actions").child(action(
            "draft",
            "Preview GitHub draft",
            h,
            json!({"action":"review_preview_draft","id":id,"revision":revision}),
        )));
    }
    for (i, f) in v["findings"].as_array().into_iter().flatten().enumerate() {
        let key = value(&f["id"]).to_string();
        let mut item = col()
            .key(format!("flock-finding-{key}"))
            .w_full()
            .gap(10.)
            .child(divider())
            .child(heading(format!(
                "{} · {}:{}",
                value(&f["tier"]),
                value(&f["path"]),
                f["line"]
            )))
            .child(label(value(&f["body"])).color(color(theme::TEXT)).wrap());
        if let Some(evidence) = f["evidence"].as_str().filter(|s| !s.trim().is_empty()) {
            item = item.child(label(format!("Private evidence · {evidence}")).wrap());
        }
        if let Some(confidence) = f["confidence"].as_f64() {
            item = item
                .child(label(format!("Reviewer confidence · {:.0}%", confidence * 100.)).wrap());
        }
        if let Some(reason) = f["excluded"].as_str() {
            item = item.child(label(format!("Excluded · {reason}")).wrap());
        }
        if f["audit"].is_object() {
            item = item.child(label(value(&f["audit"]["evidence"])).wrap())
        }
        if let Some(status) = f["dispute"]["status"].as_str() {
            item = item.child(label(status.to_owned()).wrap());
        }
        if let Some(status) = f["placement"]["status"].as_str() {
            item = item.child(label(status.to_owned()).wrap());
        }
        for position in f["dispute"]["positions"].as_array().into_iter().flatten() {
            item = item.child(
                label(format!(
                    "{} · {}",
                    value(&position["name"]),
                    value(&position["evidence"])
                ))
                .wrap(),
            );
        }
        if f["group"] == "missed" {
            body = body.child(item.child(label("Local audit observation")));
            continue;
        }
        let q = json!({"action":"review_edit","id":id,"revision":revision,"finding":key});
        let mut bar = buttons().key("finding-actions");
        if f["group"] == "contested" {
            for resolve in ["restore", "strike"] {
                let mut edit = q.clone();
                edit["resolution"] = json!(resolve);
                bar = bar.child(
                    action(
                        &format!("{resolve}-{i}"),
                        if resolve == "restore" {
                            "Restore"
                        } else {
                            "Strike"
                        },
                        h,
                        edit,
                    )
                    .disable_action_if(f["resolution"] == resolve && f["resolved_by"] == "user"),
                )
            }
        }
        if f["in_draft"] == true || f["excluded"] == "Excluded by reviewer" {
            let mut draft = q;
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
        }
        item = item.child(
            bar.child(
                chrome_button(&format!("flock-edit-{i}"), "Edit", false, move |s, tx| {
                    let p = current(s);
                    let finding = &p.data["findings"][i];
                    if finding["id"] == key {
                        p.finding = Some(Editor {
                            id: key.clone(),
                            index: i,
                            text: TextEdit::new(value(&finding["body"])),
                            tier: value(&finding["tier"]).to_owned(),
                        });
                        tx.scroll_to_instant("flow-scroll", 0., 0.);
                        tx.focus_when_shown("flock-field-finding", tx.by_keys());
                    }
                })
                .h(h),
            ),
        );
        body = body.child(item);
    }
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
    if !coverage.is_empty() || gaps.len() > 1 || !notes.is_empty() {
        body = body.child(heading("Review coverage"));
        for gap in gaps.into_iter().skip(1) {
            body = body.child(label(gap.to_owned()).wrap());
        }
        if !notes.is_empty() {
            body = body.child(
                label(format!(
                    "Coverage notes · reported by workers, not counted as gaps\n{}",
                    notes.join("\n")
                ))
                .key("flock-coverage-notes")
                .wrap(),
            );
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
    body = body.child(controls::settings_disclosure(
        "flock-markdown",
        "Markdown report",
        p.details,
        h,
        |s, _| {
            let p = current(s);
            p.details = !p.details;
        },
    ));
    if p.details {
        body = body.child(summary::markdown(value(&v["markdown"])))
    }
    body
}
fn strings(v: &V) -> Vec<&str> {
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(V::as_str)
        .filter(|s| !s.trim().is_empty())
        .collect()
}

/// Summarize how the overview check ended, claim by claim.
fn overview_states(check: &V) -> Option<String> {
    let notes = check["annotations"].as_array()?;
    let count = |state: &str| notes.iter().filter(|n| n["state"] == state).count();
    let parts = [
        ("aligned", "aligned on recheck"),
        ("changed", "revised, not rechecked"),
        ("kept", "kept, not rechecked"),
        ("reverted", "original kept"),
        ("open", "open"),
    ]
    .into_iter()
    .filter_map(|(state, name)| {
        let n = count(state);
        (n > 0).then(|| format!("{n} {name}"))
    })
    .collect::<Vec<_>>();
    (!parts.is_empty()).then(|| format!("Overview check · {}", parts.join(" · ")))
}

/// The entire edit stays local until the user saves it against this report revision.
pub(super) struct Editor {
    id: String,
    index: usize,
    text: TextEdit,
    tier: String,
}

impl Editor {
    fn error(&self) -> Option<&'static str> {
        let text = self.text.text.trim();
        if text.is_empty() {
            Some("Enter a comment for the author.")
        } else if text.len() > 8192 {
            Some("Shorten the comment to 8,192 bytes or fewer.")
        } else if text.contains('\0') {
            Some("Remove the null character from the comment.")
        } else {
            None
        }
    }

    fn view(&self, h: f32, report: &V) -> El {
        let finding = &report["findings"][self.index];
        let mut tiers = controls::segmented_group("Severity").flex_wrap();
        for (tier, title) in [
            ("critical", "Critical"),
            ("important", "Important"),
            ("recommended", "Recommended"),
            ("nit", "Nit"),
        ] {
            let selected = self.tier == tier;
            tiers = tiers.child(
                controls::segment(
                    "flock-severity",
                    &format!("flock-tier-{tier}"),
                    title,
                    selected,
                    h >= 44.,
                    move |s, _| {
                        if let Some(editor) = &mut current(s).finding {
                            editor.tier = tier.into();
                        }
                    },
                )
                .h(h),
            );
        }
        let input = text_input(&self.text, font(14., 400.))
            .key("flock-field-finding")
            .label("Comment for the author")
            .w_full()
            .padding(8.)
            .min_h(h)
            .fill(color(theme::FIELD))
            .color(color(theme::TEXT))
            .on_edit(|s: &mut State| &mut current(s).finding.as_mut().unwrap().text);
        col().w_full().gap(10.)
            .child(heading(format!("{} · line {}", value(&finding["path"]), finding["line"])))
            .child(label("Comment for the author"))
            .child(auto_grow(input, 3, 10).key("flock-field-finding-container"))
            .children(self.error().map(|e| label(e).key("finding-error").wrap()))
            .child(label("Severity"))
            .child(tiers)
            .child(label("Saving updates this report. Creating a pending GitHub review requires separate approval.").wrap())
    }

    pub(super) fn footer(&self, d: &Dialog, h: f32, compact: bool) -> El {
        let report = &d.native.data;
        let original = &report["findings"][self.index];
        let mut q = json!({"action":"review_edit","id":report["id"],"revision":report["revision"],"finding":self.id});
        let body = self.text.text.trim();
        let changed_body = value(&original["body"]).trim() != body;
        let changed_tier = original["tier"] != self.tier;
        if changed_body {
            q["body"] = json!(body);
        }
        if changed_tier {
            q["tier"] = json!(self.tier);
        }
        let disabled =
            d.pending.is_some() || self.error().is_some() || !(changed_body || changed_tier);
        col().w_full().key("finding-footer").child(divider()).child(
            buttons()
                .padding(10.)
                .child(
                    primary_button(
                        "flock-correct",
                        if compact { "Save" } else { "Save changes" },
                        move |s, tx| send(s, tx, q.clone()),
                    )
                    .label("Save changes")
                    .h(h)
                    .disable_action_if(disabled),
                )
                .child(
                    controls::secondary_button("flock-cancel-edit", "Cancel", h >= 44., back)
                        .h(h)
                        .disable_action_if(d.pending.is_some()),
                ),
        )
    }

    pub(super) fn restore(&self, report: &V, tx: &mut Tx) {
        if let Some(i) = report["findings"]
            .as_array()
            .and_then(|items| items.iter().position(|f| f["id"] == self.id))
        {
            let key = format!("flock-edit-{i}");
            tx.focus_when_shown(&key, tx.by_keys());
            tx.scroll_into_view_in("flow-scroll", key);
        }
    }
}
