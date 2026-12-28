use super::*;
const ROLES: [&str; 8] = [
    "reviewer",
    "auditor",
    "critic",
    "verifier",
    "explainer",
    "planner",
    "builder",
    "researcher",
];
#[derive(Clone, Copy, PartialEq)]
enum Section {
    Routes,
    Limits,
    Rules,
    Defaults,
}
pub(super) struct Editor {
    section: Section,
    name: TextEdit,
    project: TextEdit,
    source: TextEdit,
    models: Vec<TextEdit>,
    data: V,
    batch: TextEdit,
    override_role: &'static str,
    override_model: TextEdit,
    override_effort: &'static str,
    versions: Vec<V>,
}
impl Editor {
    pub(super) fn from(data: V) -> Self {
        let models = ROLES
            .iter()
            .map(|role| TextEdit::new(value(&data["profile"]["roles"][*role]["model"])))
            .collect();
        Self {
            section: Section::Routes,
            name: TextEdit::new(value(&data["name"])),
            project: TextEdit::new(""),
            source: TextEdit::new(value(&data["source"])),
            models,
            data,
            batch: TextEdit::new("1"),
            override_role: "reviewer",
            override_model: TextEdit::new(""),
            override_effort: "default",
            versions: Vec::new(),
        }
    }
    pub(super) fn history(&mut self, v: V) {
        self.versions = v["versions"].as_array().cloned().unwrap_or_default();
    }
    fn request(&self, revision: &V) -> V {
        let mut q = self.data.clone();
        q["revision"] = revision.clone();
        q["name"] = json!(self.name.text.trim());
        let copy = q["existing"] == true && q["name"] != self.data["name"];
        q["create"] = json!(copy || q["existing"] != true);
        if copy {
            q["default"] = V::Null;
        }
        if q["action"] == "save" {
            q["source"] = json!(self.source.text);
            return q;
        }
        for (i, role) in ROLES.iter().enumerate() {
            if q["profile"]["roles"][*role].is_object() {
                q["profile"]["roles"][*role]["model"] = json!(self.models[i].text.trim());
            }
        }
        if !self.project.text.trim().is_empty() {
            q["project"] = json!(self.project.text.trim())
        }
        q
    }
}
fn current(s: &mut State) -> &mut Editor {
    s.workflows.as_mut().unwrap().editor.as_mut().unwrap()
}
fn toggle(
    key: &'static str,
    title: &str,
    selected: bool,
    h: f32,
    action: impl Fn(&mut Editor) + 'static,
) -> El {
    chrome_button(key, title, selected, move |s, _| action(current(s))).h(h)
}
fn policy(mut body: El, e: &Editor, key: &'static str, initial: &V, h: f32) -> El {
    let allowed = if key == "allowed" {
        &e.data["profile"]["allowed"]
    } else {
        &e.data[key]
    };
    let selected = allowed
        .as_array()
        .or_else(|| initial.as_array())
        .cloned()
        .unwrap_or_default();
    let mut bar = buttons();
    for provider in ["codex", "claude"] {
        let mut next = selected.clone();
        let on = next.contains(&json!(provider));
        if on {
            next.retain(|v| v != provider);
        } else {
            next.push(json!(provider));
        }
        bar = bar.child(
            chrome_button(
                &format!("wf-{key}-{provider}"),
                if provider == "codex" {
                    "Codex"
                } else {
                    "Claude Code"
                },
                on,
                move |s, _| {
                    let e = current(s);
                    if key == "allowed" {
                        e.data["profile"]["allowed"] = json!(next)
                    } else {
                        e.data[key] = json!(next)
                    }
                },
            )
            .h(h),
        )
    }
    body = body.child(bar);
    body
}

pub(super) fn view(e: &Editor, h: f32, d: &Dialog) -> El {
    let cfg = &d.catalog["config"];
    let script = e.data["action"] == "save";
    let mut body = col()
        .w_full()
        .gap(8.)
        .child(heading(if script {
            if e.data["existing"] == true {
                "Saved program"
            } else {
                "New program"
            }
        } else {
            "Execution profile"
        }))
        .child(
            form_field(&e.name)
                .key("wf-name")
                .label("Name")
                .placeholder(
                    if script {
                        "Program name"
                    } else {
                        "Profile name"
                    },
                    color(theme::MUTED),
                )
                .h(h.max(34.))
                .on_edit(|s: &mut State| &mut current(s).name),
        )
        .children(
            (e.data["existing"] == true).then(|| label("Change the name to save a copy.").wrap()),
        );
    if script {
        if e.data["existing"] == true {
            body = body.child(
                chrome_button("wf-history", "Revision history", false, |s, tx| {
                    let name = current(s).data["name"].clone();
                    send(s, tx, json!({"action":"history","name":name}))
                })
                .h(h),
            );
            if !e.versions.is_empty() {
                body = body.child(
                    label(
                        "Loading a revision replaces editor text. Save to create a new revision.",
                    )
                    .wrap(),
                );
                let mut revisions = buttons();
                for (i, v) in e.versions.iter().enumerate() {
                    let revision = v.clone();
                    let version = v["version"].as_u64().unwrap_or(1);
                    revisions = revisions.child(
                        chrome_button(
                            &format!("wf-version-{i}"),
                            &format!("v{version}"),
                            e.data["version"] == version,
                            move |s, _| {
                                let editor = current(s);
                                editor.source = TextEdit::new(value(&revision["source"]));
                                for key in ["roles", "decisions", "version"] {
                                    editor.data[key] = revision[key].clone();
                                }
                            },
                        )
                        .h(h),
                    )
                }
                body = body.child(revisions);
            }
        }
        let enabled = e.data["decisions"] == true;
        body = body.child(toggle(
            "wf-decision",
            "Ask before verification",
            enabled,
            h,
            move |e| e.data["decisions"] = json!(!enabled),
        ));
        if enabled {
            body=body.child(label("Requires a tracked conversation and the verifier role. Call ctx.decision('verification') before using that role.").wrap());
        }
        body = body.child(heading("Permitted roles"));
        let mut roles = buttons();
        for role in ROLES.into_iter().take(5) {
            let active = e.data["roles"].as_array().unwrap().contains(&json!(role));
            roles = roles.child(toggle(role, role, active, h, move |e| {
                let values = e.data["roles"].as_array_mut().unwrap();
                if active {
                    values.retain(|v| v != role)
                } else {
                    values.push(json!(role))
                }
            }));
        }
        body = body
            .child(roles)
            .child(label("JavaScript · ctx.agent, ctx.parallel, ctx.phase and ctx.input").wrap())
            .child(auto_grow(
                text_input(&e.source, crate::ui::mono())
                    .key("wf-source")
                    .w_full()
                    .padding(8.)
                    .label("JavaScript source")
                    .fill(color(theme::FIELD))
                    .color(color(theme::TEXT))
                    .on_edit(|s: &mut State| &mut current(s).source),
                6,
                16,
            ));
    } else {
        let p = &e.data["profile"];
        let mut tabs = controls::segmented_group("Profile sections");
        for (section, title) in [
            (Section::Routes, "Roles"),
            (Section::Limits, "Limits"),
            (Section::Rules, "Overrides"),
            (Section::Defaults, "Defaults"),
        ] {
            tabs = tabs.child(controls::segment(
                "wf-profile-section",
                &format!("wf-section-{title}"),
                title,
                e.section == section,
                h >= 44.,
                move |s, _| current(s).section = section,
            ));
        }
        let top = body.child(tabs);
        body = col()
            .key(format!("wf-settings-{}", e.section as u8))
            .w_full()
            .gap(8.);
        match e.section {
            Section::Routes => body = routes(body, e, cfg, h, d.native.enabled),
            Section::Limits => body = limits(body, p, h, d.native.enabled),
            Section::Rules => body = execution_rules(body, e, cfg, h),
            Section::Defaults => body = defaults(body, e, cfg, h),
        }
        body = top.child(body);
    }
    if script {
        let target = d.target();
        let supplied = matches!(target, "input" | "fixture" | "repaired" | "clean");
        body=body.child(heading("Run once")).child(label(if supplied {"Use text input with a live profile. Name and save only if you want to reuse this program.".to_string()}else{format!("Review {target} with a live profile.")}).wrap())
            .child(profile_choices(d,h,false))
            .child(form_field(if supplied{&d.input}else{&d.focus}).key("wf-input").label("Program input or focus")
                .placeholder(if supplied {"Input text"}else{"Optional focus"},color(theme::MUTED))
                .on_edit(move|s:&mut State|{let d=s.workflows.as_mut().unwrap();if supplied{&mut d.input}else{&mut d.focus}}));
    }
    if script && e.data["existing"] == true && e.data["name"] == e.name.text {
        let confirm = e.data["confirm"] == true;
        body=body.child(chrome_button("wf-delete",if confirm {"Confirm deletion"}else{"Delete program"},false,move|s,tx|{
            if !confirm {current(s).data["confirm"]=json!(true);return}
            let d=s.workflows.as_ref().unwrap();
            let q=json!({"action":"delete","revision":d.catalog["config"]["revision"],"name":d.editor.as_ref().unwrap().name.text});
            send(s,tx,q)
        }).h(h))
    }
    body
}
pub(super) fn footer(d: &Dialog, h: f32) -> El {
    let e = d.editor.as_ref().unwrap();
    let script = e.data["action"] == "save";
    let pending = d.pending.is_some();
    let mut body = col().w_full().gap(6.).padding(12.);
    if let Some(error) = &d.error {
        body = body.child(label(error).wrap().color(color(theme::ERROR_TEXT)));
    } else if pending {
        body = body.child(
            buttons()
                .child(controls::activity_ring(14., color(theme::ACCENT), None))
                .child(label("Waiting for the host…")),
        );
    }
    body.child(
        buttons().key("wf-editor-actions")
            .children(script.then(||chrome_button("wf-try","Preview once",false,|s,tx|{
                let d=s.workflows.as_ref().unwrap();
                let e=d.editor.as_ref().unwrap();
                let target=d.target();
                let supplied=matches!(target,"input"|"fixture"|"repaired"|"clean");
                let q=json!({"action":"preview","program":"adhoc","target":if supplied{"input"}else{target},
                    "input":supplied.then_some(&d.input.text),"focus":if supplied{""}else{d.focus.text.as_str()},
                    "profile":if matches!(d.profile.as_str(),"Practice"|"Practice-High"){""}else{d.profile.as_str()},"owner":d.owner,
                    "source":e.source.text,"roles":e.data["roles"],"decisions":e.data["decisions"],"delta":!supplied && d.delta});
                send(s,tx,q)
            }).h(h).disabled(pending)))
            .child(chrome_button("flow-discard", "Discard", false, back).h(h).disabled(pending))
            .child(
                primary_button("flow-save", if e.data["existing"]==true && e.name.text.trim()!=e.data["name"] {"Save copy"}else{"Save"}, |s, tx| {
                    let d = s.workflows.as_ref().unwrap();
                    let q = d
                        .editor
                        .as_ref()
                        .unwrap()
                        .request(&d.catalog["config"]["revision"]);
                    send(s, tx, q)
                })
                .h(h).disabled(pending),
            ),
    )
}

fn execution_rules(mut body: El, e: &Editor, cfg: &V, h: f32) -> El {
    let p = &e.data["profile"];
    body=body.child(heading("Quota fallback")).child(label("Use another preset’s routes only when recent limits show exhaustion. Keep this profile’s limits and allowed providers. Review changes before starting.").wrap());
    let mut choices = buttons().child(toggle(
        "wf-strict",
        "Off",
        p["fallback"].is_null(),
        h,
        |e| e.data["profile"]["fallback"] = V::Null,
    ));
    for name in cfg["profiles"]
        .as_object()
        .into_iter()
        .flat_map(|m| m.keys())
        .filter(|name| *name != e.name.text.trim())
    {
        let key = name.clone();
        choices = choices.child(
            chrome_button(
                &format!("wf-alt-{name}"),
                name,
                p["fallback"] == *name,
                move |s, _| current(s).data["profile"]["fallback"] = json!(key),
            )
            .h(h),
        );
    }
    body = body.child(choices).child(heading("Phase overrides")).child(
        label("Phases count worker batches from 1. A fallback uses its own model and effort.")
            .wrap(),
    );
    for (phase, roles) in p["phases"].as_object().into_iter().flatten() {
        for (role, change) in roles.as_object().into_iter().flatten() {
            let k = phase.clone();
            let r = role.clone();
            body = body.child(
                buttons()
                    .child(
                        label(format!(
                            "{phase} · {role} · {} {}",
                            value(&change["model"]),
                            value(&change["effort"])
                        ))
                        .wrap(),
                    )
                    .child(controls::icon_button(
                        &format!("wf-remove-{phase}-{role}"),
                        "Remove override",
                        ActionIcon::Close,
                        h >= 44.,
                        move |s, _| {
                            let map = &mut current(s).data["profile"]["phases"][&k];
                            if let Some(obj) = map.as_object_mut() {
                                obj.remove(&r);
                            }
                        },
                    )),
            );
        }
    }
    let mut bar = buttons();
    for role in ROLES.into_iter().take(5) {
        bar = bar.child(
            chrome_button(
                &format!("wf-override-{role}"),
                role,
                e.override_role == role,
                move |s, _| current(s).override_role = role,
            )
            .h(h),
        );
    }
    body = body
        .child(bar)
        .child(
            form_field(&e.batch)
                .key("wf-batch")
                .label("Phase number")
                .placeholder("Phase number", color(theme::MUTED))
                .on_edit(|s: &mut State| &mut current(s).batch),
        )
        .child(
            form_field(&e.override_model)
                .key("wf-override-model")
                .label("Override model")
                .placeholder("Model, or leave unchanged", color(theme::MUTED))
                .on_edit(|s: &mut State| &mut current(s).override_model),
        );
    let mut effort = buttons();
    for level in ["default", "low", "medium", "high", "xhigh", "max"] {
        effort = effort.child(
            chrome_button(
                &format!("wf-override-{level}"),
                level,
                e.override_effort == level,
                move |s, _| current(s).override_effort = level,
            )
            .h(h),
        );
    }
    body.child(effort).child(
        chrome_button("wf-apply-override", "Set override", false, |s, _| {
            let e = current(s);
            let mut change = json!({});
            if e.override_effort != "default" {
                change["effort"] = json!(e.override_effort)
            }
            if !e.override_model.text.trim().is_empty() {
                change["model"] = json!(e.override_model.text.trim())
            }
            if let Ok(batch @ 1..=80) = e.batch.text.trim().parse::<u32>()
                && change != json!({})
            {
                e.data["profile"]["phases"][batch.to_string()][e.override_role] = change;
                s.workflows.as_mut().unwrap().error = None;
            } else {
                s.workflows.as_mut().unwrap().error =
                    Some("Choose a phase from 1 to 80 and a model or effort.".into())
            }
        })
        .h(h),
    )
}
fn routes(mut body: El, e: &Editor, cfg: &V, h: f32, native: bool) -> El {
    let p = &e.data["profile"];

    body = body.child(heading("Allowed providers"));
    body = policy(body, e, "allowed", &V::Null, h);
    let parents = cfg["profiles"]
        .as_object()
        .into_iter()
        .flat_map(|m| m.keys())
        .filter(|name| *name != e.name.text.trim())
        .collect::<Vec<_>>();
    if !parents.is_empty() {
        body=body.child(heading("Inherit role settings")).child(label("Choose a parent, then select Inherit for individual roles. Limits and allowed providers stay local.").wrap());
        let mut bar = buttons().child(toggle(
            "wf-parent-none",
            "None",
            p["extends"].is_null(),
            h,
            |e| e.data["profile"]["extends"] = V::Null,
        ));
        for name in parents {
            let parent = name.clone();
            bar = bar.child(
                chrome_button(
                    &format!("wf-parent-{name}"),
                    name,
                    p["extends"] == *name,
                    move |s, _| current(s).data["profile"]["extends"] = json!(parent),
                )
                .h(h),
            );
        }
        body = body.child(bar);
    }
    body = body.child(
        label(if native {"Review uses the first five roles. Feature and Epic can also use planner, builder and researcher. Check the exact assignments in the preview."}else{"Quick uses reviewer and auditor. Full uses all five roles."})
            .wrap(),
    );
    let count = if native { ROLES.len() } else { 5 };
    for (i, role) in ROLES.iter().copied().take(count).enumerate() {
        let route = &p["roles"][role];
        let mut providers = buttons();
        let inherited = p["extends"].is_string();
        if inherited || matches!(role, "planner" | "builder" | "researcher") {
            providers = providers.child(
                chrome_button(
                    &format!("wf-inherit-{role}"),
                    if inherited {
                        "Inherit"
                    } else {
                        "Follow reviewer"
                    },
                    route.is_null(),
                    move |s, _| {
                        if let Some(roles) = current(s).data["profile"]["roles"].as_object_mut() {
                            roles.remove(role);
                        }
                    },
                )
                .h(h),
            );
        }
        for provider in ["codex", "claude"] {
            providers = providers.child(
                chrome_button(
                    &format!("wf-{role}-{provider}"),
                    if provider == "codex" {
                        "Codex"
                    } else {
                        "Claude Code"
                    },
                    route["provider"] == provider,
                    move |s, _| {
                        let e = current(s);
                        if e.data["profile"]["roles"][role]["provider"] != provider {
                            e.data["profile"]["roles"][role] =
                                json!({"provider":provider,"effort":"high"});
                            e.models[i] = TextEdit::new("");
                        }
                    },
                )
                .h(h),
            );
        }
        let card = col()
            .w_full()
            .key(format!("wf-role-{role}"))
            .gap(6.)
            .child(divider())
            .child(heading(role))
            .child(providers);
        if route.is_null() {
            body = body.child(card);
            continue;
        }
        let permitted = p["allowed"]
            .as_array()
            .is_some_and(|list| list.contains(&route["provider"]));
        let mut efforts = buttons();
        for effort in ["low", "medium", "high", "xhigh", "max"] {
            if effort == "max" && route["provider"] != "claude" {
                continue;
            }
            efforts = efforts.child(
                chrome_button(
                    &format!("wf-{role}-{effort}"),
                    effort,
                    route["effort"] == effort,
                    move |s, _| current(s).data["profile"]["roles"][role]["effort"] = json!(effort),
                )
                .h(h),
            );
        }
        let card = card
            .children((!permitted).then(|| {
                label("This provider is disabled above. Allow it or change the assignment.")
                    .color(color(theme::ERROR_TEXT))
                    .wrap()
            }))
            .child(
                form_field(&e.models[i])
                    .key(format!("wf-model-{i}"))
                    .label(format!("{role} model"))
                    .placeholder("Model ID or opus-latest", color(theme::MUTED))
                    .h(h.max(34.))
                    .on_edit(move |s: &mut State| &mut current(s).models[i]),
            )
            .child(efforts);
        body = body.child(card);
        if i == 0 {
            if !e.models[0].text.trim().is_empty() {
                body = body.child(
                    chrome_button(
                        "wf-copy-route",
                        "Use reviewer settings for every role",
                        false,
                        move |s, _| {
                            let e = current(s);
                            let route = e.data["profile"]["roles"]["reviewer"].clone();
                            for (i, role) in ROLES.iter().take(count).enumerate().skip(1) {
                                e.data["profile"]["roles"][*role] = route.clone();
                                e.models[i] = TextEdit::new(&e.models[0].text)
                            }
                        },
                    )
                    .h(h),
                );
            }
        }
    }

    body
}
fn defaults(mut body: El, e: &Editor, cfg: &V, h: f32) -> El {
    let p = &e.data["profile"];

    let diverse = p["require_diversity"] == true;
    let copying = e.data["existing"] == true && e.data["name"] != e.name.text.trim();
    let default = !copying && e.data["default"] == true;
    body=body.child(buttons()
            .child(toggle("wf-diversity","Require a different auditor provider",diverse,h,move|e|e.data["profile"]["require_diversity"]=json!(!diverse)))
            .children((!copying).then(||toggle("wf-default","Server default",default,h,move|e|e.data["default"]=json!(!default)))))
            .child(label("Optionally set the default and allowed providers for one repository. Existing project restrictions remain in place unless explicitly reassigned here.").wrap())
            .child(form_field(&e.project).key("wf-project").label("Project default").placeholder("owner/repository",color(theme::MUTED)).on_edit(|s:&mut State|&mut current(s).project).on_input_change(|s:&mut State,_|current(s).data["project_allowed"]=V::Null));
    let repo = e.project.text.trim().to_lowercase();
    if !repo.is_empty() {
        let old = &cfg["projects"][&repo];
        let initial = if old["allowed"].is_array() {
            &old["allowed"]
        } else {
            &p["allowed"]
        };
        body = body.child(heading("Allowed for this repository"));
        if !old.is_null() {
            body = body.child(
                label(format!(
                    "Current default · {} · {}",
                    value(&old["default"]),
                    old["allowed"]
                ))
                .wrap(),
            );
        }
        body = policy(body, e, "project_allowed", initial, h);
    }

    for (project, rules) in cfg["projects"].as_object().into_iter().flatten() {
        if rules["default"] == e.data["name"] && !copying {
            body = body.child(
                label(format!(
                    "{} · {}",
                    project,
                    rules["allowed"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .map(value)
                        .collect::<Vec<_>>()
                        .join(", ")
                ))
                .wrap(),
            );
        }
    }

    body
}

fn limits(mut body: El, p: &V, h: f32, native: bool) -> El {
    body=body.child(heading("Per-run limits")).child(label(if native {
        "Checked reviews reserve up to 6 calls for Quick and 12 for Full at standard urgency. A Feature needs at least 6 calls. Epic shares its cap across research and children. Time limits apply per worker in Feature and Epic."
    }else{"Quick review needs 2 calls. Full review needs 11. Provider limits also apply to fallback routes."}).wrap());
    let total = ["calls", "feature_calls", "epic_calls"]
        .iter()
        .filter_map(|k| p[*k].as_i64())
        .max()
        .unwrap_or(1);
    for (field, title, step, max) in [
        ("calls", "Review or script calls", 1, 32),
        ("feature_calls", "Feature calls", 4, 256),
        ("epic_calls", "Epic + child calls", 16, 2048),
        ("parallel", "Parallel workers", 1, 6),
        ("seconds", "Time limit", 60, 3600),
        (
            "claude",
            "Claude Code calls",
            if total > 64 { 4 } else { 1 },
            total,
        ),
        (
            "codex",
            "Codex calls",
            if total > 64 { 4 } else { 1 },
            total,
        ),
    ] {
        if !native && matches!(field, "feature_calls" | "epic_calls") {
            continue;
        }
        let provider = matches!(field, "claude" | "codex");
        let min = if provider { 0 } else { 1 };
        let n = if provider {
            p["provider_calls"][field]
                .as_i64()
                .unwrap_or(total)
                .min(total)
        } else {
            p[field]
                .as_i64()
                .or_else(|| {
                    (field == "epic_calls")
                        .then(|| p["feature_calls"].as_i64())
                        .flatten()
                })
                .or_else(|| p["calls"].as_i64())
                .unwrap_or(1)
        };
        let amount = match field {
            "seconds" if n % 60 == 0 => format!("{} min", n / 60),
            "seconds" => format!("{n} s"),
            _ => n.to_string(),
        };
        let mut bar = row()
            .items_center()
            .gap(6.)
            .w_full()
            .child(label(title).wrap().grow(1.).min_w(0.));
        for (delta, caption, verb) in [(-step, "−", "Decrease"), (step, "+", "Increase")] {
            if delta > 0 {
                bar = bar.child(row().w(60.).justify_center().child(heading(&amount)))
            }
            let next = if field == "seconds" && delta > 0 && n == 1 {
                60
            } else {
                (n + delta).clamp(min, max)
            };
            bar = bar.child(
                chrome_button(
                    &format!("wf-{field}-{delta}"),
                    caption,
                    false,
                    move |s, _| {
                        let p = &mut current(s).data["profile"];
                        if provider {
                            p["provider_calls"][field] = json!(next)
                        } else {
                            p[field] = json!(next)
                        }
                    },
                )
                .disabled(next == n)
                .label(format!("{verb} {title}"))
                .min_w(h)
                .h(h),
            );
        }
        body = body.child(bar);
    }
    body
}
