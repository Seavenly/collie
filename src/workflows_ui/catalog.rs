//! Entry points for launching workflows, editing reusable definitions and browsing results.
use super::*;
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Page {
    Run,
    Library,
    History,
}
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Target {
    Practice,
    Pull,
    Input,
}
impl Dialog {
    pub(super) fn checkout_pull(&self) -> bool {
        self.mode == Target::Pull
            && self.native.enabled
            && !self.review_checkout.trim().is_empty()
            && self.target().trim_start_matches('#').parse::<u64>().is_ok()
    }
    pub(super) fn target(&self) -> &str {
        match self.mode {
            Target::Practice => self.sample,
            Target::Pull => self.repo.text.trim(),
            Target::Input => "input",
        }
    }
}
pub(super) fn refresh(s: &mut State, tx: &mut Tx) {
    if s.workflows.as_ref().unwrap().page == Page::History {
        activity::search(s, tx, false)
    } else {
        list(s, tx)
    }
}
// A launch form owns its validation and action. Only the dedicated New trail
// dialog pins it, so history, editors and approvals cannot inherit a stale button.
pub(super) struct Preview {
    pub button: El,
    pub missing: Option<&'static str>,
}

impl Preview {
    pub(super) fn place(self, body: El, d: &Dialog, h: f32) -> (El, Option<Self>) {
        if matches!(d.origin, Origin::NewTrail) {
            (body, Some(self))
        } else {
            (body.child(self.controls(d, h, false)), None)
        }
    }

    fn controls(self, d: &Dialog, h: f32, pinned: bool) -> El {
        let pending = d.pending.is_some();
        let mut button = self
            .button
            .h(h)
            .disable_action_if(pending || self.missing.is_some());
        if pinned {
            button = button.min_w(0.).grow(1.);
        }
        row()
            .items_center()
            .gap(6.)
            .w_full()
            .child(button)
            .children(pending.then(|| controls::activity_ring(14., color(theme::ACCENT), None)))
    }

    pub(super) fn footer(self, d: &Dialog, h: f32, short: bool) -> El {
        col()
            .key("trail-preview-footer")
            .w_full()
            .child(divider())
            .child(
                col()
                    .w_full()
                    .gap(4.)
                    .px(if short { 8. } else { 16. })
                    .py(if short { 2. } else { 8. })
                    .children(
                        self.missing
                            .filter(|_| !short && d.pending.is_none())
                            .map(|why| label(why).key("trail-preview-hint").wrap()),
                    )
                    .child(self.controls(d, h, true)),
            )
    }
}

pub(super) fn view(d: &Dialog, size: f32, touch: bool) -> (El, Option<Preview>) {
    let mut tabs = controls::segmented_group("Workflow views").flex_wrap();
    for (page, key, title) in [
        (Page::Run, "wf-run", "Run"),
        (Page::Library, "wf-library", "Library"),
        (Page::History, "wf-history-open", "History"),
    ] {
        tabs = tabs.child(controls::segment(
            "wf-pages",
            key,
            title,
            d.page == page,
            touch,
            move |s, tx| {
                let d = s.workflows.as_mut().unwrap();
                if d.pending.is_some() || d.page == page {
                    return;
                }
                d.error = None;
                if page == Page::History {
                    activity::search(s, tx, false)
                } else {
                    d.page = page;
                    d.history = V::Null;
                }
            },
        ));
    }
    let (body, action) = match d.page {
        Page::Run => run(d, size, touch),
        Page::Library => (library(d, size), None),
        Page::History => {
            let body = activity::history(col().w_full().gap(8.), d, size);
            (run_rows(body, d, size, &d.history["matches"], 50), None)
        }
    };
    let creating = matches!(d.origin, Origin::NewTrail);
    let content = col()
        .w_full()
        .gap(12.)
        .children((!creating).then(|| {
            buttons()
                .key("wf-navigation")
                .child(tabs)
                .children((!creating && !d.host.is_empty()).then(|| label(&d.host).wrap()))
        }))
        .child(body.key(match (d.page, d.mode) {
            (Page::Run, _) if d.native.building() => d.native.form_key(),
            (Page::Run, Target::Practice) => "wf-practice-form",
            (Page::Run, Target::Pull) => "wf-pull-form",
            (Page::Run, Target::Input) => "wf-text-form",
            _ => "wf-page",
        }));
    (content, action)
}
pub(super) fn new_profile(s: &mut State, tx: &mut Tx) {
    let route = json!({"provider":"codex","model":"","effort":"high"});
    let calls = s
        .workflows
        .as_ref()
        .and_then(|d| d.catalog["reviewEstimates"]["full"]["calls"].as_u64())
        .filter(|n| (1..=32).contains(n))
        .unwrap_or(12);
    let origin = if s
        .workflows
        .as_ref()
        .is_some_and(|d| d.page == Page::Run && d.native.building())
    {
        "flock-profile-new"
    } else {
        "flow-profile-new"
    };
    edit(
        s,
        tx,
        origin,
        json!({
            "action":"configure","name":"","default":false,
            "profile":{"allowed":["codex"],"roles":{"reviewer":route,"auditor":route,"critic":route,"verifier":route,"explainer":route},
            "calls":calls,"parallel":3,"seconds":1200}
        }),
    )
}
fn new_program(s: &mut State, tx: &mut Tx) {
    edit(
        s,
        tx,
        "flow-create",
        json!({"action":"save","name":"","roles":["reviewer"],
        "source":"return ctx.agent('reviewer', 'Investigate the focus area', ctx.input.data);"}),
    )
}
fn library(d: &Dialog, h: f32) -> El {
    let cfg = &d.catalog["config"];
    let mut body = col().w_full().gap(8.);
    for (group, action, title) in [
        ("profiles", "configure", "Execution profiles"),
        ("programs", "save", "Programs"),
    ] {
        let profile = group == "profiles";
        if !profile {
            body = body.child(divider());
            if d.catalog["dynamic"] != true {
                let body = body.child(label("This server supports built-in programs only.").wrap());
                return definitions::presets(body, d, h);
            }
        }
        let create = if profile {
            chrome_button("flow-profile-new", "New profile", false, new_profile)
        } else {
            chrome_button("flow-create", "New program", false, new_program)
        };
        body = body.child(buttons().child(heading(title).grow(1.)).child(create.h(h)));
        if !cfg[group].as_object().is_some_and(|m| !m.is_empty()) {
            body = body.child(
                label(if profile {
                    "Assign providers, models, effort and limits for work or personal use."
                } else {
                    "Write a program or adapt a template. You can preview it before saving."
                })
                .wrap(),
            )
        }
        for (name, v) in cfg[group].as_object().into_iter().flatten() {
            let q = if action == "save" {
                json!({"action":action,"name":name,"source":v["source"],"roles":v["roles"],"decisions":v["decisions"],"manifest":v["manifest"],"version":v["version"],"existing":true})
            } else {
                json!({"action":action,"name":name,"profile":v,"existing":true,"default":cfg["default"]==*name})
            };

            let summary = if profile {
                let mut details = vec![];
                if cfg["default"] == *name {
                    details.push("Server default".to_string())
                }
                if let Some(parent) = v["extends"].as_str() {
                    details.push(format!("Inherits {parent}"))
                }
                let allowed = v["allowed"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|v| {
                        if v == "claude" {
                            "Claude Code"
                        } else {
                            "Codex"
                        }
                    })
                    .collect::<Vec<_>>()
                    .join(" + ");
                details.push(format!("Allows {allowed}"));
                let calls = v["calls"].as_u64().unwrap_or_default();
                let feature = v["feature_calls"].as_u64().unwrap_or(calls);
                let epic = v["epic_calls"].as_u64().unwrap_or(feature);
                if d.native.enabled && (calls != feature || calls != epic) {
                    details.push(format!(
                        "Call caps · Review {calls} · Feature {feature} · Epic {epic}"
                    ));
                } else {
                    details.push(format!("{calls} call cap"));
                }
                if let Some(fallback) = v["fallback"].as_str() {
                    details.push(format!("Fallback to {fallback}"))
                }
                details.join(" · ")
            } else {
                let roles = v["roles"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(value)
                    .collect::<Vec<_>>()
                    .join(", ");
                let version = v["version"].as_u64().unwrap_or(1);
                if let Some(output) = v["manifest"]["output"].as_str() {
                    format!("v{version} · {output} · {roles}")
                } else {
                    format!("v{version} · {roles}")
                }
            };
            let origin = format!("flow-edit-{group}-{name}");
            body = body.child(
                row()
                    .key(format!("wf-entry-{group}-{name}"))
                    .w_full()
                    .items_center()
                    .gap(8.)
                    .child(
                        col()
                            .grow(1.)
                            .min_w(0.)
                            .gap(3.)
                            .child(heading(name).wrap_anywhere())
                            .child(label(summary).wrap_anywhere()),
                    )
                    .children(definitions::action(name, v, h))
                    .child(controls::icon_button(
                        &format!("flow-edit-{group}-{name}"),
                        &format!("Edit {name}"),
                        ActionIcon::Edit,
                        h >= 44.,
                        move |s, tx| edit(s, tx, &origin, q.clone()),
                    )),
            );
        }
    }
    body = definitions::presets(body, d, h);
    if let Some(templates) = d.catalog["templates"].as_object() {
        body = body
            .child(divider())
            .child(heading("Start from a template"));
        for (name, t) in templates {
            let data = json!({"action":"save","name":"","source":t["source"],"roles":t["roles"]});
            let origin = format!("wf-template-{name}");
            let description = match name.as_str() {
                "Investigate" => "Review a pull request by subsystem and verify reported issues.",
                "Perspectives" => "Compare two independent readings of supplied text.",
                _ => "Start with this program.",
            };
            body = body.child(
                controls::list_item(row(), false, theme::PANEL)
                    .key(format!("wf-template-{name}"))
                    .role("button")
                    .press_on_return()
                    .items_center()
                    .px(6.)
                    .on_press_tx(move |s: &mut State, tx| edit(s, tx, &origin, data.clone()))
                    .label(format!("Adapt {name}, {description}"))
                    .w_full()
                    .min_h(h)
                    .py(6.)
                    .gap(8.)
                    .child(
                        col()
                            .grow(1.)
                            .min_w(0.)
                            .gap(3.)
                            .child(heading(name).wrap_anywhere())
                            .child(label(description).wrap()),
                    )
                    .child(controls::action_icon(
                        ActionIcon::NextPage,
                        color(theme::MUTED),
                    )),
            );
        }
    }
    body
}

impl Dialog {
    // Display the matching configured default. Keep the request implicit so
    // the host resolves the current policy and validates it again at approval.
    fn default_profile(&self) -> Option<(&str, &str)> {
        let cfg = &self.catalog["config"];
        if self.mode == Target::Pull
            && let Some((repo, _)) = self.target().split_once('#')
            && let Some(name) = cfg["projects"][repo.to_lowercase()]["default"].as_str()
        {
            return Some(("Project", name));
        }
        cfg["default"].as_str().map(|name| ("Server", name))
    }
}
#[derive(Clone, Copy)]
pub(super) enum Profiles {
    Practice,
    Live,
    Research,
    Checkout,
    Editor,
}

impl Dialog {
    // A checkout is a host path. Only the host can resolve it to a project.
    pub(super) fn checkout_default(&self) -> bool {
        let cfg = &self.catalog["config"];
        cfg["default"].is_string()
            || cfg["projects"].as_object().is_some_and(|projects| {
                projects
                    .values()
                    .any(|project| project["default"].is_string())
            })
    }
}

pub(super) fn profile_choices(d: &Dialog, h: f32, source: Profiles) -> El {
    let demo = matches!(source, Profiles::Practice);
    let default = match source {
        Profiles::Practice => false,
        Profiles::Live => d.checkout_pull() || d.default_profile().is_some(),
        Profiles::Research => d.catalog["config"]["default"].is_string(),
        Profiles::Checkout => d.checkout_default(),
        Profiles::Editor if d.native.building() => d.catalog["config"]["default"].is_string(),
        Profiles::Editor => d.default_profile().is_some(),
    };
    if demo {
        return choices::Field::Practice.control(
            d,
            h,
            vec![("Practice", "Practice"), ("Practice-High", "Practice-High")],
        );
    }
    let mut items = Vec::new();
    let profiles = d.catalog["config"]["profiles"].as_object();
    if default {
        let conflict = profiles.is_some_and(|p| p.contains_key("Default"));
        items.push(("", if conflict { "Use default" } else { "Default" }));
    }
    for name in profiles.into_iter().flat_map(|p| p.keys()) {
        items.push((name.as_str(), name.as_str()));
    }
    let field = if matches!(source, Profiles::Editor) {
        choices::Field::EditorProfile
    } else {
        choices::Field::Profile
    };
    field.control(d, h, items)
}
fn run(d: &Dialog, h: f32, touch: bool) -> (El, Option<Preview>) {
    let mut body = col().gap(9.).w_full();
    let pending = d.catalog["proposals"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|p| d.owner.as_ref().is_none_or(|owner| p["owner"] == *owner))
        .collect::<Vec<_>>();
    if !pending.is_empty() && !matches!(d.origin, Origin::NewTrail) {
        body = body.child(heading(format!("Awaiting approval · {}", pending.len())));
        let limit = if d.all_plans { pending.len() } else { 2 };
        for p in pending.iter().take(limit) {
            let id = p["id"].clone();
            let target = match value(&p["target"]) {
                "input" => "Supplied text",
                v => v,
            };
            let title = format!("{} · {} · {target}", plan::program(p), value(&p["profile"]));
            body = body.child(
                chrome_button(&format!("wf-{id}"), &title, false, move |s, tx| {
                    send(s, tx, json!({"action":if value(&id).starts_with("flock-plan-"){"flock_plan"}else{"proposal"},"id":id}))
                })
                .h(h)
                .help(&title),
            );
        }
        if pending.len() > 2 {
            body = body.child(
                chrome_button(
                    "wf-all-plans",
                    if d.all_plans {
                        "Show fewer"
                    } else {
                        "Show all plans"
                    },
                    false,
                    |s, _| {
                        let d = s.workflows.as_mut().unwrap();
                        d.all_plans = !d.all_plans;
                    },
                )
                .h(h),
            );
        }
        body = body.child(divider())
    }
    if d.native.enabled {
        body = flock::chooser(body, d, touch);
        if d.native.building() {
            return flock::form(definitions::picker(body, d, h), d, h);
        }
    }
    let mut modes = controls::segmented_group("Workflow input").flex_wrap();
    for (mode, key, title) in [
        (Target::Practice, "wf-practice", "Practice"),
        (Target::Pull, "wf-pr", "Pull request"),
        (Target::Input, "wf-text", "Text"),
    ] {
        if mode == Target::Input && d.catalog["dynamic"] != true {
            continue;
        }
        modes = modes.child(controls::segment(
            "wf-targets",
            key,
            title,
            d.mode == mode,
            touch,
            move |s, _| {
                let d = s.workflows.as_mut().unwrap();
                d.mode = mode;
                d.error = None;
            },
        ));
    }
    body = body.child(heading("Target")).child(modes);
    let demo = d.mode == Target::Practice;
    let supplied = d.mode == Target::Input;
    let cfg = &d.catalog["config"];
    if demo {
        let mut samples = controls::segmented_group("Practice example").flex_wrap();
        for (key, title) in [
            ("fixture", "With a bug"),
            ("repaired", "Repaired"),
            ("clean", "Clean"),
        ] {
            samples = samples.child(
                controls::segment(
                    "wf-samples",
                    &format!("wf-sample-{key}"),
                    title,
                    d.sample == key,
                    touch,
                    move |s, _| s.workflows.as_mut().unwrap().sample = key,
                )
                .h(h),
            );
        }
        body = body
            .child(
                label("Try Quick review offline with simulated agents. No provider usage.").wrap(),
            )
            .child(samples);
    } else {
        if !supplied {
            body = body.child(
                form_field(&d.repo)
                    .key("flow-target")
                    .label("Repository and pull request")
                    .placeholder("owner/repo#42", color(theme::MUTED))
                    .h(h.max(34.))
                    .on_edit(|s: &mut State| &mut s.workflows.as_mut().unwrap().repo),
            );
        }
        if d.checkout_pull() {
            body =
                body.child(label(format!("Task checkout · {}", d.review_checkout)).wrap_anywhere());
        }
        body = body.child(heading("Program"));
        let mut programs = Vec::new();
        if !supplied {
            programs.extend([("quick", "Quick review"), ("full", "Full review")]);
        }
        if d.catalog["dynamic"] == true {
            for name in cfg["programs"]
                .as_object()
                .into_iter()
                .flat_map(|m| m.keys())
            {
                let v = &cfg["programs"][name];
                if v["manifest"].is_null()
                    || definitions::output(v) == "json"
                    || (!supplied && definitions::review(v))
                {
                    programs.push((name.as_str(), name.as_str()));
                }
            }
        }
        let field = if supplied {
            choices::Field::InputProgram
        } else {
            choices::Field::Program
        };
        if supplied && programs.is_empty() {
            return (
                body.child(
                    label("Create a program or adapt Perspectives in Library to process text.")
                        .wrap(),
                )
                .child(
                    buttons().child(
                        chrome_button("flow-create", "New program", false, new_program).h(h),
                    ),
                ),
                None,
            );
        }
        body = body.child(field.control(d, h, programs)).child(
            form_field(if supplied { &d.input } else { &d.focus })
                .key("flow-focus")
                .h(h.max(34.))
                .label(if supplied {
                    "Input text"
                } else {
                    "Review focus"
                })
                .placeholder(
                    if supplied {
                        "Input text"
                    } else {
                        "Optional focus"
                    },
                    color(theme::MUTED),
                )
                .on_edit(move |s: &mut State| {
                    let d = s.workflows.as_mut().unwrap();
                    if supplied { &mut d.input } else { &mut d.focus }
                }),
        );
        if !supplied {
            body = body.child(
                buttons().child(
                    chrome_button("flow-delta", "Since my last review", d.delta, |s, _| {
                        let d = s.workflows.as_mut().unwrap();
                        d.delta = !d.delta
                    })
                    .h(h),
                ),
            )
        }
    }
    if d.native.enabled
        && d.mode == Target::Pull
        && (matches!(d.program.as_str(), "quick" | "full")
            || definitions::review(definitions::selected(d, &d.program)))
    {
        body = flock::review_options(body, d, h);
    }
    body = body.child(heading("Execution profile"));
    if !demo && !cfg["profiles"].as_object().is_some_and(|p| !p.is_empty()) {
        return (
            body.child(label("Create an execution profile to use live agents.").wrap())
                .child(buttons().child(
                    chrome_button("flow-profile-new", "New profile", false, new_profile).h(h),
                )),
            None,
        );
    }
    body = body.child(profile_choices(
        d,
        h,
        if demo {
            Profiles::Practice
        } else {
            Profiles::Live
        },
    ));
    let missing_profile =
        !demo && d.profile.is_empty() && !d.checkout_pull() && d.default_profile().is_none();
    let missing_program = supplied && d.input_program.is_empty();
    if !demo && d.profile.is_empty() {
        body = body.child(
            label(match d.default_profile() {
                _ if d.checkout_pull() => {
                    "Resolve the default profile from the task repository at preview.".to_owned()
                }
                Some((scope, name)) => format!("{scope} default · {name}"),
                None => "Choose a profile. No default applies to this target.".to_string(),
            })
            .key("wf-default-help")
            .wrap(),
        );
    }
    if missing_program {
        body = body.child(
            label("Choose a program for this text.")
                .key("wf-program-help")
                .wrap(),
        )
    }
    let missing = if d.mode == Target::Pull
        && !d.checkout_pull()
        && (!d.target().contains('#') || !d.target().contains('/'))
    {
        Some("Enter a PR like owner/repo#42.")
    } else if missing_program {
        Some("Choose a program.")
    } else if missing_profile {
        Some("Choose a profile.")
    } else {
        None
    };
    let action = Preview {
        button: primary_button("flow-preview", "Preview run", preview),
        missing,
    };
    let (mut body, action) = action.place(body, d, h);
    if matches!(d.origin, Origin::NewTrail) {
        return (body, action);
    }
    if d.native.enabled {
        body = flock::recent(body, d, h);
    }
    if d.catalog["runs"].as_array().is_some_and(|a| !a.is_empty()) {
        body = body.child(divider()).child(heading("Recent runs"));
        body = run_rows(body, d, h, &d.catalog["runs"], 3)
    }
    (body, None)
}
fn preview(s: &mut State, tx: &mut Tx) {
    let d = s.workflows.as_mut().unwrap();
    let supplied = d.mode == Target::Input;
    let pull = d.mode == Target::Pull;
    let relative = d.checkout_pull();
    if pull && !relative && (!d.target().contains('#') || !d.target().contains('/')) {
        d.error = Some("Enter a pull request like owner/repo#42.".into());
        return;
    }
    if supplied && d.input_program.is_empty() {
        return;
    }
    let program = match d.mode {
        Target::Practice => "quick",
        Target::Pull => &d.program,
        Target::Input => &d.input_program,
    };
    let profile = if d.mode == Target::Practice {
        &d.practice_profile
    } else {
        &d.profile
    };
    let mut q = json!({"action":"preview","target":d.target(),"program":program,"profile":profile,"focus":if pull{&d.focus.text}else{""},"input":supplied.then_some(&d.input.text),"delta":d.delta && pull,"owner":d.owner});
    if pull && relative {
        q["cwd"] = json!(d.review_checkout);
    }
    if pull
        && d.native.parity
        && (matches!(program, "quick" | "full")
            || definitions::review(definitions::selected(d, program)))
    {
        q["input"] = json!({"review":d.native.review});
    }
    send(s, tx, q)
}
