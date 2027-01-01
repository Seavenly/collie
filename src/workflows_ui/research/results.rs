//! Run actions only construct previews or editable drafts. A continuation
//! gets a new approval and a new lead, never a replay of a billable step.
use super::*;

fn strings(v: &V) -> impl Iterator<Item = &str> {
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(V::as_str)
        .filter(|s| !s.is_empty())
}

pub(crate) fn progress(parent: El, p: &V, now: u64) -> El {
    if !p.is_object() {
        return parent;
    }
    let mut body = col().key("research-progress-body").w_full().gap(9.);
    let mut counts = vec![];
    if let Some(deadline) = p["deadline"].as_u64() {
        let left = deadline.saturating_sub(now);
        counts.push(format!("{}m {:02}s remaining", left / 60, left % 60));
    }
    for (key, noun) in [
        ("remainingCalls", "call"),
        ("findings", "finding"),
        ("sources", "source"),
    ] {
        if let Some(count) = p[key].as_u64() {
            counts.push(format!(
                "{count} {noun}{}{}",
                if count == 1 { "" } else { "s" },
                if key == "remainingCalls" { " left" } else { "" }
            ));
        }
    }
    let mut line = vec![];
    if let Some(n) = p["round"].as_u64().filter(|n| *n > 0)
        && !value(&p["phase"]).starts_with("Research round ")
    {
        line.push(format!("Round {n}"));
    }
    if let Some(phase) = p["phase"].as_str().filter(|s| !s.is_empty()) {
        line.push(phase.to_owned());
    }
    if line.is_empty() {
        line.push("Preparing research".to_owned());
    }
    body = body
        .child(
            heading(line.join(" · "))
                .key("research-progress")
                .wrap_anywhere(),
        )
        .child(label(counts.join(" · ")).wrap());
    if let Some(latest) = p["latest"].as_str().filter(|s| !s.is_empty()) {
        body = body
            .child(heading("Latest evidence · untrusted").key("research-latest-title"))
            .child(
                label(latest)
                    .key("research-latest")
                    .wrap_anywhere()
                    .selectable(true),
            );
    }
    if let Some(questions) = p["questions"].as_array().filter(|q| !q.is_empty()) {
        body = body.child(heading("Open questions").key("research-questions"));
        for (i, q) in questions.iter().filter_map(V::as_str).enumerate() {
            body = body.child(
                label(q)
                    .key(format!("research-question-{i}"))
                    .wrap_anywhere(),
            );
        }
    }
    parent.child(body.child(divider()))
}

pub(crate) fn recommendation_text(v: &V) -> String {
    let refs = strings(&v["evidence"]).collect::<Vec<_>>().join(", ");
    let text = v.as_str().unwrap_or_else(|| value(&v["text"]));
    let mut message = if refs.is_empty() {
        text.to_owned()
    } else {
        format!("{text} · {refs}")
    };
    if let Some(warning) = v["warning"].as_str() {
        message.push_str(&format!("\nWarning · {warning}"));
    }
    message
}

pub(crate) fn finding_text(f: &V) -> String {
    let mut parts = Vec::new();
    let mut caption = Vec::new();
    if let Some(confidence) = f["confidence"].as_str() {
        caption.push(format!("Confidence · {confidence}"));
    }
    if let Some(n) = f["corroboration"].as_u64() {
        caption.push(format!("Corroboration · {n}"));
    }
    if !caption.is_empty() {
        parts.push(caption.join("   "));
    }
    if let Some(rows) = f["support"].as_array().filter(|rows| {
        rows.iter()
            .any(|r| r["at"].is_number() || r["observed"].is_boolean() || r["commit"].is_string())
    }) {
        for row in rows {
            let mut source = vec![];
            if row["at"].is_number() {
                source.push(timestamp(&row["at"]));
            }
            if let Some(observed) = row["observed"].as_bool() {
                source.push(
                    if observed {
                        "URL observed"
                    } else {
                        "Unverified citation"
                    }
                    .to_string(),
                );
            }
            if let Some(commit) = row["commit"].as_str() {
                source.push(format!("Revision · {commit}"));
            }
            if !source.is_empty() {
                parts.push(source.join(" · "));
            }
            if let Some(evidence) = row["evidence"].as_str() {
                parts.push(evidence.into());
            }
            if let Some(url) = row["source"].as_str() {
                parts.push(url.into());
            }
            if let Some(origin) = row["origin"]
                .as_str()
                .filter(|s| *s != value(&row["source"]))
            {
                parts.push(format!("Reported origin · {origin}"));
            }
        }
    } else {
        if let Some(e) = f["evidence"].as_str() {
            parts.push(e.to_string());
        }
        for evidence in f["support"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|s| s["evidence"].as_str())
        {
            if !parts.iter().any(|p| p == evidence) {
                parts.push(evidence.to_owned());
            }
        }
        let mut sources = vec![];
        for source in f["source"]
            .as_str()
            .into_iter()
            .chain(strings(&f["sources"]))
        {
            if !source.is_empty() && !sources.contains(&source) {
                sources.push(source);
            }
        }
        parts.extend(sources.into_iter().map(str::to_owned));
    }
    let origins = strings(&f["origins"]).collect::<Vec<_>>();
    if !origins.is_empty() {
        parts.push(format!("Origins · {}", origins.join(", ")));
    }
    parts.join("\n")
}

pub(crate) fn output(mut body: El, v: &V, report: bool, h: f32) -> El {
    if !v.is_object() {
        return body;
    }
    if let Some(continuity) = v["continuity"].as_str() {
        body = body.child(label(format!("Lead session · {continuity}")).wrap());
    }
    if let Some(summary) = v["summary"].as_str() {
        body = body
            .child(heading(if report { "Research report" } else { "Result" }))
            .child(label(summary).wrap_anywhere().selectable(true));
    }
    if let Some(rounds) = v["rounds"].as_u64() {
        body = body.child(
            label(format!(
                "{rounds} {} · {}",
                if rounds == 1 { "round" } else { "rounds" },
                value(&v["stop"])
            ))
            .wrap(),
        );
    }
    if let Some(items) = v["recommendations"]
        .as_array()
        .filter(|items| !items.is_empty())
    {
        body = body.child(heading("Recommendations"));
        for item in items {
            body = body.child(
                label(recommendation_text(item))
                    .wrap_anywhere()
                    .selectable(true),
            );
        }
    }
    if let Some(question) = v["challengeCheck"]["question"].as_str() {
        let status = value(&v["challengeCheck"]["status"]);
        body = body
            .child(heading(format!("Challenge follow-up · {status}")).wrap())
            .child(label(question).wrap_anywhere().selectable(true));
    }
    for (key, title) in [
        ("objections", "Independent challenge"),
        ("gaps", "Coverage gaps"),
        ("changes", "What changed"),
        ("overturned", "Overturned assumptions"),
        ("tasks", "Next investigations"),
        ("sources", "Observed sources"),
    ] {
        if !report && key == "gaps" {
            continue;
        }
        let mut items = strings(&v[key]).peekable();
        if items.peek().is_none() {
            continue;
        }
        body = body.child(heading(title));
        for item in items {
            body = body.child(label(item).wrap_anywhere().selectable(true));
        }
    }
    if let Some(plan) = v["plan"].as_str().filter(|s| !s.is_empty()) {
        body = body
            .child(heading("Proposed plan"))
            .child(label(plan).wrap_anywhere().selectable(true));
    }
    if let Some(findings) = v["findings"].as_array().filter(|items| !items.is_empty()) {
        body = body.child(heading("Evidence · untrusted"));
        for (i, f) in findings.iter().enumerate() {
            let claim = value(&f["claim"]);
            let name = f["id"]
                .as_str()
                .map(|id| format!("{id} · {claim}"))
                .unwrap_or_else(|| claim.to_owned());
            let mut row = rune::row().w_full().gap(4.).items_center().child(
                heading(name)
                    .wrap_anywhere()
                    .selectable(true)
                    .grow(1.)
                    .min_w(0.),
            );
            if report {
                row = row.child(controls::icon_button(
                    &format!("research-investigate-{i}"),
                    &format!("Investigate finding {}", i + 1),
                    ActionIcon::Search,
                    h >= 44.,
                    move |s, tx| investigate(s, tx, i),
                ));
            }
            body = body
                .child(divider())
                .child(row)
                .child(label(finding_text(f)).wrap_anywhere().selectable(true));
        }
    }
    if let Some(error) = v["observations"]["error"].as_str() {
        body = body.child(label(error).wrap_anywhere());
    }
    if let Some(results) = v["observations"]["results"]
        .as_array()
        .filter(|items| !items.is_empty())
    {
        body = body.child(heading("Local observations · untrusted"));
        for item in results {
            body = body.child(
                code(&item["request"].to_string())
                    .wrap_anywhere()
                    .selectable(true),
            );
            if let Some(error) = item["error"].as_str() {
                body = body.child(label(error).wrap_anywhere());
            } else {
                body = body.child(
                    code(&serde_json::to_string_pretty(&item["output"]).unwrap_or_default())
                        .wrap_anywhere()
                        .selectable(true),
                );
            }
        }
    } else if let Some(requests) = v["local"].as_array().filter(|items| !items.is_empty()) {
        body = body.child(heading("Requested local checks"));
        for item in requests {
            body = body.child(code(&item.to_string()).wrap_anywhere().selectable(true));
        }
    }
    body
}

fn continuation_input(v: &V, question: Option<&str>) -> V {
    let mut q = v["research"].clone();
    q["continue_from"] = v["id"].clone();
    if let Some(obj) = q.as_object_mut() {
        obj.remove("follow_up");
        obj.remove("refresh_revision");
        if obj.get("mode").is_some_and(|v| v == "by") {
            obj.insert("mode".into(), json!("up_to"));
            obj.remove("deadline");
        }
    }
    if let Some(text) = question {
        q["follow_up"] = json!(text);
    }
    q
}

fn investigate(s: &mut State, tx: &mut Tx, i: usize) {
    let f = &s.workflows.as_ref().unwrap().detail["report"]["findings"][i];
    let id = value(&f["id"]);
    let claim = value(&f["claim"]).chars().take(360).collect::<String>();
    let question = format!(
        "Investigate finding {id} in depth. Seek independent evidence and counterexamples for this untrusted claim. {claim}"
    );
    follow_up(s, tx, Some(&question), false);
}

fn follow_up(s: &mut State, tx: &mut Tx, question: Option<&str>, refresh: bool) {
    let v = &s.workflows.as_ref().unwrap().detail;
    let mut input = continuation_input(v, question);
    if refresh {
        input["refresh_revision"] = json!(true);
    }
    let owner = v["owner"].as_str().map(str::to_string);
    let mut q = request(input, value(&v["profile"]), &owner, value(&v["program"]));
    if v["program"] == "adhoc" {
        plan::copy_definition(&mut q, v);
    }
    send(s, tx, q);
}

pub(crate) fn actions(mut body: El, d: &Dialog, h: f32) -> El {
    let v = &d.detail;
    if !v["steps"]
        .as_array()
        .is_some_and(|steps| steps.iter().any(|s| s["state"] == "complete"))
    {
        return body;
    }
    let open = d.research_actions.as_deref() == v["id"].as_str();
    let mut bar = row()
        .items_center()
        .w_full()
        .gap(4.)
        .child(
            controls::settings_disclosure(
                "research-actions",
                "Next steps",
                open,
                h,
                move |s, _| {
                    let d = s.workflows.as_mut().unwrap();
                    d.research_actions = (!open).then(|| value(&d.detail["id"]).to_owned());
                },
            )
            .w(0.)
            .grow(1.),
        )
        .child(controls::copy_run_id(
            "research-copy",
            value(&v["id"]),
            h >= 44.,
        ));
    if v["report"].is_object() && matches!(value(&v["state"]), "complete" | "incomplete") {
        bar = bar.child(
            controls::icon_button(
                "research-save",
                "Save project plan on task host",
                ActionIcon::Bookmark,
                h >= 44.,
                |s, tx| {
                    let id = s.workflows.as_ref().unwrap().detail["id"].clone();
                    send(s, tx, json!({"action":"research_save","id":id}));
                },
            )
            .disable_action_if(d.pending.is_some()),
        );
    }
    body = body.child(divider()).child(bar);
    if let Some(path) = v["savedPlan"].as_str() {
        body = body.child(
            label(format!("Plan saved on task host · {path}"))
                .key("research-saved")
                .wrap_anywhere()
                .selectable(true),
        );
    }
    body = schedule::status(body, d, h);
    if !open {
        return body;
    }
    const CHALLENGE: &str = "Challenge the previous recommendation. Test the strongest alternative and identify evidence that would change the conclusion.";
    let mut choices = buttons()
        .child(
            chrome_button(
                "research-continue",
                "Preview continuation",
                false,
                |s, tx| follow_up(s, tx, None, false),
            )
            .h(h)
            .disable_action_if(d.pending.is_some()),
        )
        .child(
            chrome_button("research-challenge", "Challenge", false, |s, tx| {
                follow_up(s, tx, Some(CHALLENGE), false)
            })
            .h(h)
            .disable_action_if(d.pending.is_some()),
        );
    if v["local"]["commit"].is_string() {
        choices = choices.child(
            chrome_button(
                "research-refresh-revision",
                "Preview latest revision",
                false,
                |s, tx| follow_up(s, tx, None, true),
            )
            .h(h)
            .disable_action_if(d.pending.is_some()),
        );
    }
    if v["report"]["summary"].is_string() {
        choices = choices.child(
            chrome_button(
                "research-feature",
                "Draft feature",
                false,
                flock::research_feature,
            )
            .h(h)
            .disable_action_if(d.pending.is_some()),
        );
    }
    body = body.child(choices.key("research-handoffs"));
    if v["state"] == "complete" && v["research"]["web"] == true {
        let mut briefs = buttons();
        for (key, name, engineering) in [
            ("research-engineering", "Use in engineering brief", true),
            ("research-morning", "Use in morning brief", false),
        ] {
            let server = d.host.clone();

            briefs = briefs.child(
                chrome_button(key, name, false, move |s, tx| {
                    let run = s.workflows.as_mut().unwrap().detail.take();
                    close(s, tx);
                    crate::today_ui::preview_research(s, tx, &server, &run, engineering);
                })
                .h(h)
                .disable_action_if(d.pending.is_some()),
            );
        }
        body = body.child(briefs.key("research-briefs"));
        body = schedule::offer(body, d, h);
    }
    body
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sources_and_recommendations_keep_all_evidence() {
        let finding = json!({"source":"one", "evidence":"first", "support":[{"evidence":"first"},{"evidence":"second"}],
            "sources":["one","two"], "origins":["A","B"],"confidence":"Multiple origins", "corroboration":1});
        let rendered = finding_text(&finding);
        assert!(rendered.contains("first\nsecond\none\ntwo"));
        assert!(rendered.contains("Origins · A, B"));
        assert_eq!(
            recommendation_text(&json!({"text":"Proceed","evidence":["F1","F3"]})),
            "Proceed · F1, F3"
        );
    }

    #[test]
    fn follow_up_keeps_scope_and_replaces_expired_deadline() {
        let v = json!({"id":"run","research":{"mode":"by","deadline":88,"seconds":30,"local":{"experiments":true},"objective":"Analyze","continue_from":"old","follow_up":"Old question","refresh_revision":true}});
        let q = continuation_input(&v, None);
        assert_eq!(
            q,
            json!({"mode":"up_to","seconds":30,"local":{"experiments":true},"objective":"Analyze","continue_from":"run"})
        );
        assert_eq!(
            continuation_input(&v, Some("Question"))["follow_up"],
            "Question"
        );
    }
}
