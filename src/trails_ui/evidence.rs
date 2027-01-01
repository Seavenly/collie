use super::*;

#[derive(Default)]
pub(super) struct Evidence {
    pub(super) text: String,
    truncated: bool,
    notices: Vec<String>,
    rows: Vec<Row>,
    raw: bool,
}

#[derive(Default)]
struct Row {
    label: String,
    title: String,
    detail: String,
    verification: String,
}

impl Evidence {
    pub(super) fn read(response: &V, id: &str, key: Option<&str>) -> Result<Self, String> {
        if response["id"] != id || key.is_none() || response["key"].as_str() != key {
            return Err("Evidence did not match the selected step.".into());
        }
        let text = response["text"].as_str().ok_or("Evidence unavailable.")?;
        let mut notices = Vec::new();
        let rows = summarize(text, &mut notices);
        Ok(Self {
            text: text.into(),
            truncated: response["truncated"] == true,
            notices,
            rows,
            raw: false,
        })
    }
}

// Summarize known result shapes once on receipt. Unknown/custom outputs stay
// available verbatim, including fields not covered by the summary.
fn summarize(text: &str, notices: &mut Vec<String>) -> Vec<Row> {
    let Ok(value) = serde_json::from_str::<V>(text) else {
        return vec![];
    };
    let mut rows = Vec::new();
    let research = value["tasks"].is_array() || value["objections"].is_array();
    if research {
        notices.push("Research evidence is untrusted. Review the sources before acting.".into());
        for (name, key) in [
            ("Summary", "summary"),
            ("Lead session", "continuity"),
            ("Stopped", "stop"),
            ("Proposed plan", "plan"),
        ] {
            if let Some(text) = value[key].as_str().filter(|v| !v.is_empty()) {
                rows.push(Row {
                    label: name.into(),
                    detail: text.into(),
                    ..Row::default()
                });
            }
        }
        if let Some(question) = value["challengeCheck"]["question"].as_str() {
            rows.push(Row {
                label: "Challenge follow-up".into(),
                title: value["challengeCheck"]["status"]
                    .as_str()
                    .unwrap_or_default()
                    .into(),
                detail: question.into(),
                ..Row::default()
            });
        }
        for recommendation in value["recommendations"].as_array().into_iter().flatten() {
            rows.push(Row {
                label: "Recommendation".into(),
                detail: crate::workflows_ui::research::recommendation_text(recommendation),
                ..Row::default()
            });
        }
        if let Some(error) = value["observations"]["error"].as_str() {
            rows.push(Row {
                label: "Observation unavailable".into(),
                detail: error.into(),
                ..Row::default()
            });
        }
        for result in value["observations"]["results"]
            .as_array()
            .into_iter()
            .flatten()
        {
            rows.push(Row {
                label: "Local observation".into(),
                title: result["request"].to_string(),
                detail: result["error"]
                    .as_str()
                    .map(str::to_owned)
                    .unwrap_or_else(|| result["output"].to_string()),
                ..Row::default()
            });
        }
        for (name, key) in [
            ("Independent challenge", "objections"),
            ("What changed", "changes"),
            ("Overturned assumptions", "overturned"),
            ("Coverage gap", "gaps"),
            ("Investigation", "tasks"),
        ] {
            for detail in value[key]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(V::as_str)
            {
                rows.push(Row {
                    label: name.into(),
                    detail: detail.into(),
                    ..Row::default()
                });
            }
        }
    }
    for (name, key) in [
        ("Failure", "error"),
        ("Next action", "humanAction"),
        ("Command", "command"),
        ("Outcome", "status"),
    ] {
        if let Some(v) = value[key].as_str().filter(|v| !v.is_empty()) {
            rows.push(Row {
                label: name.into(),
                detail: v.into(),
                ..Row::default()
            });
        }
    }
    let audit = value.get("audited").unwrap_or(&value);
    for (title, key) in [
        ("Slice", "slices"),
        ("Disputed", "contested"),
        ("Finding", "findings"),
        ("Missed", "missed"),
    ] {
        let items = if key == "slices" {
            &value[key]
        } else {
            &audit[key]
        };
        let Some(items) = items.as_array() else {
            continue;
        };
        let start = rows.len();
        for item in items {
            if rows.len() - start == 12 {
                break;
            }
            if research && let Some(claim) = item["claim"].as_str() {
                let detail = crate::workflows_ui::research::finding_text(item);
                rows.push(Row {
                    label: item["id"]
                        .as_str()
                        .map(|id| format!("{title} · {id}"))
                        .unwrap_or_else(|| title.into()),
                    title: claim.into(),
                    detail,
                    ..Row::default()
                });
                continue;
            }
            let detail = ["behavior", "body", "reason", "resolution"]
                .iter()
                .filter_map(|k| item[*k].as_str())
                .filter(|v| !v.is_empty())
                .collect::<Vec<_>>()
                .join("\n");
            let heading = item["title"].as_str().unwrap_or_default();
            let verification = item["verificationMode"].as_str().unwrap_or_default();
            if detail.is_empty() && heading.is_empty() && verification.is_empty() {
                continue;
            }
            let suffix = ["tier", "path", "file", "line"]
                .iter()
                .filter_map(|k| match &item[*k] {
                    V::String(s) => Some(s.clone()),
                    V::Number(n) => Some(n.to_string()),
                    _ => None,
                })
                .collect::<Vec<_>>()
                .join(" · ");
            let label = if suffix.is_empty() {
                title.to_string()
            } else {
                format!("{title} · {suffix}")
            };
            rows.push(Row {
                label,
                title: heading.into(),
                detail,
                verification: verification.into(),
            });
        }
        let shown = rows.len() - start;
        if shown < items.len() {
            notices.push(format!(
                "{title} · Showing {shown} of {} in the summary",
                items.len()
            ));
        }
    }
    if let Some(output) = value["output"].as_str().filter(|v| !v.is_empty()) {
        rows.push(Row {
            label: "Output".into(),
            detail: output.into(),
            ..Row::default()
        });
    }
    rows
}

pub(super) fn view(mut body: El, t: &Trails, height: f32) -> El {
    let loading = t.evidence.loading();
    let title = if loading {
        "Loading evidence…"
    } else if t.evidence.error.is_some() {
        "Retry evidence"
    } else {
        "Evidence"
    };
    let touch = height >= 44.;
    let disclosure = controls::settings_disclosure(
        "trail-evidence",
        title,
        loading || t.body.is_some(),
        height,
        |s, tx| {
            if s.trails.body.is_some() || s.trails.evidence.loading() {
                s.trails.reset_node(s.trails.location.node.clone());
            } else {
                feed::evidence(s, tx);
            }
        },
    );
    body = body.child(
        row()
            .key("trail-evidence-header")
            .w_full()
            .items_center()
            .child(disclosure.w(0.).grow(1.))
            .children(
                t.body
                    .as_ref()
                    .filter(|value| !value.text.trim().is_empty())
                    .map(|value| {
                        let title = if value.truncated {
                            "Copy partial evidence"
                        } else {
                            "Copy raw evidence"
                        };
                        controls::icon_button(
                            "trail-copy-evidence",
                            title,
                            ActionIcon::Copy,
                            touch,
                            |s, tx| {
                                if let Some(value) = &s.trails.body {
                                    crate::command_ui::navigation::copy_and_announce(
                                        tx,
                                        value.text.clone(),
                                        if value.truncated {
                                            "Partial evidence copied"
                                        } else {
                                            "Evidence copied"
                                        },
                                    );
                                }
                            },
                        )
                    }),
            ),
    );
    if let Some(e) = &t.evidence.error {
        return body.child(error(e));
    }
    let Some(value) = &t.body else { return body };
    if value.truncated {
        body = body.child(
            label("The host returned only the beginning of this evidence.")
                .wrap()
                .color(color(theme::WORKING)),
        );
    }
    if value.text.trim().is_empty() {
        return body.child(label("This step returned no text.").wrap());
    }
    if !value.rows.is_empty() {
        let mut modes = controls::segmented_group("Evidence format")
            .key("trail-evidence-modes")
            .w_full();
        for (raw, key, label) in [
            (false, "trail-summary", "Summary"),
            (true, "trail-raw", "Raw"),
        ] {
            modes = modes.child(
                controls::segment(
                    "trail-evidence-format",
                    key,
                    label,
                    value.raw == raw,
                    touch,
                    move |s, _| {
                        if let Some(body) = &mut s.trails.body {
                            body.raw = raw;
                        }
                    },
                )
                .grow(1.),
            );
        }
        body = body.child(modes);
        if !value.raw {
            for notice in &value.notices {
                body = body.child(label(notice).wrap().color(color(theme::WORKING)));
            }
            for (
                i,
                Row {
                    label: kind,
                    title,
                    detail,
                    verification,
                },
            ) in value.rows.iter().enumerate()
            {
                body = body.child(
                    col()
                        .key(format!("trail-result-{i}"))
                        .gap(3.)
                        .w_full()
                        .child(label(kind).wrap_anywhere())
                        .children((!title.is_empty()).then(|| {
                            text(title)
                                .font(font(14., 600.))
                                .color(color(theme::TEXT))
                                .wrap_anywhere()
                                .selectable(true)
                        }))
                        .children((!detail.is_empty()).then(|| {
                            text(detail)
                                .font(if matches!(kind.as_str(), "Command" | "Output") {
                                    crate::ui::mono()
                                } else {
                                    font(14., 400.)
                                })
                                .color(color(theme::TEXT))
                                .wrap_anywhere()
                                .selectable(true)
                        }))
                        .children((!verification.is_empty()).then(|| {
                            label(format!("Verification · {verification}")).wrap_anywhere()
                        })),
                );
            }
            return body;
        }
    }
    body.child(
        text(&value.text)
            .key("trail-source")
            .font(crate::ui::mono())
            .color(color(theme::TEXT))
            .w_full()
            .wrap_anywhere()
            .selectable(true),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn research_keeps_challenge_visible_alongside_citations() {
        let text =
            json!({"summary":"Conclusion","objections":["Counterexample"],"gaps":["Unknown"],
            "findings":[{"claim":"Claim","source":"Paper","evidence":"Measurement"}]})
            .to_string();
        let rows = summarize(&text, &mut Vec::new());
        assert_eq!(rows[0].detail, "Conclusion");
        assert_eq!(rows[1].detail, "Counterexample");
        assert_eq!(rows[2].detail, "Unknown");
        assert_eq!(rows[3].title, "Claim");
        assert_eq!(rows[3].detail, "Measurement\nPaper");
    }

    #[test]
    fn incomplete_summaries_count_rendered_items_and_keep_exact_text() {
        let mut items = vec![json!({"unknown":true})];
        items.extend((1..17).map(|i| json!({"title":format!("Issue {i}")})));
        let text = json!({"audited":{"findings":items},"output":"log","error":"failed","humanAction":"review"}).to_string();
        let value = Evidence::read(
            &json!({"id":"run","key":"step","text":text}),
            "run",
            Some("step"),
        )
        .unwrap();
        assert_eq!(value.text, text);
        assert_eq!(value.rows[0].label, "Failure");
        assert_eq!(value.rows[1].label, "Next action");
        assert_eq!(value.rows.last().unwrap().label, "Output");
        assert_eq!(value.rows.len(), 15);
        assert!(value.notices[0].contains("12 of 17"));
    }

    #[test]
    fn only_the_requested_step_can_supply_partial_or_empty_evidence() {
        let mut response = json!({"id":"run", "key":"step", "text":"{", "truncated":true});
        assert!(Evidence::read(&response, "other", Some("step")).is_err());
        assert!(Evidence::read(&response, "run", Some("other")).is_err());
        assert!(Evidence::read(&response, "run", None).is_err());
        let partial = Evidence::read(&response, "run", Some("step")).unwrap();
        assert_eq!(partial.text, "{");
        assert!(partial.rows.is_empty());
        assert!(partial.truncated);
        response["text"] = json!("");
        assert!(
            Evidence::read(&response, "run", Some("step"))
                .unwrap()
                .text
                .is_empty()
        );
    }
}
