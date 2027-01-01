//! The output contract selects the input form. A saved name never grants
//! access to a capability. Always preview the server's resolved definition.
use super::*;

pub(super) fn output(v: &V) -> &str {
    value(&v["manifest"]["output"])
}

pub(super) fn review(v: &V) -> bool {
    matches!(output(v), "audit" | "assessment")
        || v["manifest"].is_null() && matches!(value(&v["program"]), "quick" | "full")
}

pub(super) fn selected<'a>(d: &'a Dialog, name: &str) -> &'a V {
    d.catalog["config"]["programs"]
        .get(name)
        .unwrap_or(&d.catalog["definitions"][name])
}

fn kind(v: &V) -> Option<&'static str> {
    match output(v) {
        "audit" | "assessment" | "json" => Some("review"),
        "investigation" => Some("research"),
        "change" => Some("feature"),
        "delivery" => Some("epic"),
        _ => None,
    }
}

pub(super) fn action(name: &str, v: &V, h: f32) -> Option<El> {
    let kind = kind(v)?;
    let supplied = output(v) == "json";
    let name = name.to_owned();
    Some(controls::icon_button(
        &format!("wf-use-{name}"),
        &format!("Open {name} in Trails"),
        ActionIcon::Layers,
        h >= 44.,
        move |s, tx| {
            let d = s.workflows.as_mut().unwrap();
            if d.pending.is_some() {
                return;
            }
            d.native.kind = kind;
            if kind == "review" {
                if supplied {
                    d.input_program.clone_from(&name);
                    d.mode = Target::Input;
                } else {
                    d.program.clone_from(&name);
                    d.mode = Target::Pull;
                }
                d.native.program.clear();
            } else {
                d.native.program.clone_from(&name);
            }
            d.page = Page::Run;
            d.history = V::Null;
            d.error = None;
            tx.scroll_to_instant("flow-scroll", 0., 0.);
            tx.focus_when_shown(format!("flock-{kind}"), tx.by_keys());
        },
    ))
}

pub(super) fn presets(mut body: El, d: &Dialog, h: f32) -> El {
    let Some(definitions) = d.catalog["definitions"]
        .as_object()
        .filter(|m| !m.is_empty())
    else {
        return body;
    };
    let hint = if d.catalog["dynamic"] == true {
        "Inspect permissions and JavaScript, then give your copy a new name."
    } else {
        "Inspect or copy a definition. This host cannot save custom programs."
    };
    body = body
        .child(divider())
        .child(heading("Predefined trails"))
        .child(label(hint).wrap());
    for (name, v) in definitions {
        let title = match name.as_str() {
            "quick" => "Quick review",
            "full" => "Full review",
            "research" => "Research",
            "feature" => "Feature",
            "epic" => "Epic",
            _ => name,
        };
        let key = format!("wf-preset-{name}");
        let draft = json!({"action":"save","name":"","source":v["source"],"roles":v["roles"],"decisions":v["decisions"],"manifest":v["manifest"]});
        let origin = key.clone();
        body = body.child(controls::settings_link(
            &key,
            title,
            output(v),
            h,
            move |s, tx| edit(s, tx, &origin, draft.clone()),
        ));
    }
    body
}

pub(super) fn picker(body: El, d: &Dialog, h: f32) -> El {
    let current = d.native.kind;
    let mut options = vec![("", "Predefined")];
    for (name, v) in d.catalog["config"]["programs"]
        .as_object()
        .into_iter()
        .flatten()
    {
        if kind(v) == Some(current) {
            options.push((name.as_str(), name.as_str()))
        }
    }
    if options.len() == 1 && d.native.program.is_empty() {
        return body;
    }
    body.child(
        col()
            .key("wf-native-program")
            .w_full()
            .gap(6.)
            .child(heading("Program"))
            .child(choices::Field::Definition.control(d, h, options)),
    )
}

pub(super) fn roles(v: &V) -> &V {
    if v["declaredRoles"].is_array() {
        &v["declaredRoles"]
    } else {
        &v["roles"]
    }
}

pub(super) fn reconcile(d: &mut Dialog) {
    let programs = &d.catalog["config"]["programs"];
    if !d.native.program.is_empty() && kind(&programs[&d.native.program]) != Some(d.native.kind) {
        d.native.program.clear();
    }
    let p = &programs[&d.program];
    if !p["manifest"].is_null() && !review(p) && output(p) != "json" {
        d.program = "quick".to_owned();
    }
    let input = &programs[&d.input_program];
    if !input["manifest"].is_null() && output(input) != "json" {
        d.input_program.clear();
    }
}

pub(super) fn contract(v: &V) -> String {
    serde_json::to_string_pretty(
        &json!({"roles":roles(v),"manifest":v["manifest"],"decisions":v["decisions"]==true}),
    )
    .unwrap()
}

pub(super) fn permissions(v: &V) -> String {
    let requested = v["manifest"]["capabilities"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(V::as_str)
        .collect::<Vec<_>>();
    if requested.is_empty() {
        "No capabilities requested".into()
    } else {
        format!("Requested · {}", requested.join(", "))
    }
}

pub(super) fn preview(mut body: El, d: &Dialog, v: &V, h: f32) -> El {
    let def = if v["definition"]["manifest"].is_object() {
        &v["definition"]
    } else {
        v
    };
    if !def["manifest"].is_object() {
        return body;
    }
    let program = value(&v["program"]);
    let revision = v["program_version"]
        .as_u64()
        .or_else(|| v["definition"]["version"].as_u64())
        .map(|n| format!(" · v{n}"))
        .unwrap_or_default();
    body = body.child(
        col()
            .key("wf-definition")
            .gap(5.)
            .w_full()
            .child(heading(format!("{program}{revision} · {}", output(def))).wrap_anywhere())
            .child(label(permissions(def)).wrap_anywhere())
            .child(controls::settings_disclosure(
                "wf-source-toggle",
                "Program definition",
                d.show_source,
                h,
                |s, _| {
                    let d = s.workflows.as_mut().unwrap();
                    d.show_source = !d.show_source;
                },
            )),
    );
    for (name, steps) in [
        ("Steps", &v["strategy"]["steps"]),
        ("Child steps", &v["strategy"]["child"]["steps"]),
    ] {
        if let Some(items) = steps.as_array().filter(|a| !a.is_empty()) {
            let ops = items
                .iter()
                .filter_map(|step| step["op"].as_str())
                .collect::<Vec<_>>();
            let suffix = match ops.last().copied() {
                Some("plan") => " · stops after planning",
                Some("report") => " · stops at the report",
                Some("research") => " · stops after research",
                _ => "",
            };
            body =
                body.child(label(format!("{name} · {}{suffix}", ops.join(" → "))).wrap_anywhere());
        }
    }
    if d.show_source {
        let mut section = col()
            .key("wf-definition-body")
            .w_full()
            .gap(6.)
            .child(heading("Manifest and roles"))
            .child(code(&contract(def)).wrap_anywhere().selectable(true))
            .child(heading("JavaScript"))
            .child(code(value(&def["source"])).wrap_anywhere().selectable(true));
        if v["strategy"].is_object() {
            section = section.child(heading("Resolved steps")).child(
                code(&serde_json::to_string_pretty(&v["strategy"]).unwrap())
                    .wrap_anywhere()
                    .selectable(true),
            );
        }
        body = body.child(section);
    }
    body
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn form_selection_depends_on_the_output_contract() {
        for (output, form) in [
            ("audit", "review"),
            ("assessment", "review"),
            ("change", "feature"),
            ("delivery", "epic"),
            ("investigation", "research"),
        ] {
            let definition = json!({"program":"renamed","manifest":{"api":2,"output":output}});
            assert_eq!(kind(&definition), Some(form));
            assert_eq!(review(&definition), form == "review");
        }
        assert!(review(&json!({"program":"quick"})));
        assert!(!review(
            &json!({"program":"quick","manifest":{"output":"json"}})
        ));
    }

    #[test]
    fn reruns_and_copies_preserve_declared_roles_instead_of_effective_routes() {
        let v = json!({"program":"adhoc","manifest":{"api":2,"output":"investigation"},"roles":["reviewer"],"declaredRoles":["planner","researcher","critic"],"source":"return {};", "receipt":"prior"});
        let mut q = json!({});
        plan::copy_definition(&mut q, &v);
        assert_eq!(q["manifest"], v["manifest"]);
        assert_eq!(q["roles"], v["declaredRoles"]);
        assert!(q["receipt"].is_null());
    }
}
