//! Native controllers share the existing dialog and task-host selection.
//! A command always opens a draft. Only a visible confirmation can dispatch it.
use super::*;

pub(super) struct Panel {
    pub(super) enabled: bool,
    wave_goals: std::collections::BTreeMap<String, TextEdit>,
    requested: bool,
    help: bool,
    pub(super) repo: TextEdit,
    pub(super) parity: bool,
    pub(super) review: V,
    kind: &'static str,
    options: V,
    goal: TextEdit,
    story: TextEdit,
    base: TextEdit,
    verify: TextEdit,
    suite: TextEdit,
    install: TextEdit,
    focused: TextEdit,
    checks: TextEdit,
    formatter: TextEdit,
    acceptance: TextEdit,
    constraints: TextEdit,
    context: TextEdit,
    exclusions: TextEdit,
    epic: TextEdit,
    only: TextEdit,
    skip: TextEdit,
    answer: TextEdit,
    finding: TextEdit,
    selected: Option<String>,
    pub(super) data: V,
    previous: Vec<V>,
    more: bool,
    review_more: bool,
    details: bool,
    delivery: V,
}
fn current(s: &mut State) -> &mut Panel {
    &mut s.workflows.as_mut().unwrap().native
}
fn inspect_action(kind: &str) -> String {
    format!("{kind}_inspect")
}
impl Panel {
    pub(super) fn new() -> Self {
        let empty = || TextEdit::new("");
        Self {
            enabled: false,
            wave_goals: Default::default(),
            requested: false,
            help: false,
            repo: empty(),
            parity: false,
            review: json!({}),
            kind: "review",
            options: json!({}),
            goal: empty(),
            story: empty(),
            base: empty(),
            verify: empty(),
            suite: empty(),
            install: empty(),
            focused: empty(),
            checks: empty(),
            formatter: empty(),
            acceptance: empty(),
            constraints: empty(),
            context: empty(),
            exclusions: empty(),
            epic: empty(),
            only: empty(),
            skip: empty(),
            answer: empty(),
            finding: empty(),
            selected: None,
            data: V::Null,
            previous: vec![],
            more: false,
            review_more: false,
            details: false,
            delivery: V::Null,
        }
    }
    pub(super) fn take_epic_request(&mut self) -> Option<V> {
        std::mem::take(&mut self.requested).then(|| {
            json!({
                "action":"epic_inspect","epic":self.epic.text.trim(),"repo":self.options["repo"]
            })
        })
    }
    pub(super) fn active(&self) -> bool {
        self.data.is_object()
    }
    pub(super) fn form_key(&self) -> &'static str {
        if self.kind == "feature" {
            "wf-feature-form"
        } else {
            "wf-epic-form"
        }
    }
    pub(super) fn building(&self) -> bool {
        self.kind != "review"
    }
    pub(super) fn busy(&self) -> bool {
        busy(&self.data) && !self.approval()
    }
    pub(super) fn approval(&self) -> bool {
        let v = &self.data;
        v["receipt"].is_string()
            && v["existing"] != true
            && matches!(
                value(&v["operation"]),
                "feature_preview"
                    | "epic_preview"
                    | "epic_pr"
                    | "epic_integrate"
                    | "epic_refresh"
                    | "epic_cleanup"
                    | "review_preview_draft"
            )
    }
    pub(super) fn key(&self) -> &str {
        if self.approval() {
            "flock-approval"
        } else if self.data["flock"] == "review" {
            "flock-findings"
        } else {
            self.data["id"].as_str().unwrap_or("flock-view")
        }
    }
    pub(super) fn inspect(&self) -> V {
        json!({"action":inspect_action(value(&self.data["flock"])),"id":self.data["id"],"since":self.data["revision"]})
    }
    pub(super) fn back(&mut self) {
        self.data = self.previous.pop().unwrap_or(V::Null);
        self.reset();
    }
    fn reset(&mut self) {
        self.answer = TextEdit::new("");
        self.finding = TextEdit::new("");
        self.selected = None;
        self.delivery = V::Null;
        self.details = false;
    }
    pub(super) fn receive(&mut self, v: V) {
        if v["unchanged"] == true {
            return;
        }
        let reading = value(&v["operation"]).ends_with("_inspect") && self.data["id"] == v["id"];
        if !reading {
            if self.active()
                && (v["id"] != self.data["id"]
                    || matches!(
                        value(&v["operation"]),
                        "review_preview_draft"
                            | "epic_integrate"
                            | "epic_refresh"
                            | "epic_pr"
                            | "epic_cleanup"
                    ) && v["receipt"].is_string())
            {
                if self.previous.len() == 4 {
                    self.previous.remove(0);
                }
                self.previous.push(self.data.take());
            } else if self.approval() && self.previous.last().is_some_and(|p| p["id"] == v["id"]) {
                self.previous.pop();
            }
            self.reset();
        }
        if v["stage"] == "wave" && (!reading || self.data["revision"] != v["revision"]) {
            self.wave_goals.clear();
            for key in v["wave"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(V::as_str)
            {
                if let Some(goal) = v["stories"][key]["brief"]["goal"].as_str() {
                    self.wave_goals.insert(key.to_owned(), TextEdit::new(goal));
                }
            }
        }
        if v["flock"] == "feature" && v["id"].is_string() && v["id"] == self.options["review_only"]
        {
            self.options["review_only"] = V::Null;
            let mut instructions = vec![self.goal.text.trim().to_string()];
            instructions.extend(self.constraints.text.lines().map(str::to_string));
            self.answer = TextEdit::new(
                &instructions
                    .into_iter()
                    .filter(|s| !s.is_empty())
                    .collect::<Vec<_>>()
                    .join("\n"),
            );
        }
        self.data = v;
    }
    pub(super) fn requested_operation(&mut self) -> Option<V> {
        if self.data["operation"] != "epic_inspect"
            || self.data["epic"] != self.options["epic"]
            || self.data["ownerExpired"] == true
        {
            return None;
        }
        for key in ["integrate", "refresh", "finish", "done"] {
            if self.options[key].is_null() {
                continue;
            }
            let option = self.options[key].take();
            if key == "finish" || key == "done" {
                self.delivery[key] = option;
                return None;
            }
            return Some(
                json!({"action":format!("epic_{key}"),"id":self.data["id"],"revision":self.data["revision"]}),
            );
        }
        None
    }
}
fn lines(v: &V) -> String {
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(V::as_str)
        .collect::<Vec<_>>()
        .join("\n")
}
pub(crate) fn launch(s: &mut State, tx: &mut Tx, id: &str, cwd: &str, q: V) {
    if q["workspace"] == true {
        return crate::trails_ui::open(s, tx, collie::server_id::server_of(id), None);
    }
    open_task(s, tx, id);
    let d = s.workflows.as_mut().unwrap();
    let p = &mut d.native;
    p.help = q["help"] == true;
    d.profile = value(&q["profile"]).to_owned();
    p.repo = TextEdit::new(q["repo"].as_str().unwrap_or(cwd));
    match value(&q["kind"]) {
        "review" => {
            p.repo = TextEdit::new(cwd);
            d.mode = Target::Pull;
            d.program = value(&q["program"]).to_owned();
            if q["target"].is_string() && q["target"] != "" {
                d.repo = TextEdit::new(value(&q["target"]))
            }
            d.focus = TextEdit::new(value(&q["focus"]));
            d.delta = q["delta"] == true;
            p.parity = true;
            p.review = q["review"].clone();
            p.review_more = p
                .review
                .as_object()
                .is_some_and(|m| m.keys().any(|k| k != "urgency"));
        }
        "feature" | "epic" => {
            p.kind = if q["kind"] == "feature" {
                "feature"
            } else {
                "epic"
            };
            p.populate(&q);
            if let Some(id) = q["review_only"].as_str() {
                d.open_id = Some(id.to_owned())
            }
            p.requested = p.kind == "epic"
                && ["finish", "refresh", "integrate", "done"]
                    .iter()
                    .any(|key| !q[*key].is_null());
            p.options = q;
        }
        _ => {}
    }
}
pub(super) fn chooser(mut body: El, d: &Dialog, h: f32, touch: bool) -> El {
    let mut bar = controls::segmented_group("Trail activity");
    for (kind, title) in [
        ("review", "Review"),
        ("feature", "Feature"),
        ("epic", "Epic"),
    ] {
        bar = bar.child(controls::segment(
            "flock-mode",
            &format!("flock-{kind}"),
            title,
            d.native.kind == kind,
            touch,
            move |s, _| {
                let d = s.workflows.as_mut().unwrap();
                d.native.kind = kind;
                d.error = None;
            },
        ));
    }
    body = body.child(buttons().child(bar).h(h).key("flock-chooser"));
    if d.native.help {
        let (example, guidance) = match d.native.kind {
            "feature" => (
                r#"/trail-feature "Keep tabs" --gated"#,
                "Use --story DEV-42 for Jira. Check the base, files and test commands. With --gated you approve the plan before building. Jira updates require --jira.",
            ),
            "epic" => (
                "/trail-epic DEV-10 --dry-run",
                "Inspect dependencies and open slots first. Use --only or --skip to narrow the wave. Turn off Dry run to preview a launch. Integration and refresh require separate approval.",
            ),
            _ => (
                "/trail-review acme/ui#7 --depth quick",
                "Full is the default. A bare number uses the task checkout. Use --focus for specific concerns. Creating a pending GitHub review requires a separate confirmation.",
            ),
        };
        body = body.child(col().key("flock-guide").gap(8.).w_full()
            .child(buttons().child(heading("Try in Collie Chat").grow(1.))
                .child(controls::icon_button("flock-copy-example","Copy example",ActionIcon::Copy,touch,move|_,tx|crate::command_ui::navigation::copy_and_announce(tx,example,"Command copied")))
                .child(controls::icon_button("flock-hide-help","Hide command help",ActionIcon::Close,touch,|s,_|current(s).help=false)))
            .child(code(example))
            .child(label(guidance).wrap())
            .child(label("Set up models and effort in Library. Add --profile Work to use a saved profile. Check the provider and call limits before starting.").wrap())
            .child(divider()));
    }
    body
}
fn field(
    p: &Panel,
    title: &'static str,
    key: &'static str,
    get: fn(&Panel) -> &TextEdit,
    set: fn(&mut Panel) -> &mut TextEdit,
    multi: bool,
) -> El {
    let edit = get(p);
    let input = if multi {
        text_input(edit, crate::ui::mono())
            .w_full()
            .padding(8.)
            .fill(color(theme::FIELD))
            .color(color(theme::TEXT))
    } else {
        form_field(edit).h(36.)
    };
    let input = input
        .key(key)
        .label(title)
        .placeholder(title, color(theme::MUTED))
        .on_edit(move |s: &mut State| set(current(s)));
    if multi {
        auto_grow(input, 2, 8).key(format!("{key}-container"))
    } else {
        input
    }
}
macro_rules! field {
    ($p:expr,$title:literal,$name:ident,$multi:literal) => {
        field(
            $p,
            $title,
            concat!("flock-field-", stringify!($name)),
            |p| &p.$name,
            |p| &mut p.$name,
            $multi,
        )
    };
}
fn toggle(p: &Panel, key: &'static str, title: &'static str, h: f32) -> El {
    let on = p.options[key] == true;
    controls::setting_switch(&format!("flock-{key}"), title, on, move |s, _| {
        current(s).options[key] = json!(!on)
    })
    .h(h)
}
pub(super) fn form(mut body: El, d: &Dialog, h: f32) -> El {
    let p = &d.native;
    let feature = p.kind == "feature";
    if feature {
        body = body
            .child(heading("Feature brief"))
            .child(field!(
                p,
                "Describe the change or select a story",
                goal,
                true
            ))
            .child(field!(p, "Jira story · optional", story, false));
    } else {
        body = body
            .child(heading("Jira epic"))
            .child(field!(p, "Epic key", epic, false));
    }
    body = body.child(field!(p, "Repository on task host", repo, false));
    if feature {
        body = body.child(
            buttons()
                .child(toggle(p, "gated", "Approve plan first", h))
                .child(toggle(p, "grill", "Interview", h))
                .children(
                    (!p.story.text.trim().is_empty()).then(|| toggle(p, "jira", "Update Jira", h)),
                ),
        );
    } else {
        body = body.child(
            buttons()
                .child(toggle(p, "dry_run", "Dry run", h))
                .child(toggle(p, "stack", "Stack branches", h))
                .child(toggle(p, "unattended", "Unattended", h))
                .child(toggle(p, "jira_updates", "Update Jira", h)),
        );
        if p.more || !p.only.text.is_empty() || !p.skip.text.is_empty() {
            body = body
                .child(field!(
                    p,
                    "Only these stories · comma-separated",
                    only,
                    false
                ))
                .child(field!(
                    p,
                    "Skip these stories · comma-separated",
                    skip,
                    false
                ));
        }
        let n = p.options["concurrency"].as_i64().unwrap_or(2);
        body = body.child(
            buttons()
                .child(label("Concurrent stories"))
                .child(
                    chrome_button("flock-fewer", "−", false, move |s, _| {
                        current(s).options["concurrency"] = json!(n - 1)
                    })
                    .h(h)
                    .disabled(n <= 1),
                )
                .child(heading(n.to_string()))
                .child(
                    chrome_button("flock-more", "+", false, move |s, _| {
                        current(s).options["concurrency"] = json!(n + 1)
                    })
                    .h(h)
                    .disabled(n >= 6),
                ),
        );
    }
    body = body.child(
        buttons().child(
            chrome_button("flock-extra", "Checks and constraints", p.more, |s, _| {
                let p = current(s);
                p.more = !p.more
            })
            .h(h),
        ),
    );
    if p.more {
        let mut checks = col().w_full().gap(8.).key("flock-checks");
        if feature {
            checks = checks
                .child(heading("Base revision"))
                .child(field!(p, "Defaults to HEAD", base, false))
                .child(heading("Acceptance criteria"))
                .child(field!(
                    p,
                    "One observable result per line",
                    acceptance,
                    true
                ))
                .child(heading("Exclusions"))
                .child(field!(
                    p,
                    "One item to leave out per line",
                    exclusions,
                    true
                ))
                .child(heading("Context files shared with workers"))
                .child(field!(
                    p,
                    "Paths from repository root · one per line",
                    context,
                    true
                ));
        }
        checks = checks
            .child(heading("Constraints"))
            .child(field!(p,"One requirement per line",constraints,true))
            .child(divider())
            .child(heading("Install commands"))
            .child(field!(p,"One command per line",install,true))
            .child(heading("Full test suite"))
            .child(field!(p,"Auto-detect when blank",suite,false))
            .child(heading("Focused tests"))
            .child(field!(p,"Command using {files}",focused,false))
            .child(heading("Formatting"))
            .child(field!(p,"Command using {files}",formatter,false))
            .child(heading("Static checks"))
            .child(field!(p,"One command per line",checks,true))
            .child(heading("Verification commands"))
            .child(field!(p,"One command per line",verify,true))
            .child(label("Verification commands replace automatic suite detection. Enter a full suite above to keep both.").wrap())
            .child(label("Only include commands you trust to run on this host. Check the proposed gate before starting.").wrap());
        body = body.child(checks);
    }
    body = body
        .child(heading("Execution profile"))
        .child(profile_choices(d, h, false));
    let dry = !feature && p.options["dry_run"] == true;
    if !dry
        && d.catalog["config"]["profiles"]
            .as_object()
            .is_none_or(|m| m.is_empty())
    {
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
        )
    }
    let ready = !p.repo.text.trim().is_empty()
        && if feature {
            !p.goal.text.trim().is_empty() || !p.story.text.trim().is_empty()
        } else {
            !p.epic.text.trim().is_empty()
        };
    body = body.child(
        buttons()
            .child(
                primary_button(
                    "flock-preview",
                    if feature {
                        "Preview feature"
                    } else if dry {
                        "Inspect wave"
                    } else {
                        "Preview epic"
                    },
                    preview,
                )
                .disabled(!ready || d.pending.is_some())
                .h(h),
            )
            .children(
                d.pending
                    .is_some()
                    .then(|| controls::activity_ring(14., color(theme::ACCENT), None)),
            ),
    );
    recent(body, d, h)
}
fn preview(s: &mut State, tx: &mut Tx) {
    let d = s.workflows.as_ref().unwrap();
    let p = &d.native;
    let mut q = json!({});
    let fields: &[&str] = if p.kind == "feature" {
        &[
            "grill",
            "gated",
            "jira",
            "max_retries",
            "max_fix_rounds",
            "codex",
            "gate",
        ]
    } else {
        &[
            "stack",
            "unattended",
            "dry_run",
            "jira_updates",
            "concurrency",
            "codex",
            "codex_effort",
            "stories",
            "gate",
        ]
    };
    for &key in fields {
        if !p.options[key].is_null() {
            q[key] = p.options[key].clone();
        }
    }
    q["action"] = json!(format!("{}_preview", p.kind));
    q["repo"] = json!(p.repo.text.trim());
    if !d.profile.is_empty() {
        q["profile"] = json!(d.profile);
    }
    for (key, edit) in [
        ("suiteCmd", &p.suite),
        ("focusedTestCmd", &p.focused),
        ("normalizeCmds", &p.formatter),
    ] {
        if !edit.text.trim().is_empty() {
            q["gate"][key] = json!(edit.text.trim());
        }
    }
    for (key, edit) in [("install", &p.install), ("staticCmds", &p.checks)] {
        if !edit.text.trim().is_empty() {
            q["gate"][key] = json!(
                edit.text
                    .lines()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .collect::<Vec<_>>()
            );
        }
    }
    q["owner"] = json!(d.owner);
    for (key, edit) in [
        ("verify", &p.verify),
        ("constraints", &p.constraints),
        ("acceptance", &p.acceptance),
        ("context", &p.context),
        ("exclusions", &p.exclusions),
    ] {
        if edit.text.trim().is_empty()
            || matches!(key, "acceptance" | "context" | "exclusions") && p.kind != "feature"
        {
            continue;
        }
        q[key] = json!(
            edit.text
                .lines()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
        );
    }
    if p.kind == "feature" {
        q["goal"] = json!(p.goal.text.trim());
        q["story"] = json!(p.story.text.trim());
        q["base"] = json!(p.base.text.trim());
    } else {
        q["epic"] = json!(p.epic.text.trim().to_ascii_uppercase());
        for (key, edit) in [("only", &p.only), ("skip", &p.skip)] {
            if !edit.text.trim().is_empty() {
                q[key] = json!(
                    edit.text
                        .split(',')
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_ascii_uppercase)
                        .collect::<Vec<_>>()
                );
            }
        }
    }
    send(s, tx, q)
}
pub(super) fn recent(mut body: El, d: &Dialog, h: f32) -> El {
    for (kind, name, title) in [
        ("feature", "features", "Features"),
        ("epic", "epics", "Epics"),
    ] {
        if d.native.building() && d.native.kind != kind {
            continue;
        }
        let list = d.catalog[name]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default();
        if list.is_empty() {
            continue;
        }
        body = body.child(divider()).child(heading(title));
        for row in list.iter().take(if d.native.building() { 30 } else { 2 }) {
            let id = value(&row["id"]).to_owned();
            let what = row["epic"]
                .as_str()
                .or_else(|| row["story"].as_str())
                .unwrap_or_else(|| value(&row["goal"]));
            let caption = format!("{what} · {}", value(&row["state"]));
            body = body.child(
                chrome_button(&format!("flock-run-{id}"), &caption, false, move |s, tx| {
                    send(s, tx, json!({"action":inspect_action(kind),"id":id}))
                })
                .h(h)
                .help(&caption),
            );
        }
    }
    body
}
pub(super) fn review_options(mut body: El, d: &Dialog, h: f32) -> El {
    let p = &d.native;
    body = body.child(
        buttons().child(
            controls::setting_switch(
                "flock-report-options",
                "Checked overview and draft controls",
                p.parity,
                |s, _| {
                    let p = current(s);
                    p.parity = !p.parity
                },
            )
            .h(h),
        ),
    );
    if p.parity {
        let mut bar = buttons().child(label("Urgency"));
        for key in ["standard", "fast", "hotfix"] {
            bar = bar.child(
                chrome_button(
                    &format!("flock-{key}"),
                    key,
                    p.review["urgency"].as_str().unwrap_or("standard") == key,
                    move |s, _| current(s).review["urgency"] = json!(key),
                )
                .h(h),
            )
        }
        body=body.child(bar).child(label(if p.review["urgency"]=="hotfix"{
            "Hotfix skips the overview. GitHub creation still requires confirmation."
        }else{"Urgency filters the draft. All findings stay in the report. GitHub requires separate confirmation."}).wrap())
            .child(buttons().child(chrome_button("flock-review-more","Scope and draft options",p.review_more,|s,_|{
                let p=current(s); p.review_more=!p.review_more;
            }).h(h)));
        if p.review_more {
            let mut advanced = col().w_full().gap(8.).key("flock-review-advanced");
            let replay = p.review["at_base"].is_string() || p.review["at_head"].is_string();
            if replay {
                advanced = advanced.child(heading("Historical replay · local only"));
            }
            let mut bar = buttons();
            for (key, title, negative) in [
                ("prepare_draft", "Prepare local draft", false),
                ("allow_closed", "Include closed PRs", false),
                ("no_audit", "Independent audit", true),
                ("no_ledger", "Behavior ledger", true),
                ("no_page_check", "Check overview", true),
            ] {
                let check = matches!(key, "no_ledger" | "no_page_check");
                let disabled = check
                    && (p.review["page"] == "legacy" || p.review["urgency"] == "hotfix")
                    || matches!(key, "no_audit" | "no_page_check") && p.review["no_codex"] == true
                    || replay && key == "prepare_draft";
                let on = !disabled && ((p.review[key] == true) != negative);
                bar = bar.child(
                    controls::setting_switch(
                        &format!("flock-option-{key}"),
                        title,
                        on,
                        move |s, _| {
                            current(s).review[key] = json!(on == negative);
                        },
                    )
                    .disabled(disabled)
                    .h(h),
                );
            }
            advanced = advanced.child(bar);
            let n = p.review["max_comments"].as_i64().unwrap_or(20);
            advanced = advanced.child(
                buttons()
                    .child(label("Comment limit"))
                    .child(
                        chrome_button("flock-less-comments", "−", false, move |s, _| {
                            current(s).review["max_comments"] = json!(n - 1)
                        })
                        .h(h)
                        .disabled(n <= 1),
                    )
                    .child(heading(n.to_string()))
                    .child(
                        chrome_button("flock-more-comments", "+", false, move |s, _| {
                            current(s).review["max_comments"] = json!(n + 1)
                        })
                        .h(h)
                        .disabled(n >= 100),
                    ),
            );
            if d.program == "full" {
                let lenses = [
                    "security",
                    "correctness",
                    "design",
                    "tests",
                    "observability",
                ];
                let active = p.review["lenses"]
                    .as_array()
                    .cloned()
                    .unwrap_or_else(|| lenses.iter().map(|k| json!(k)).collect());
                let mut choices = buttons();
                for name in lenses {
                    let selected = active.iter().any(|v| v == name);
                    let mut next = active.clone();
                    if selected {
                        next.retain(|v| v != name);
                    } else {
                        next.push(json!(name));
                    }
                    choices = choices.child(
                        controls::setting_switch(
                            &format!("flock-lens-{name}"),
                            name,
                            selected,
                            move |s, _| {
                                current(s).review["lenses"] = json!(next);
                            },
                        )
                        .h(h)
                        .disabled(selected && active.len() == 1),
                    );
                }
                advanced = advanced.child(heading("Review lenses")).child(choices);
            }
            body = body.child(advanced);
        }
    }
    body
}

mod findings;
mod run;
mod summary;
pub(super) use run::{detail, footer};

impl Panel {
    fn populate(&mut self, q: &V) {
        self.base = TextEdit::new(value(&q["base"]));
        self.goal = TextEdit::new(value(&q["goal"]));
        self.story = TextEdit::new(value(&q["story"]));
        self.epic = TextEdit::new(value(&q["epic"]));
        self.only = TextEdit::new(&lines(&q["only"]).replace('\n', ", "));
        self.skip = TextEdit::new(&lines(&q["skip"]).replace('\n', ", "));
        self.verify = TextEdit::new(&lines(&q["verify"]));
        self.acceptance = TextEdit::new(&lines(&q["acceptance"]));
        self.constraints = TextEdit::new(&lines(&q["constraints"]));
        self.context = TextEdit::new(&lines(&q["context"]));
        self.exclusions = TextEdit::new(&lines(&q["exclusions"]));
        self.more = !self.context.text.is_empty()
            || !self.exclusions.text.is_empty()
            || !self.base.text.is_empty()
            || !self.acceptance.text.is_empty()
            || !self.constraints.text.is_empty()
            || !self.verify.text.is_empty();
    }
    #[cfg(feature = "desktop")]
    pub(super) fn fixture(&mut self, q: V) {
        self.repo = TextEdit::new(value(&q["repo"]));
        self.populate(&q);
        self.options = q;
    }
    #[cfg(feature = "desktop")]
    pub(super) fn clear_context(&mut self) {
        self.context.clear();
    }
}
