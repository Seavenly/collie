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
enum Confirmation {
    Discard(String),
    Delete,
}

pub(super) struct Editor {
    section: Section,
    pub(super) origin: String,
    baseline: V,
    initial_input: String,
    pull: Option<String>,
    input: TextEdit,
    pub(super) profile: String,
    confirmation: Option<Confirmation>,
    name: TextEdit,
    project: TextEdit,
    source: TextEdit,
    contract: TextEdit,
    models: Vec<TextEdit>,
    pub(super) data: V,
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
        let mut editor = Self {
            baseline: V::Null,
            initial_input: String::new(),
            pull: None,
            input: TextEdit::new(""),
            profile: String::new(),
            origin: String::new(),
            confirmation: None,
            section: Section::Routes,
            name: TextEdit::new(value(&data["name"])),
            project: TextEdit::new(""),
            source: TextEdit::new(value(&data["source"])),
            contract: TextEdit::new(definitions::contract(&data)),
            models,
            data,
            batch: TextEdit::new("1"),
            override_role: "reviewer",
            override_model: TextEdit::new(""),
            override_effort: "default",
            versions: Vec::new(),
        };
        editor.baseline = editor.request(&V::Null);
        editor
    }
    pub(super) fn open(d: &Dialog, origin: &str, data: V) -> Self {
        let mut e = Self::from(data);
        e.origin = origin.into();
        if e.data["action"] == "save" {
            e.profile.clone_from(&d.profile);
            if !d.native.building() {
                if d.mode == Target::Pull && !d.target().is_empty() {
                    e.pull = Some(d.target().into());
                    e.input = TextEdit::new(&d.focus.text);
                } else if d.mode == Target::Input {
                    e.input = TextEdit::new(&d.input.text);
                }
            }
        }
        e.initial_input.clone_from(&e.input.text);
        e
    }

    pub(super) fn title(&self, compact: bool) -> &'static str {
        match (self.data["action"] == "save", compact) {
            (true, true) => "Program",
            (true, false) if self.data["existing"] == true => "Saved program",
            (true, false) => "New program",
            (false, true) => "Profile",
            (false, false) => "Execution profile",
        }
    }

    fn changed(&self) -> bool {
        self.input.text != self.initial_input
            || self.batch.text != "1"
            || !self.override_model.text.is_empty()
            || self.override_effort != "default"
            || self.request(&V::Null) != self.baseline
    }

    pub(super) fn disconnect(&mut self) {
        if matches!(self.confirmation, Some(Confirmation::Delete)) {
            self.confirmation = None;
        }
    }

    fn can_delete(&self) -> bool {
        self.data["action"] == "save"
            && self.data["existing"] == true
            && self.data["name"] == self.name.text
    }
    pub(super) fn confirming(&self) -> bool {
        self.confirmation.is_some()
    }
    pub(super) fn history(&mut self, v: V) {
        self.versions = v["versions"].as_array().cloned().unwrap_or_default();
    }
    fn public(&self) -> bool {
        self.data["manifest"].is_object()
    }

    fn contract(&self) -> Result<V, String> {
        let parsed: V =
            serde_json::from_str(&self.contract.text).map_err(|e| format!("Invalid JSON · {e}"))?;
        if parsed["manifest"]["api"] != 2
            || !parsed["roles"].is_array()
            || !parsed["decisions"].is_boolean()
            || parsed.as_object().is_none_or(|m| m.len() != 3)
        {
            return Err(
                "Include an API 2 manifest, a list of roles and a boolean decisions field."
                    .to_owned(),
            );
        }
        Ok(parsed)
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
            if self.public() {
                if let Ok(contract) = self.contract() {
                    for key in ["manifest", "roles", "decisions"] {
                        q[key] = contract[key].clone();
                    }
                } else {
                    // Keep an unfinished edit dirty even while the JSON is invalid.
                    q["manifest"] = json!(self.contract.text);
                }
            } else {
                q.as_object_mut().unwrap().remove("manifest");
            }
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
pub(super) fn leave(s: &mut State, tx: &mut Tx) {
    let d = s.workflows.as_mut().unwrap();
    if d.pending.is_some() {
        return;
    }
    let editor = d.editor.as_mut().unwrap();
    if editor.confirming() {
        keep(s, tx);
    } else if editor.changed() {
        editor.confirmation = Some(Confirmation::Discard(
            tx.focused().unwrap_or("flow-back").to_owned(),
        ));
        d.guard_approval(tx);
        tx.focus_when_shown("wf-keep", tx.by_keys());
    } else {
        discard(s, tx);
    }
}

fn keep(s: &mut State, tx: &mut Tx) {
    let d = s.workflows.as_mut().unwrap();
    d.approval_ready_at = None;
    if let Some(confirm) = current(s).confirmation.take() {
        let key = match confirm {
            Confirmation::Discard(origin) => origin,
            Confirmation::Delete => "wf-delete".into(),
        };
        restore_focus(s, tx, key);
    }
}

fn restore_focus(s: &State, tx: &mut Tx, key: String) {
    let d = s.workflows.as_ref().unwrap();
    if d.connection_changed(
        s.snapshot.connection_epoch,
        s.server_worker.as_ref(),
        &s.trails,
    ) {
        tx.focus_when_shown("flow-close", tx.by_keys());
        tx.scroll_to_instant("flow-scroll", 0., 0.);
    } else {
        tx.focus_when_shown(key.clone(), tx.by_keys());
        tx.scroll_center_unless_visible_in_instant("flow-scroll", key);
    }
}

fn request_delete(s: &mut State, tx: &mut Tx) {
    let d = s.workflows.as_mut().unwrap();
    if d.pending.is_none()
        && let Some(e) = &mut d.editor
    {
        e.confirmation = Some(Confirmation::Delete);
        d.guard_approval(tx);
        tx.focus_when_shown("wf-keep", tx.by_keys());
    }
}

fn delete(s: &mut State, tx: &mut Tx) {
    let d = s.workflows.as_mut().unwrap();
    let Some(e) = &mut d.editor else {
        return;
    };
    if d.pending.is_some()
        || d.approval_ready_at.is_some()
        || !matches!(e.confirmation, Some(Confirmation::Delete))
        || !e.can_delete()
    {
        return;
    }
    e.confirmation = None;
    let q =
        json!({"action":"delete","revision":d.catalog["config"]["revision"],"name":e.name.text});
    send(s, tx, q);
    tx.focus_when_shown("flow-back", tx.by_keys());
}

fn discard(s: &mut State, tx: &mut Tx) {
    let d = s.workflows.as_mut().unwrap();
    if d.pending.is_some() || d.approval_ready_at.is_some() {
        return;
    }
    if let Some(e) = d.editor.take() {
        d.error = None;
        restore_focus(s, tx, e.origin);
    }
}

pub(super) fn confirmation(
    s: &State,
    d: &Dialog,
    bounds: [f32; 4],
    h: f32,
    disconnected: bool,
) -> El {
    let e = d.editor.as_ref().unwrap();
    let deleting = matches!(e.confirmation, Some(Confirmation::Delete));
    let (title, cancel, action) = if deleting {
        (
            "Delete program?",
            "Cancel",
            crate::ui::danger_button("wf-delete-confirm", "Delete", delete)
                .disable_action_if(d.approval_ready_at.is_some()),
        )
    } else {
        (
            if e.data["action"] == "save" {
                "Discard program edits?"
            } else {
                "Discard profile edits?"
            },
            if disconnected {
                "Keep draft"
            } else {
                "Keep editing"
            },
            crate::ui::danger_button("wf-discard-confirm", "Discard", discard)
                .disable_action_if(d.approval_ready_at.is_some()),
        )
    };
    form_overlay("flow-overlay", bounds).padding(6.).child(
        controls::dialog("wf-discard-dialog", title, theme::CHROME)
            .modal_tx(true, keep)
            .w_full()
            .max_w(320.)
            .max_h((bounds[3] - 12.).max(0.))
            .padding(8.)
            .gap(8.)
            .child(heading(title))
            .children(deleting.then(|| {
                col()
                    .w_full()
                    .min_h(0.)
                    .shrink()
                    .scroll(ScrollSpec {
                        stick_bottom: false,
                    })
                    .gap(6.)
                    .child(device(s, &d.host))
                    .child(
                        label(format!(
                            "This removes {} and its revision history.",
                            e.name.text
                        ))
                        .wrap_anywhere(),
                    )
            }))
            .child(
                buttons()
                    .child(
                        chrome_button("wf-keep", cancel, false, keep)
                            .px(4.)
                            .h(h)
                            .grow(1.),
                    )
                    .child(action.px(6.).h(h)),
            ),
    )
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
                                editor.contract = TextEdit::new(definitions::contract(&revision));
                                for key in ["roles", "decisions", "version", "manifest"] {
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
        if e.public() {
            let instructions = if d.catalog["dynamic"] == true {
                "Save your changes, then open the program from Library to review its inputs and request approval."
            } else {
                "Copy this definition for use on a host that supports custom programs. Saving is unavailable here."
            };
            body = body
                .child(heading("Manifest and roles"))
                .child(label(instructions).wrap());
            match e.contract() {
                Ok(contract) => {
                    body = body.child(
                        label(definitions::permissions(&contract))
                            .key("wf-authority")
                            .wrap_anywhere(),
                    )
                }
                Err(reason) => {
                    body = body.child(
                        label(reason)
                            .key("wf-manifest-error")
                            .role("alert")
                            .color(color(theme::ERROR_TEXT))
                            .wrap_anywhere(),
                    )
                }
            }
            body = body
                .child(
                    auto_grow(
                        text_input(&e.contract, crate::ui::mono())
                            .key("wf-manifest")
                            .w_full()
                            .padding(8.)
                            .label("Definition manifest and roles")
                            .fill(color(theme::FIELD))
                            .color(color(theme::TEXT))
                            .on_edit(|s: &mut State| &mut current(s).contract),
                        5,
                        10,
                    )
                    .key("wf-manifest-container"),
                )
                .child(
                    buttons().child(heading("JavaScript").grow(1.)).child(
                        controls::icon_button(
                            "wf-copy-definition",
                            "Copy definition",
                            ActionIcon::Copy,
                            h >= 44.,
                            |s, tx| {
                                let editor = current(s);
                                if let Ok(mut public) = editor.contract() {
                                    public["source"] = json!(editor.source.text);
                                    let text = serde_json::to_string_pretty(&public).unwrap();
                                    crate::command_ui::navigation::copy_and_announce(
                                        tx,
                                        &text,
                                        "Definition copied",
                                    );
                                }
                            },
                        )
                        .disable_action_if(e.contract().is_err()),
                    ),
                );
        } else {
            let enabled = e.data["decisions"] == true;
            body = body.child(controls::settings_switch_row(
                "wf-decision",
                "Ask before verification",
                enabled,
                h,
                move |s, _| current(s).data["decisions"] = json!(!enabled),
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
            body = body.child(roles).child(
                label("JavaScript · ctx.agent, ctx.parallel, ctx.phase and ctx.input").wrap(),
            );
        }
        body = body.child(auto_grow(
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
        let mut tabs = controls::segmented_group("Profile sections").flex_wrap();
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
            Section::Routes => body = routes(body, e, d, h),
            Section::Limits => {
                body = limits(body, p, h, d.native.enabled, &d.catalog["reviewEstimates"])
            }
            Section::Rules => body = execution_rules(body, e, d, h),
            Section::Defaults => body = defaults(body, e, cfg, h),
        }
        body = top.child(body);
    }
    if script && !e.public() {
        let supplied = e.pull.is_none();
        let target = e
            .pull
            .as_ref()
            .map_or_else(|| "Text input".to_owned(), |pr| format!("Review {pr}"));
        let field = if supplied { "Input text" } else { "Focus" };
        body = body
            .child(divider())
            .child(heading("Run once"))
            .child(label(target).wrap_anywhere())
            .child(profile_choices(d, h, catalog::Profiles::Editor))
            .child(
                form_field(&e.input)
                    .key("wf-input")
                    .label(field)
                    .placeholder(
                        if supplied {
                            "Enter text"
                        } else {
                            "Optional focus"
                        },
                        color(theme::MUTED),
                    )
                    .min_h(h)
                    .on_edit(|s: &mut State| &mut current(s).input),
            );
    }
    if e.can_delete() {
        body = body.child(chrome_button("wf-delete", "Delete program", false, request_delete).h(h));
    }
    body
}
fn preview_program(s: &mut State, tx: &mut Tx) {
    let d = s.workflows.as_ref().unwrap();
    let e = d.editor.as_ref().unwrap();
    let supplied = e.pull.is_none();
    let q = json!({
        "action": "preview",
        "program": "adhoc",
        "target": e.pull.as_deref().unwrap_or("input"),
        "input": supplied.then_some(&e.input.text),
        "focus": if supplied { "" } else { e.input.text.as_str() },
        "profile": e.profile,
        "owner": d.owner,
        "source": e.source.text,
        "roles": e.data["roles"],
        "decisions": e.data["decisions"],
        "delta": !supplied && d.delta,
    });
    send(s, tx, q)
}

pub(super) fn discard_button(d: &Dialog, h: f32) -> El {
    chrome_button("flow-discard", "Discard", false, leave)
        .h(h)
        .disable_action_if(d.pending.is_some())
}

pub(super) fn footer(d: &Dialog, h: f32, short: bool) -> El {
    let e = d.editor.as_ref().unwrap();
    let script = e.data["action"] == "save";
    let pending = d.pending.is_some();
    let save = if e.data["existing"] == true && e.name.text.trim() != e.data["name"] {
        "Save copy"
    } else {
        "Save"
    };
    let mut body = col().w_full().gap(6.).padding(if short { 6. } else { 12. });
    if pending && !short {
        body = body.child(
            buttons()
                .child(controls::activity_ring(14., color(theme::ACCENT), None))
                .child(label("Waiting for the host…")),
        );
    }
    let mut actions = buttons().key("wf-editor-actions");
    if script && !e.public() {
        let title = if short { "Preview" } else { "Preview once" };
        actions = actions.child(
            chrome_button("wf-try", title, false, preview_program)
                .label("Preview once")
                .h(h)
                .disable_action_if(pending),
        );
    }
    if !short || !script {
        actions = actions.child(discard_button(d, h));
    }
    let save = primary_button("flow-save", save, |s, tx| {
        let d = s.workflows.as_ref().unwrap();
        let editor = d.editor.as_ref().unwrap();
        if editor.public() && (d.catalog["dynamic"] != true || editor.contract().is_err()) {
            return;
        }
        let q = editor.request(&d.catalog["config"]["revision"]);
        send(s, tx, q)
    })
    .h(h)
    .disable_action_if(
        pending
            || e.public()
                && (d.catalog["dynamic"] != true
                    || e.name.text.trim().is_empty()
                    || e.contract().is_err()
                    || e.source.text.trim().is_empty()),
    );
    body.child(actions.child(save).children((short && pending).then(|| {
        controls::activity_ring(14., color(theme::ACCENT), None).label("Waiting for the host")
    })))
}

fn profile_choice(d: &Dialog, h: f32, field: choices::Field, empty: &str) -> Option<El> {
    let e = d.editor.as_ref()?;
    let mut items = vec![("", empty)];
    items.extend(
        d.catalog["config"]["profiles"]
            .as_object()?
            .keys()
            .filter(|name| *name != e.name.text.trim())
            .map(|name| (name.as_str(), name.as_str())),
    );
    (items.len() > 1).then(|| field.control(d, h, items))
}

fn execution_rules(mut body: El, e: &Editor, d: &Dialog, h: f32) -> El {
    let p = &e.data["profile"];
    if let Some(picker) = profile_choice(d, h, choices::Field::Fallback, "Off") {
        body = body.child(heading("Quota fallback"))
        .child(label("Use another profile’s routes when quota runs out. Keep this profile’s limits and allowed providers.").wrap())
        .child(picker);
    }
    body = body.child(heading("Phase overrides")).child(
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
        .child(label("Phase number"))
        .child(
            form_field(&e.batch)
                .key("wf-batch")
                .label("Phase number")
                .placeholder("1 to 80", color(theme::MUTED))
                .on_edit(|s: &mut State| &mut current(s).batch),
        )
        .child(label("Override model"))
        .child(
            form_field(&e.override_model)
                .key("wf-override-model")
                .label("Override model")
                .placeholder("Unchanged", color(theme::MUTED))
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
fn routes(mut body: El, e: &Editor, d: &Dialog, h: f32) -> El {
    let native = d.native.enabled;
    let p = &e.data["profile"];

    body = body.child(heading("Allowed providers"));
    body = policy(body, e, "allowed", &V::Null, h);
    if let Some(picker) = profile_choice(d, h, choices::Field::Parent, "None") {
        body = body.child(heading("Inherit role settings"))
            .child(label("Choose a parent, then select Inherit for individual roles. Limits and allowed providers stay local.").wrap())
            .child(picker);
    }
    body = body.child(
        label(if native {"Review uses the first five roles. Feature and Epic can also use planner, builder and researcher. Check the exact assignments in the preview."}else{"Quick uses reviewer and auditor. Full uses all five roles."})
            .wrap(),
    );
    let count = if native { ROLES.len() } else { 5 };
    for (i, role) in ROLES.iter().copied().take(count).enumerate() {
        let route = &p["roles"][role];
        let provider_group = format!("wf-provider-{role}");
        let mut providers = controls::segmented_group(&format!("{role} provider")).flex_wrap();
        let inherited = p["extends"].is_string();
        if inherited || matches!(role, "planner" | "builder" | "researcher") {
            providers = providers.child(
                controls::segment(
                    &provider_group,
                    &format!("wf-inherit-{role}"),
                    if inherited {
                        "Inherit"
                    } else {
                        "Follow reviewer"
                    },
                    route.is_null(),
                    h >= 44.,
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
                controls::segment(
                    &provider_group,
                    &format!("wf-{role}-{provider}"),
                    if provider == "codex" {
                        "Codex"
                    } else {
                        "Claude Code"
                    },
                    route["provider"] == provider,
                    h >= 44.,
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
        let effort_group = format!("wf-effort-{role}");
        let mut efforts = controls::segmented_group(&format!("{role} effort")).flex_wrap();
        for effort in ["low", "medium", "high", "xhigh", "max"] {
            if effort == "max" && route["provider"] != "claude" {
                continue;
            }
            efforts = efforts.child(
                controls::segment(
                    &effort_group,
                    &format!("wf-{role}-{effort}"),
                    effort,
                    route["effort"] == effort,
                    h >= 44.,
                    move |s, _| current(s).data["profile"]["roles"][role]["effort"] = json!(effort),
                )
                .h(h),
            );
        }
        let card = card
            .children((!permitted).then(|| {
                label("This provider is disabled above. Allow it or change the assignment.")
                    .key(format!("wf-disabled-{role}"))
                    .color(color(theme::ERROR_TEXT))
                    .wrap()
            }))
            .child(label(format!("{role} model")).wrap())
            .child(
                form_field(&e.models[i])
                    .key(format!("wf-model-{i}"))
                    .label(format!("{role} model"))
                    .placeholder("Model ID or opus-latest", color(theme::MUTED))
                    .h(h.max(34.))
                    .on_edit(move |s: &mut State| &mut current(s).models[i]),
            )
            .child(label("Effort"))
            .child(efforts);
        body = body.child(card);
        if i == 0 && !e.models[0].text.trim().is_empty() {
            body = body.child(controls::settings_action(
                "wf-copy-route",
                "Use reviewer settings for every role",
                h,
                move |s, _| {
                    let e = current(s);
                    let route = e.data["profile"]["roles"]["reviewer"].clone();
                    for (i, role) in ROLES.iter().take(count).enumerate().skip(1) {
                        e.data["profile"]["roles"][*role] = route.clone();
                        e.models[i] = TextEdit::new(&e.models[0].text)
                    }
                },
            ));
        }
    }

    body
}
fn defaults(mut body: El, e: &Editor, cfg: &V, h: f32) -> El {
    let p = &e.data["profile"];

    let diverse = p["require_diversity"] == true;
    let copying = e.data["existing"] == true && e.data["name"] != e.name.text.trim();
    let default = !copying && e.data["default"] == true;
    body = body
        .child(controls::settings_switch_row("wf-diversity", "Require a different auditor provider", diverse, h,
            move |s,_| current(s).data["profile"]["require_diversity"] = json!(!diverse)))
        .children((!copying).then(|| controls::settings_switch_row("wf-default", "Server default", default, h,
            move |s,_| current(s).data["default"] = json!(!default))))
        .child(heading("Repository default"))
        .child(label("Optionally set the default and allowed providers for one repository. Existing restrictions stay in place unless you change them here.").wrap())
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

// The host supplies role counts. Only show the primary provider split when
// this draft has a concrete route for every role used by the estimate.
fn review_caps(p: &V, estimate: &V) -> Option<String> {
    let mut totals = std::collections::BTreeMap::new();
    for (role, amount) in estimate["roles"].as_object()? {
        let provider = p["roles"][role]["provider"].as_str()?;
        *totals.entry(provider).or_insert(0u64) += amount.as_u64()?;
    }
    let warnings = totals
        .into_iter()
        .filter_map(|(provider, calls)| {
            let cap = p["provider_calls"][provider].as_u64()?;
            (cap < calls).then(|| {
                format!(
                    "{} needs {calls} calls with a cap of {cap}",
                    provider_name(provider)
                )
            })
        })
        .collect::<Vec<_>>();
    (!warnings.is_empty()).then(|| warnings.join(". "))
}

fn limits(mut body: El, p: &V, h: f32, native: bool, estimates: &V) -> El {
    body = body.child(heading("Per-run limits"));
    if native {
        if let (Some(quick), Some(full)) = (
            estimates["quick"]["calls"].as_u64(),
            estimates["full"]["calls"].as_u64(),
        ) {
            body = body.child(label(format!("Standard checked reviews reserve up to {quick} calls for Quick and {full} for Full. Provider limits also apply.")).wrap());
            for (key, title) in [("quick", "Quick"), ("full", "Full")] {
                if let Some(shortfall) = review_caps(p, &estimates[key]) {
                    body = body
                        .child(heading(format!("{title} primary routes · {shortfall}.")).wrap());
                }
            }
            if let Some(limit) = p["calls"].as_u64().filter(|n| *n < full) {
                let depth = if limit < quick {
                    "Quick or Full"
                } else {
                    "Full"
                };
                body = body.child(heading(format!("{limit} calls cannot cover standard {depth}. Reduce scope or increase the limit.")).wrap());
            }
        } else {
            body = body.child(
                label(
                    "Preview the review to check required calls and provider limits on this host.",
                )
                .wrap(),
            );
        }
        body = body.child(label("A Feature needs at least 6 calls. Epic shares its cap across research and children. Time limits apply per worker in Feature and Epic.").wrap());
    } else {
        body = body.child(label("Quick review needs 2 calls. Full review needs 11. Provider limits also apply to fallback routes.").wrap());
    }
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
            .gap(4.)
            .radius(6.)
            .fill(color(theme::FIELD));
        for (delta, caption, verb) in [(-step, "−", "Decrease"), (step, "+", "Increase")] {
            if delta > 0 {
                bar = bar.child(row().w(52.).justify_center().child(heading(&amount)))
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
                .disable_action_if(next == n)
                .label(format!("{verb} {title}, currently {amount}"))
                .size(h, h),
            );
        }
        body = body.child(
            buttons()
                .key(format!("wf-limit-{field}"))
                .justify_between()
                .child(label(title).wrap())
                .child(bar),
        );
    }
    body
}

#[cfg(test)]
mod definition_tests {
    use super::*;

    #[test]
    fn definition_edits_preserve_the_public_contract() {
        let data = json!({"action":"save","name":"Old","existing":true,"source":"return 1;", "roles":["reviewer"],"decisions":false,
            "manifest":{"api":2,"output":"audit","capabilities":["read"]}});
        let mut e = Editor::from(data);
        e.name = TextEdit::new("New");
        e.source = TextEdit::new("return 2;");
        let mut contract = e.contract().unwrap();
        contract["manifest"]["capabilities"] = json!([]);
        e.contract = TextEdit::new(contract.to_string());
        let q = e.request(&json!(7));
        assert_eq!(q["source"], "return 2;");
        assert_eq!(q["manifest"], contract["manifest"]);
        assert_eq!(q["revision"], 7);
        assert_eq!(q["create"], true);
        e.contract = TextEdit::new("{}");
        assert!(e.changed() && e.contract().is_err());
    }

    #[test]
    fn v1_programs_never_acquire_a_manifest() {
        let e = Editor::from(
            json!({"action":"save","name":"Old","source":"return 1;","roles":["reviewer"],"manifest":null}),
        );
        assert!(!e.public());
        assert!(e.request(&V::Null).get("manifest").is_none());
    }
}
