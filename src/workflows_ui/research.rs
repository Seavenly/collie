//! Research stays on the receipt-backed preview/start path. Never copy a
//! checkout, chat transcript or another activity's settings into the prompt.
use super::*;
use time::{OffsetDateTime, format_description::well_known::Rfc3339};
mod handoff;
pub(super) use handoff::feature_goal;
mod results;
pub(super) mod schedule;
pub(super) use results::{actions, output};
pub(crate) use results::{finding_text, progress, recommendation_text};
#[derive(Clone, Copy, PartialEq)]
enum Scope {
    Supplied,
    Web,
    Local,
}

pub(super) struct Draft {
    objective: TextEdit,
    context: TextEdit,
    duration: TextEdit,
    deadline: TextEdit,
    prior: TextEdit,
    follow_up: TextEdit,
    repo: TextEdit,
    paths: TextEdit,
    experiments: bool,
    mode: &'static str,
    scope: Scope,
    resumed: bool,
}

fn timestamp(v: &V) -> String {
    v.as_i64()
        .and_then(|s| OffsetDateTime::from_unix_timestamp(s).ok())
        .and_then(|dt| dt.format(&Rfc3339).ok())
        .unwrap_or_else(|| v.as_u64().map(|s| s.to_string()).unwrap_or_default())
}

fn duration(v: &V) -> String {
    match v.as_u64() {
        Some(n) if n % 60 == 0 => format!("{}m", n / 60),
        Some(n) => format!("{n}s"),
        _ => String::new(),
    }
}

impl Draft {
    pub(super) fn new(q: &V) -> Self {
        Self {
            objective: TextEdit::new(value(&q["objective"])),
            context: TextEdit::new(value(&q["context"])),
            duration: TextEdit::new(duration(&q["seconds"])),
            deadline: TextEdit::new(timestamp(&q["deadline"])),
            prior: TextEdit::new(value(&q["continue_from"])),
            follow_up: TextEdit::new(value(&q["follow_up"])),
            repo: TextEdit::new(value(&q["local"]["repo"])),
            paths: TextEdit::new(
                q["local"]["paths"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(V::as_str)
                    .collect::<Vec<_>>()
                    .join("\n"),
            ),
            experiments: q["local"]["experiments"] == true,
            mode: match value(&q["mode"]) {
                "for" => "for",
                "by" => "by",
                _ => "up_to",
            },
            scope: if q["web"] == true {
                Scope::Web
            } else if q["local"].is_object() {
                Scope::Local
            } else {
                Scope::Supplied
            },
            resumed: q["lead"] == "resumed",
        }
    }
    fn input(&self) -> Result<V, &'static str> {
        let objective = self.objective.text.trim();
        if objective.is_empty() {
            return Err("Enter a research question.");
        }
        let mut q = json!({"objective":objective, "mode":self.mode,
            "lead":if self.resumed {"resumed"} else {"fresh"}, "web":self.scope==Scope::Web});
        if self.scope == Scope::Local {
            let repo = self.repo.text.trim();
            let paths = self
                .paths
                .text
                .lines()
                .map(str::trim)
                .filter(|p| !p.is_empty())
                .collect::<Vec<_>>();
            if repo.is_empty() && paths.is_empty() && !self.experiments {
                return Err("Select repository paths or enable experiments.");
            }
            q["local"] = json!({"experiments":self.experiments});
            if !repo.is_empty() || !paths.is_empty() {
                if !repo.starts_with('/') || !(1..=16).contains(&paths.len()) {
                    return Err("Enter an absolute Git root and 1 to 16 relative paths.");
                }
                q["local"]["repo"] = json!(repo);
                q["local"]["paths"] = json!(paths);
            }
        }
        let amount = self.duration.text.trim();
        if !amount.is_empty() {
            let (digits, unit) = amount.strip_suffix('s').map_or_else(
                || (amount.strip_suffix('m').unwrap_or(amount), 60),
                |n| (n, 1),
            );
            let seconds = digits
                .trim()
                .parse::<u64>()
                .ok()
                .and_then(|n| n.checked_mul(unit))
                .filter(|n| *n >= 30)
                .ok_or("Use at least 30 seconds, such as 20m or 90s.")?;
            q["seconds"] = json!(seconds);
        }
        if self.mode == "by" {
            let deadline = self.deadline.text.trim();
            let t = OffsetDateTime::parse(deadline, &Rfc3339)
                .ok()
                .map(|v| v.unix_timestamp())
                .or_else(|| deadline.parse::<i64>().ok())
                .filter(|v| *v > 0)
                .ok_or("Enter a date and time with a UTC offset or a Unix timestamp.")?;
            q["deadline"] = json!(t);
        }
        for (key, edit) in [("context", &self.context), ("continue_from", &self.prior)] {
            if !edit.text.trim().is_empty() {
                q[key] = json!(edit.text.trim());
            }
        }
        if q["continue_from"].is_string() && !self.follow_up.text.trim().is_empty() {
            q["follow_up"] = json!(self.follow_up.text.trim());
        }
        Ok(q)
    }
}

fn disclosure(scope: Scope, resumed: bool, experiments: bool) -> El {
    let sharing = match scope {
        Scope::Web => {
            "Your objective, context and prior evidence may influence public web queries. Omit private details."
        }
        Scope::Local => {
            "Workers may receive text from approved files at the pinned revision. Keep secrets out. Web search is off."
        }
        Scope::Supplied => "Workers use supplied evidence only. Web search is off.",
    };
    let mut body = col().w_full().gap(4.).child(label(sharing).wrap());
    if scope == Scope::Local && experiments {
        let notice = "Allow agent-written JavaScript on approved inputs in an isolated runtime without file or network access.";
        body = body.child(label(notice).key("research-experiment-notice").wrap());
    }
    if resumed {
        let notice = "The provider may retain the lead conversation. If continuity fails, a fresh lead can use saved evidence.";
        body = body.child(label(notice).key("research-lead-notice").wrap());
    }
    body
}

pub(super) fn form(mut body: El, d: &Dialog, h: f32) -> (El, Option<catalog::Preview>) {
    let t = &d.native.research;
    let touch = h >= 44.;
    let mut timing = controls::segmented_group("Research timing").flex_wrap();
    for (mode, name) in [("up_to", "Up to"), ("for", "For"), ("by", "Deliver by")] {
        timing = timing.child(controls::segment(
            "research-timing",
            &format!("research-{mode}"),
            name,
            t.mode == mode,
            touch,
            move |s, _| {
                s.workflows.as_mut().unwrap().native.research.mode = mode;
            },
        ));
    }
    body = body
        .child(heading("Research question"))
        .child(flock::field(
            &t.objective,
            "Research question",
            "What decision should this inform?",
            "research-objective",
            |p| &mut p.research.objective,
            true,
            h,
        ))
        .child(heading("Timing"))
        .child(timing);
    if t.mode == "by" {
        body = body.child(flock::field(
            &t.deadline,
            "Delivery deadline",
            "YYYY-MM-DDThh:mm:ssZ",
            "research-deadline",
            |p| &mut p.research.deadline,
            false,
            h,
        ));
    }
    body = body
        .child(flock::field(
            &t.duration,
            "Time budget in minutes or seconds",
            "Time budget · profile limit by default",
            "research-duration",
            |p| &mut p.research.duration,
            false,
            h,
        ))
        .child(
            label(match t.mode {
                "by" => "Include the time zone. Queueing and synthesis count toward the deadline.",
                "for" => {
                    "Keep investigating while time and calls remain. Reserve time for synthesis."
                }
                _ => "Finish early if further investigation is unlikely to change the answer.",
            })
            .wrap(),
        );
    let resumed = t.resumed;
    let mut sources = controls::segmented_group("Research sources").flex_wrap();
    for (scope, key, title) in [
        (Scope::Supplied, "research-supplied", "Supplied"),
        (Scope::Web, "research-web", "Web"),
        (Scope::Local, "research-local", "Local"),
    ] {
        sources = sources.child(controls::segment(
            "research-scope",
            key,
            title,
            t.scope == scope,
            touch,
            move |s, _| s.workflows.as_mut().unwrap().native.research.scope = scope,
        ));
    }
    body = body
        .child(heading("Lead"))
        .child(
            controls::segmented_group("Lead continuity")
                .flex_wrap()
                .child(controls::segment(
                    "research-lead",
                    "research-fresh",
                    "Fresh each round",
                    !resumed,
                    touch,
                    |s, _| s.workflows.as_mut().unwrap().native.research.resumed = false,
                ))
                .child(controls::segment(
                    "research-lead",
                    "research-resumed",
                    "Resume session",
                    resumed,
                    touch,
                    |s, _| s.workflows.as_mut().unwrap().native.research.resumed = true,
                )),
        )
        .child(heading("Sources"))
        .child(sources);
    if t.scope == Scope::Local {
        let experiments = t.experiments;
        let hint = "Select up to 16 paths at HEAD. Leave both fields blank for experiments on supplied text.";
        body = body
            .child(flock::field(
                &t.repo,
                "Repository on task host",
                "Absolute Git root",
                "research-repo",
                |p| &mut p.research.repo,
                false,
                h,
            ))
            .child(flock::field(
                &t.paths,
                "Relative paths to share",
                "Files or directories, one per line",
                "research-paths",
                |p| &mut p.research.paths,
                true,
                h,
            ))
            .child(label(hint).key("research-path-hint").wrap())
            .child(controls::settings_switch_row(
                "research-experiments",
                "JavaScript experiments",
                experiments,
                h,
                move |s, _| {
                    s.workflows.as_mut().unwrap().native.research.experiments = !experiments
                },
            ));
    }
    body = body
        .child(disclosure(t.scope, resumed, t.experiments))
        .child(heading("Evidence · optional"))
        .child(flock::field(
            &t.context,
            "Research context",
            "Add context for workers",
            "research-context",
            |p| &mut p.research.context,
            true,
            h,
        ))
        .child(flock::field(
            &t.prior,
            "Prior research run ID",
            "Continue from a research run ID",
            "research-prior",
            |p| &mut p.research.prior,
            false,
            h,
        ))
        .children((!t.prior.text.trim().is_empty()).then(|| {
            flock::field(
                &t.follow_up,
                "Follow-up question",
                "What should change this time?",
                "research-follow-up",
                |p| &mut p.research.follow_up,
                true,
                h,
            )
        }))
        .child(heading("Execution profile"));
    let profiles = d.catalog["config"]["profiles"].as_object();
    let checkout = t.scope == Scope::Local && !t.repo.text.trim().is_empty();
    if profiles.is_some_and(|v| !v.is_empty()) {
        body = body.child(profile_choices(
            d,
            h,
            if checkout {
                catalog::Profiles::Checkout
            } else {
                catalog::Profiles::Research
            },
        ));
    } else {
        body = body.child(
            buttons().child(
                chrome_button(
                    "flock-profile-new",
                    "New profile",
                    false,
                    catalog::new_profile,
                )
                .h(h),
            ),
        );
    }
    let predefined = d.native.program.is_empty();
    let missing = if predefined && d.catalog["config"]["programs"]["research"].is_object() {
        Some("A saved program already uses this name. Rename it to enable Research.")
    } else if predefined && d.catalog["research"] != true {
        Some("Update this host to run Research Trails.")
    } else if d.profile.is_empty()
        && !d.catalog["config"]["default"].is_string()
        && !(checkout && d.checkout_default())
    {
        Some("Choose a profile.")
    } else {
        t.input().err()
    };
    if !matches!(d.origin, Origin::NewTrail)
        && let Some(hint) = missing
    {
        body = body.child(label(hint).key("research-hint").wrap());
    }
    catalog::Preview {
        button: primary_button("flow-preview", "Preview research", |s, tx| {
            let d = s.workflows.as_ref().unwrap();
            if let Ok(input) = d.native.research.input() {
                let q = request(input, &d.profile, &d.owner, &d.native.program);
                send(s, tx, q);
            }
        }),
        missing,
    }
    .place(body, d, h)
}

fn request(input: V, profile: &str, owner: &Option<String>, program: &str) -> V {
    json!({"action":"preview","program":if program.is_empty(){"research"}else{program},"target":"input","profile":profile,"owner":owner,"input":input})
}

fn notebook(d: &Dialog, h: f32) -> Option<El> {
    let notebook = &d.detail["notebook"];
    let root = notebook["root"].as_str()?;
    let count = notebook["priorRuns"].as_u64().unwrap_or_default();
    let noun = if count == 1 {
        "prior run"
    } else {
        "prior runs"
    };
    let open = d.notebook_open;
    let mut panel =
        col()
            .key("research-notebook")
            .w_full()
            .gap(4.)
            .child(controls::settings_disclosure(
                "research-history",
                &format!("Notebook · {count} {noun}"),
                open,
                h,
                move |s, _| {
                    s.workflows.as_mut().unwrap().notebook_open = !open;
                },
            ));
    if !open {
        return Some(panel);
    }
    panel = panel.child(
        label(format!("Notebook ID · {root}"))
            .wrap_anywhere()
            .selectable(true),
    );
    if notebook["updated"].is_number() {
        panel = panel.child(label(format!("Updated · {}", timestamp(&notebook["updated"]))).wrap());
    }
    if let Some(history) = notebook["history"]
        .as_array()
        .filter(|rows| !rows.is_empty())
    {
        panel = panel.child(heading(format!("Latest {} · untrusted notes", history.len())).wrap());
        for item in history.iter().rev() {
            panel = panel
                .child(divider())
                .child(
                    heading(format!(
                        "{} · {}",
                        timestamp(&item["at"]),
                        value(&item["state"])
                    ))
                    .wrap(),
                )
                .child(label(value(&item["run"])).wrap_anywhere().selectable(true));
            if let Some(commit) = item["commit"].as_str() {
                panel = panel.child(label(format!("Revision · {commit}")).wrap_anywhere());
            }
            if let Some(summary) = item["summary"].as_str().filter(|s| !s.is_empty()) {
                panel = panel.child(label(summary).wrap_anywhere().selectable(true));
            }
            for (key, title) in [
                ("changes", "Changed"),
                ("overturned", "Overturned"),
                ("objections", "Challenge"),
                ("gaps", "Gap"),
            ] {
                for note in item[key]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(V::as_str)
                {
                    panel = panel.child(label(format!("{title} · {note}")).wrap_anywhere());
                }
            }
        }
    } else if let Some(summary) = notebook["summary"].as_str().filter(|s| !s.is_empty()) {
        panel = panel
            .child(heading("Prior summary · untrusted"))
            .child(label(summary).wrap_anywhere().selectable(true));
    }
    Some(panel)
}

pub(super) fn settings(mut body: El, d: &Dialog, h: f32, preview: bool) -> El {
    let v = &d.detail;
    let q = &v["research"];
    let timing = match value(&q["mode"]) {
        "by" => format!("Deliver by {}", timestamp(&q["deadline"])),
        "for" => format!("Research for {}", duration(&q["seconds"])),
        _ => format!("Up to {}", duration(&q["seconds"])),
    };
    let resumed = q["lead"] == "resumed";
    let lead = if resumed {
        "Resume lead"
    } else {
        "Fresh lead each round"
    };
    let web = q["web"] == true;
    let source = if q["local"].is_object() {
        "Local sources"
    } else if web {
        "Web search on"
    } else {
        "Web search off"
    };
    body = body
        .child(heading(value(&q["objective"])).wrap_anywhere())
        .child(label(format!("{timing} · {lead} · {source}")).wrap_anywhere());
    if v["finished"].is_number() {
        body = body.child(label(format!("Finished · {}", timestamp(&v["finished"]))).wrap());
    }
    if let Some(panel) = notebook(d, h) {
        body = body.child(panel);
    }
    if let Some(id) = q["continue_from"].as_str() {
        body = body.child(label(format!("Prior evidence · {id}")).wrap_anywhere());
        if let Some(included) = v["priorResearch"]["included"].as_u64().or_else(|| {
            v["priorResearch"]["entries"]
                .as_array()
                .map(|a| a.len() as u64)
        }) {
            let omitted = v["priorResearch"]["omitted"].as_u64().unwrap_or_default();
            body = body.child(
                label(format!(
                    "{included} saved answers included · {omitted} omitted"
                ))
                .wrap(),
            );
        }
    }
    if let Some(question) = q["follow_up"].as_str() {
        body = body
            .child(heading("Follow-up"))
            .child(label(question).wrap_anywhere());
    }
    let local = &v["local"];
    if let Some(old) = v["previousCommit"].as_str() {
        body = body
            .child(heading("Previous revision"))
            .child(label(old).wrap_anywhere().selectable(true));
        if v["local"]["commit"] != old {
            body = body.child(label("The repository changed. Earlier findings are historical leads only. Check the new revision and file list.").wrap());
        }
    }
    if let Some(repo) = local["repo"].as_str() {
        body = body
            .child(heading(if preview {
                "Selected repository snapshot"
            } else {
                "Approved repository snapshot"
            }))
            .child(label(repo).wrap_anywhere())
            .child(
                label(value(&local["commit"]))
                    .wrap_anywhere()
                    .selectable(true),
            );
        if let Some(files) = local["files"].as_object() {
            body = body.child(label(format!(
                "{} {} {}",
                files.len(),
                if preview { "selected" } else { "approved" },
                if files.len() == 1 { "file" } else { "files" }
            )));
            if preview {
                for file in files.keys() {
                    body = body.child(label(file).wrap_anywhere().selectable(true));
                }
            }
        }
    }
    if preview {
        let scope = if q["local"].is_object() {
            Scope::Local
        } else if web {
            Scope::Web
        } else {
            Scope::Supplied
        };
        body = body.child(disclosure(
            scope,
            resumed,
            q["local"]["experiments"] == true,
        ));
        if let Some(context) = q["context"].as_str().filter(|v| !v.is_empty()) {
            body = body
                .child(heading("Context shared with workers"))
                .child(label(context).wrap_anywhere());
        }
    }
    body
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn switching_sources_drops_sensitive_scope_and_experiments() {
        let q = json!({"objective":"Compare", "mode":"up_to", "lead":"fresh",
            "local":{"repo":"/private","paths":["src/a","src/b"],"experiments":true},
            "web":false, "continue_from":"prior", "follow_up":"Verify"});
        let mut draft = Draft::new(&q);
        assert_eq!(draft.input().unwrap(), q);
        draft.scope = Scope::Web;
        draft.prior.clear();
        let input = draft.input().unwrap();
        assert_eq!(
            input,
            json!({"objective":"Compare","mode":"up_to","lead":"fresh","web":true})
        );
        draft.scope = Scope::Local;
        draft.paths.clear();
        assert!(draft.input().is_err());
        draft.repo.clear();
        assert_eq!(draft.input().unwrap()["local"], json!({"experiments":true}));
    }

    #[test]
    fn research_draft_roundtrips_time_and_scope() {
        let q = json!({"objective":"Choose a format", "mode":"by","deadline":2000000000,
            "seconds":90, "lead":"resumed","web":true, "context":"Read this", "continue_from":"prior"});
        let mut draft = Draft::new(&q);
        assert_eq!(draft.input().unwrap(), q);
        draft.mode = "up_to";
        draft.duration = TextEdit::new("12m");
        let input = draft.input().unwrap();
        assert!(input.get("deadline").is_none());
        assert_eq!(input["seconds"], 720);
        draft.duration = TextEdit::new("0s");
        assert!(draft.input().is_err());
    }
}
