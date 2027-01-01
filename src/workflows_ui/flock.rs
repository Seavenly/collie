//! Native controllers share the existing dialog and task-host selection.
//! A command always opens a draft. Only a visible confirmation can dispatch it.
use super::*;

pub(super) struct Panel {
    pub(super) enabled: bool,
    wave_goals: std::collections::BTreeMap<String, TextEdit>,
    requested: bool,
    confirmation: Option<decision::Confirmation>,
    help: bool,
    pub(super) repo: TextEdit,
    pub(super) parity: bool,
    pub(super) review: V,
    pub(super) kind: &'static str,
    pub(super) program: String,
    pub(super) research: research::Draft,
    feature_settings: BuildSettings,
    epic_settings: BuildSettings,
    goal: TextEdit,
    story: TextEdit,
    base: TextEdit,
    acceptance: TextEdit,
    context: TextEdit,
    exclusions: TextEdit,
    epic: TextEdit,
    only: TextEdit,
    skip: TextEdit,
    answer: TextEdit,
    finding: Option<findings::Editor>,
    pub(super) data: V,
    previous: Vec<V>,
    story_filters: bool,
    review_more: bool,
    review_context: bool,
    description_open: bool,
    details: bool,
    delivery: V,
}
// Switching activity preserves each set of commands without applying them
// to a different preview. The repository and visible routing remain shared.
struct BuildSettings {
    options: V,
    more: bool,
    verify: TextEdit,
    suite: TextEdit,
    install: TextEdit,
    focused: TextEdit,
    checks: TextEdit,
    formatter: TextEdit,
    constraints: TextEdit,
}

impl BuildSettings {
    fn new() -> Self {
        Self {
            options: json!({}),
            more: false,
            verify: TextEdit::new(""),
            suite: TextEdit::new(""),
            install: TextEdit::new(""),
            focused: TextEdit::new(""),
            checks: TextEdit::new(""),
            formatter: TextEdit::new(""),
            constraints: TextEdit::new(""),
        }
    }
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
            confirmation: None,
            help: false,
            repo: empty(),
            parity: false,
            review: json!({}),
            kind: "review",
            program: String::new(),
            research: research::Draft::new(&V::Null),
            feature_settings: BuildSettings::new(),
            epic_settings: BuildSettings::new(),
            goal: empty(),
            story: empty(),
            base: empty(),
            acceptance: empty(),
            context: empty(),
            exclusions: empty(),
            epic: empty(),
            only: empty(),
            skip: empty(),
            answer: empty(),
            finding: None,
            data: V::Null,
            previous: vec![],
            story_filters: false,
            review_more: false,
            review_context: false,
            description_open: false,
            details: false,
            delivery: V::Null,
        }
    }
    fn settings(&self) -> &BuildSettings {
        if self.kind == "epic" {
            &self.epic_settings
        } else {
            &self.feature_settings
        }
    }

    fn settings_mut(&mut self) -> &mut BuildSettings {
        if self.kind == "epic" {
            &mut self.epic_settings
        } else {
            &mut self.feature_settings
        }
    }

    fn configured(&self) -> bool {
        let fields = self.settings();
        let present = |edit: &TextEdit| !edit.text.trim().is_empty();
        [
            &fields.constraints,
            &fields.verify,
            &fields.install,
            &fields.suite,
            &fields.checks,
            &fields.formatter,
            &fields.focused,
        ]
        .into_iter()
        .any(present)
            || fields.options["gate"].is_object()
            || self.kind == "feature"
                && [
                    &self.context,
                    &self.exclusions,
                    &self.base,
                    &self.acceptance,
                ]
                .into_iter()
                .any(present)
    }

    pub(super) fn take_epic_request(&mut self) -> Option<V> {
        std::mem::take(&mut self.requested).then(|| {
            json!({
                "action":"epic_inspect","epic":self.epic.text.trim(),"repo":self.epic_settings.options["repo"]
            })
        })
    }
    pub(super) fn active(&self) -> bool {
        self.data.is_object()
    }
    pub(super) fn form_key(&self) -> &'static str {
        if self.kind == "research" {
            "wf-research-form"
        } else if self.kind == "feature" {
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
                    | "epic_amend"
                    | "epic_cleanup"
                    | "review_preview_draft"
            )
    }
    pub(super) fn previewing_review(&self) -> bool {
        self.approval() && self.data["operation"] == "review_preview_draft"
    }
    pub(super) fn editing_finding(&self) -> bool {
        self.finding.is_some()
    }
    pub(super) fn leave_finding(&mut self, report: Option<&V>, tx: &mut Tx) -> bool {
        if let Some(editor) = self.finding.take() {
            editor.restore(report.unwrap_or(&self.data), tx);
            return true;
        }
        false
    }
    pub(super) fn key(&self) -> &str {
        if self.approval() {
            "flock-approval"
        } else if self.editing_finding() {
            "flock-finding-editor"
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
        self.confirmation = None;
        self.answer = TextEdit::new("");
        self.finding = None;
        self.delivery = V::Null;
        self.details = false;
        self.description_open = false;
    }
    pub(super) fn receive(&mut self, v: V) {
        if v["unchanged"] == true {
            return;
        }
        // Approving an allowance changes only limits. Keep the operator's
        // unsubmitted goals, selection and grouping for this exact wave.
        if v["operation"] == "epic_allowance"
            && v["id"] == self.data["id"]
            && v["stage"] == "wave"
            && v["wave"] == self.data["wave"]
            && v["revision"]
                .as_u64()
                .is_some_and(|n| self.data["revision"].as_u64() == n.checked_sub(1))
        {
            self.confirmation = None;
            self.data = v;
            return;
        }
        let reading = value(&v["operation"]).ends_with("_inspect") && self.data["id"] == v["id"];
        if reading
            && matches!(&self.confirmation, Some(decision::Confirmation::Allowance(approved)) if *approved!=v["waveBudget"]["grant"])
        {
            self.confirmation = None;
        }
        if !reading {
            if self.active()
                && (v["id"] != self.data["id"]
                    || matches!(
                        value(&v["operation"]),
                        "review_preview_draft"
                            | "epic_integrate"
                            | "epic_refresh"
                            | "epic_pr"
                            | "epic_amend"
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
        // The owner can expire independently of the stored run revision.
        let changed = self.data["revision"] != v["revision"]
            || (self.data["ownerExpired"] == true) != (v["ownerExpired"] == true);
        if reading && changed {
            self.confirmation = None;
            if v["flock"] == "feature" {
                self.answer = TextEdit::new("");
            } else if v["flock"] == "epic" {
                self.delivery = V::Null;
            }
        }
        if v["stage"] == "wave" && (!reading || changed) {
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
        if v["flock"] == "feature"
            && v["id"].is_string()
            && v["id"] == self.feature_settings.options["review_only"]
        {
            self.feature_settings.options["review_only"] = V::Null;
            let mut instructions = vec![self.goal.text.trim().to_string()];
            instructions.extend(
                self.feature_settings
                    .constraints
                    .text
                    .lines()
                    .map(str::to_string),
            );
            self.answer = TextEdit::new(
                instructions
                    .into_iter()
                    .filter(|s| !s.is_empty())
                    .collect::<Vec<_>>()
                    .join("\n"),
            );
        }
        self.data = v;
    }
    pub(super) fn discard_confirmation(&mut self) -> bool {
        self.confirmation.take().is_some()
    }

    pub(super) fn completion_title(&self) -> Option<&'static str> {
        match self.confirmation {
            Some(decision::Confirmation::Allowance(_)) => Some("Call limits"),
            Some(decision::Confirmation::Finish) => Some("Finish epic"),
            Some(decision::Confirmation::Done(_)) => Some("Mark done"),
            _ => None,
        }
    }

    fn request_done(&mut self, story: &str, tx: &mut Tx) {
        if decision::can_complete(&self.data, &self.data["stories"][story]) {
            self.confirmation = Some(decision::Confirmation::Done(story.to_owned()));
            tx.scroll_to_instant("flow-scroll", 0., 0.);
            tx.focus_when_shown("flock-done-keep", tx.by_keys());
        } else {
            self.delivery["done"] = json!(story);
        }
    }

    fn request_finish(&mut self, tx: &mut Tx) {
        if decision::finish_blocker(&self.data).is_some() {
            self.delivery["finish"] = json!(true);
        } else {
            self.confirmation = Some(decision::Confirmation::Finish);
            tx.scroll_to_instant("flow-scroll", 0., 0.);
            tx.focus_when_shown("flock-finish-keep", tx.by_keys());
        }
    }

    pub(super) fn requested_operation(&mut self, tx: &mut Tx) -> Option<V> {
        if self.data["operation"] != "epic_inspect"
            || self.data["epic"] != self.epic_settings.options["epic"]
            || self.data["ownerExpired"] == true
        {
            return None;
        }
        for key in ["integrate", "refresh", "finish", "done"] {
            if self.epic_settings.options[key].is_null() {
                continue;
            }
            let option = self.epic_settings.options[key].take();
            if key == "finish" {
                self.request_finish(tx);
                return None;
            }
            if key == "done" {
                self.request_done(value(&option), tx);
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
    d.review_checkout = cwd.to_owned();
    d.profile = value(&q["profile"]).to_owned();
    p.repo = TextEdit::new(q["repo"].as_str().unwrap_or(cwd));
    match value(&q["kind"]) {
        "research" => {
            p.kind = "research";
            p.research = research::Draft::new(&q);
        }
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
            p.settings_mut().options = q;
        }
        _ => {}
    }
}
/// Seed only an editable brief. No command, gate, checkout or model settings
/// come from worker text. Feature preview and approval stay independent.
pub(super) fn research_feature(s: &mut State, tx: &mut Tx) {
    let Some(d) = s.workflows.as_mut().filter(|d| d.pending.is_none()) else {
        return;
    };
    let v = &d.detail;
    if !v["research"].is_object() || !v["report"].is_object() || busy(v) {
        return;
    }
    let text = research::feature_goal(v);
    let mut panel = Panel::new();
    panel.enabled = d.native.enabled;
    panel.parity = d.native.parity;
    panel.kind = "feature";
    panel.goal = TextEdit::new(text);
    panel.repo = TextEdit::new(value(&v["local"]["repo"]));
    // Local handoffs default to the host-pinned revision even if HEAD moved.
    panel.base = TextEdit::new(value(&v["local"]["commit"]));
    panel.feature_settings.more = !panel.base.text.is_empty();
    panel.feature_settings.options = json!({"gated":true, "researchSource":v["id"]});
    d.native = panel;
    d.owner = v["owner"].as_str().map(str::to_owned);
    d.profile = value(&v["profile"]).to_string();
    d.page = Page::Run;
    d.origin = Origin::NewTrail;
    d.detail = V::Null;
    d.history = V::Null;
    d.preview_origin = None;
    d.comparison_origin = None;
    d.error = None;
    tx.scroll_to_instant("flow-scroll", 0., 0.);
    tx.focus_when_shown("flock-field-goal", tx.by_keys());
}

pub(super) fn chooser(mut body: El, d: &Dialog, touch: bool) -> El {
    let mut bar = controls::segmented_group("Trail activity").flex_wrap();
    for (kind, title) in [
        ("review", "Review"),
        ("feature", "Feature"),
        ("epic", "Epic"),
        ("research", "Research"),
    ] {
        if kind == "research" && d.catalog["research"] != true && d.native.kind != kind {
            continue;
        }
        bar = bar.child(controls::segment(
            "flock-mode",
            &format!("flock-{kind}"),
            title,
            d.native.kind == kind,
            touch,
            move |s, _| {
                let d = s.workflows.as_mut().unwrap();
                if d.native.kind != kind {
                    d.native.program.clear();
                }
                d.native.kind = kind;
                d.error = None;
            },
        ));
    }
    body = body.child(bar.key("flock-chooser"));
    if d.native.help {
        let (example, guidance) = match d.native.kind {
            "research" => (
                "/trail-research Compare offline map formats --seconds 1200 --web",
                "Use --mode for to keep investigating, up_to to finish early, or by with --deadline in Unix seconds. Use --lead resumed to retain one lead session.",
            ),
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
pub(super) fn field(
    edit: &TextEdit,
    title: &'static str,
    hint: &'static str,
    key: &'static str,
    set: fn(&mut Panel) -> &mut TextEdit,
    multi: bool,
    height: f32,
) -> El {
    let input = if multi {
        text_input(edit, crate::ui::mono())
            .min_h(44.)
            .w_full()
            .padding(8.)
            .fill(color(theme::FIELD))
            .color(color(theme::TEXT))
    } else {
        form_field(edit).h(height.max(36.))
    };
    let input = input
        .key(key)
        .label(title)
        .placeholder(hint, color(theme::MUTED))
        .on_edit(move |s: &mut State| set(current(s)));
    if multi {
        auto_grow(input, 2, 8).key(format!("{key}-container"))
    } else {
        input
    }
}

macro_rules! field {
    ($p:expr, $h:expr, $title:literal, $name:ident, $multi:literal) => {
        field(
            &$p.$name,
            $title,
            $title,
            concat!("flock-field-", stringify!($name)),
            |p| &mut p.$name,
            $multi,
            $h,
        )
    };
    ($p:expr, $h:expr, settings.$name:ident, $title:literal, $hint:literal, $multi:literal) => {
        col().w_full().gap(4.).child(heading($title)).child(field(
            &$p.settings().$name,
            $title,
            $hint,
            concat!("flock-field-", stringify!($name)),
            |p| &mut p.settings_mut().$name,
            $multi,
            $h,
        ))
    };
    ($p:expr, $h:expr, $name:ident, $title:literal, $hint:literal, $multi:literal) => {
        col().w_full().gap(4.).child(heading($title)).child(field(
            &$p.$name,
            $title,
            $hint,
            concat!("flock-field-", stringify!($name)),
            |p| &mut p.$name,
            $multi,
            $h,
        ))
    };
}

// Wrap the whole stepper as a unit so the two actions always flank the value.
fn stepper(
    title: &'static str,
    keys: [&'static str; 2],
    n: i64,
    max: i64,
    h: f32,
    set: fn(&mut Panel, i64),
) -> El {
    let adjust = |index: usize, symbol: &str, action: &str, next: i64| {
        chrome_button(keys[index], symbol, false, move |s, _| {
            set(current(s), next)
        })
        .label(format!("{action} {title}, currently {n}"))
        .size(h, h)
        .disable_action_if(!(1..=max).contains(&next))
    };
    buttons().child(label(title).wrap()).child(
        row()
            .items_center()
            .gap(5.)
            .radius(6.)
            .fill(color(theme::FIELD))
            .child(adjust(0, "−", "Decrease", n - 1))
            .child(heading(n.to_string()).min_w(18.))
            .child(adjust(1, "+", "Increase", n + 1)),
    )
}
fn toggle(p: &Panel, key: &'static str, title: &'static str, h: f32) -> El {
    let on = p.settings().options[key] == true;
    controls::setting_switch(&format!("flock-{key}"), title, on, move |s, _| {
        current(s).settings_mut().options[key] = json!(!on)
    })
    .h(h)
}
pub(super) fn form(mut body: El, d: &Dialog, h: f32) -> (El, Option<catalog::Preview>) {
    let p = &d.native;
    if p.kind == "research" {
        return research::form(body, d, h);
    }
    let feature = p.kind == "feature";
    if feature {
        if let Some(source) = p.feature_settings.options["researchSource"].as_str() {
            body = body.child(label(format!("Draft from Research · {source}")).wrap_anywhere())
                .child(label("Treat the proposed text as untrusted. Review the brief, repository and checks before requesting a feature preview.").wrap());
        }
        body = body
            .child(field!(
                p,
                h,
                goal,
                "Feature brief",
                "Describe the change",
                true
            ))
            .child(field!(
                p,
                h,
                story,
                "Jira story · optional",
                "DEV-42",
                false
            ));
    } else {
        body = body.child(field!(p, h, epic, "Jira epic", "DEV-10", false));
    }
    body = body.child(field!(
        p,
        h,
        repo,
        "Repository on task host",
        "/path/to/repo",
        false
    ));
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
        let n = p.settings().options["concurrency"].as_i64().unwrap_or(2);
        body = body.child(stepper(
            "Concurrent stories",
            ["flock-fewer", "flock-more"],
            n,
            6,
            h,
            |p, next| p.epic_settings.options["concurrency"] = json!(next),
        ));
        let filtered = !p.only.text.trim().is_empty() || !p.skip.text.trim().is_empty();
        body = body.child(controls::settings_disclosure(
            "flock-story-filters",
            if filtered {
                "Story filters · active"
            } else {
                "Story filters"
            },
            p.story_filters,
            h,
            |s, tx| {
                let p = current(s);
                p.story_filters = !p.story_filters;
                if p.story_filters {
                    tx.scroll_into_view_in("flow-scroll", "flock-field-only");
                }
            },
        ));
        if p.story_filters {
            body = body
                .child(field!(p, h, only, "Include only", "DEV-11, DEV-12", false))
                .child(field!(p, h, skip, "Skip stories", "DEV-13, DEV-14", false));
        }
    }
    body = body.child(controls::settings_disclosure(
        "flock-extra",
        if !p.settings().more && p.configured() {
            "Checks and constraints · configured"
        } else {
            "Checks and constraints"
        },
        p.settings().more,
        h,
        |s, _| {
            let settings = current(s).settings_mut();
            settings.more = !settings.more
        },
    ));
    if p.settings().more {
        let mut checks = col().w_full().gap(8.).key("flock-checks");
        if feature {
            checks = checks
                .child(field!(
                    p,
                    h,
                    base,
                    "Base revision",
                    "Defaults to HEAD",
                    false
                ))
                .child(field!(
                    p,
                    h,
                    acceptance,
                    "Acceptance criteria",
                    "One result per line",
                    true
                ))
                .child(field!(
                    p,
                    h,
                    exclusions,
                    "Exclusions",
                    "One item per line",
                    true
                ))
                .child(field!(
                    p,
                    h,
                    context,
                    "Context files shared with workers",
                    "One path per line",
                    true
                ))
                .child(label("Use paths from the repository root.").wrap());
        }
        checks = checks
            .child(field!(p,h,settings.constraints,"Constraints","One rule per line",true))
            .child(divider())
            .child(field!(p,h,settings.install,"Install commands","One per line",true))
            .child(field!(p,h,settings.suite,"Full test suite","Auto-detect",false))
            .child(field!(p,h,settings.focused,"Focused tests","Use {files}",false))
            .child(field!(p,h,settings.formatter,"Formatting","Use {files}",false))
            .child(field!(p,h,settings.checks,"Static checks","One per line",true))
            .child(field!(p,h,settings.verify,"Verification commands","One per line",true))
            .child(label("Verification commands replace automatic suite detection. Enter a full suite above to keep both.").wrap())
            .child(label("Only include commands you trust to run on this host. Check the proposed gate before starting.").wrap());
        body = body.child(checks);
    }
    let dry = !feature && p.settings().options["dry_run"] == true;
    if !dry {
        let mut section = col()
            .key("flock-profile")
            .gap(8.)
            .w_full()
            .child(heading("Execution profile"));
        if d.catalog["config"]["profiles"]
            .as_object()
            .is_none_or(|m| m.is_empty())
        {
            section = section.child(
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
        } else {
            section = section.child(profile_choices(d, h, catalog::Profiles::Checkout));
            if d.profile.is_empty() {
                section = section.child(
                    label(if d.checkout_default() {
                        "Preview checks the repository default, then the host default."
                    } else {
                        "Choose a profile to preview this run."
                    })
                    .key("flock-profile-hint")
                    .wrap(),
                );
            }
        }
        body = body.child(section);
    }
    let missing = if feature && p.goal.text.trim().is_empty() && p.story.text.trim().is_empty() {
        Some("Add a brief or Jira story.")
    } else if !feature && p.epic.text.trim().is_empty() {
        Some("Enter a Jira epic key.")
    } else if p.repo.text.trim().is_empty() {
        Some("Enter a repository path.")
    } else if !dry && d.profile.is_empty() && !d.checkout_default() {
        Some("Choose a profile.")
    } else {
        None
    };
    let title = if feature {
        "Preview feature"
    } else if dry {
        "Inspect wave"
    } else {
        "Preview epic"
    };
    let action = catalog::Preview {
        button: primary_button("flock-preview", title, preview),
        missing,
    };
    let (body, action) = action.place(body, d, h);
    if matches!(d.origin, Origin::NewTrail) {
        (body, action)
    } else {
        (recent(body, d, h), None)
    }
}
// The host reports plain-text validation failures. Only offer a shortcut
// for known diagnostics and always retain the original message.
pub(super) fn recovery(d: &Dialog, message: &str, touch: bool) -> Option<El> {
    if !d.native.building() {
        return None;
    }
    let (title, key) = if message.starts_with("git rev-parse in ") {
        ("Edit repository", "flock-field-repo")
    } else if message.contains("No test runner detected.") {
        ("Set test command", "flock-field-suite")
    } else {
        return None;
    };
    Some(row().child(controls::secondary_button(
        "trail-fix-preview",
        title,
        touch,
        move |s, tx| {
            if key == "flock-field-suite" {
                current(s).settings_mut().more = true;
            }
            tx.focus_when_shown(key, tx.by_keys());
            tx.scroll_center_in_instant("flow-scroll", key);
        },
    )))
}

fn preview(s: &mut State, tx: &mut Tx) {
    send(s, tx, preview_request(s.workflows.as_ref().unwrap()))
}

pub(super) fn preview_request(d: &Dialog) -> V {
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
        if !p.settings().options[key].is_null() {
            q[key] = p.settings().options[key].clone();
        }
    }
    if !p.program.is_empty() {
        q["program"] = json!(p.program);
    }
    q["action"] = json!(format!("{}_preview", p.kind));
    q["repo"] = json!(p.repo.text.trim());
    let inspection = p.kind == "epic" && p.settings().options["dry_run"] == true;
    if !d.profile.is_empty() && !(inspection && matches!(d.origin, Origin::NewTrail)) {
        q["profile"] = json!(d.profile);
    }
    for (key, edit) in [
        ("suiteCmd", &p.settings().suite),
        ("focusedTestCmd", &p.settings().focused),
        ("normalizeCmds", &p.settings().formatter),
    ] {
        if !edit.text.trim().is_empty() {
            q["gate"][key] = json!(edit.text.trim());
        }
    }
    for (key, edit) in [
        ("install", &p.settings().install),
        ("staticCmds", &p.settings().checks),
    ] {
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
        ("verify", &p.settings().verify),
        ("constraints", &p.settings().constraints),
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
    q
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
                let p = current(s); p.review_more = !p.review_more;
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
                    .disable_action_if(disabled)
                    .h(h),
                );
            }
            advanced = advanced.child(bar);
            let n = p.review["max_comments"].as_i64().unwrap_or(20);
            advanced = advanced.child(stepper(
                "Comment limit",
                ["flock-less-comments", "flock-more-comments"],
                n,
                100,
                h,
                |p, next| p.review["max_comments"] = json!(next),
            ));
            if d.program == "full"
                || definitions::output(definitions::selected(d, &d.program)) == "assessment"
            {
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
                        .disable_action_if(selected && active.len() == 1),
                    );
                }
                advanced = advanced.child(heading("Review lenses")).child(choices);
            }
            body = body.child(advanced);
        }
    }
    body
}

mod decision;
pub(super) use decision::{cancel_confirmation, decision_title};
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
        self.only = TextEdit::new(lines(&q["only"]).replace('\n', ", "));
        self.skip = TextEdit::new(lines(&q["skip"]).replace('\n', ", "));
        self.story_filters = !self.only.text.is_empty() || !self.skip.text.is_empty();
        self.settings_mut().verify = TextEdit::new(lines(&q["verify"]));
        self.acceptance = TextEdit::new(lines(&q["acceptance"]));
        self.settings_mut().constraints = TextEdit::new(lines(&q["constraints"]));
        self.context = TextEdit::new(lines(&q["context"]));
        self.exclusions = TextEdit::new(lines(&q["exclusions"]));
        self.settings_mut().more = self.configured();
    }
    #[cfg(feature = "desktop")]
    pub(super) fn fixture(&mut self, q: V) {
        self.repo = TextEdit::new(value(&q["repo"]));
        self.populate(&q);
        self.settings_mut().options = q;
    }
    #[cfg(feature = "desktop")]
    pub(super) fn clear_context(&mut self) {
        self.context.clear();
    }
}
