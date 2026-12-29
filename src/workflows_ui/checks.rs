//! Desktop capture cases and connected workflow journeys.
use super::*;
pub(crate) fn attached(s: &State) -> bool {
    s.workflows
        .as_ref()
        .is_some_and(|d| d.catalog.is_object() && d.owner.is_some())
}

pub(crate) fn proof(s: &mut State, v: V) {
    let mut d = Dialog::new("fixture", s.snapshot.connection_epoch);
    if let Some(target) = v.get("launch") {
        d = Dialog::new(value(target), s.snapshot.connection_epoch);
        if target == "input" {
            d.mode = Target::Input
        }
        d.receive(v["catalog"].clone());
    } else if let Some(library) = v.get("library") {
        d.receive(library.clone());
        d.page = Page::Library;
    } else if let Some(result) = v.get("search") {
        d.page = Page::History;
        d.history = result.clone();
        d.totals = true;
        d.query = TextEdit::new("work");
        d.filter = "complete".into();
    } else if let Some(q) = v.get("edit") {
        d.catalog = json!({"config":v["config"]});
        let mut editor = editor::Editor::from(q.clone());
        editor.history(v);
        d.editor = Some(editor);
    } else {
        d.receive(v);
    }
    s.workflows = Some(d);
}

pub(crate) fn live_proof(
    rt: &mut rune::Runtime<State>,
    dir: &std::path::Path,
) -> anyhow::Result<()> {
    use crate::proof::{screenshot, step, tap, wait};
    use anyhow::{Context, ensure};
    let worker =
        collie::hq::Worker::from_environment(|| {})?.context("Proof needs disposable HQ")?;
    rt.update(move |s, tx| {
        s.hq_worker = Some(worker);
        open(s, tx);
    });
    let ready = |s: &State| {
        s.workflows
            .as_ref()
            .is_some_and(|d| d.pending.is_none() && d.catalog.is_object())
    };
    wait(rt, ready)?;
    ensure!(
        rt.state.workflows.as_ref().unwrap().target() == "fixture",
        "Expected practice review"
    );
    tap(rt, "wf-sample-clean")?;
    tap(rt, "wf-pr")?;
    ensure!(
        rt.state.workflows.as_ref().unwrap().target().is_empty(),
        "PR draft not empty"
    );
    tap(rt, "wf-library")?;
    screenshot(rt, &dir.join("library.png"))?;
    tap(rt, "flow-profile-new")?;
    tap(rt, "wf-name")?;
    rt.ime(rune::Ime::Commit("Trial".into()));
    step(rt);
    tap(rt, "wf-model-0")?;
    rt.ime(rune::Ime::Commit("sample".into()));
    step(rt);
    tap(rt, "wf-copy-route")?;
    rt.set_viewport((390., 780.), 1.);
    for _ in 0..4 {
        step(rt)
    }
    for title in ["Limits", "Overrides", "Defaults", "Roles"] {
        tap(rt, &format!("wf-section-{title}"))?;
        screenshot(rt, &dir.join(format!("edit-{title}.png")))?;
    }
    rt.set_viewport((1100., 780.), 1.);
    for _ in 0..4 {
        step(rt)
    }
    tap(rt, "flow-discard")?;
    wait(rt, ready)?;
    ensure!(
        rt.state.workflows.as_ref().unwrap().catalog["config"]["profiles"]["Trial"].is_null(),
        "Discard saved profile"
    );
    tap(rt, "wf-run")?;
    tap(rt, "wf-practice")?;
    ensure!(
        rt.state.workflows.as_ref().unwrap().target() == "clean",
        "Lost sample selection"
    );
    tap(rt, "wf-sample-fixture")?;
    tap(rt, "flow-profile-Practice-High")?;
    tap(rt, "flow-preview")?;
    wait(rt, |s| {
        ready(s) && s.workflows.as_ref().unwrap().detail["fixture"] == true
    })?;
    tap(rt, "flow-start")?;
    wait(rt, |s| {
        ready(s) && s.workflows.as_ref().unwrap().detail["state"] == "running"
    })?;
    tap(rt, "flow-stop")?;
    wait(rt, |s| {
        ready(s) && s.workflows.as_ref().unwrap().detail["state"] == "cancelled"
    })?;
    tap(rt, "flow-retry")?;
    wait(rt, |s| {
        ready(s) && s.workflows.as_ref().unwrap().detail["id"].is_null()
    })?;
    tap(rt, "flow-back")?;
    wait(rt, ready)?;
    ensure!(
        rt.state.workflows.as_ref().unwrap().detail["state"] == "cancelled",
        "Back from preview lost the cancelled run"
    );
    tap(rt, "flow-retry")?;
    wait(rt, |s| {
        ready(s) && s.workflows.as_ref().unwrap().detail["id"].is_null()
    })?;
    tap(rt, "flow-start")?;
    wait(rt, |s| {
        ready(s) && s.workflows.as_ref().unwrap().detail["id"].is_string()
    })?;
    let id = rt.state.workflows.as_ref().unwrap().detail["id"].clone();
    tap(rt, "flow-close")?;
    rt.update(|s, _| {
        s.hq_worker = None;
        s.snapshot.connection_epoch += 1;
    });
    std::thread::sleep(Duration::from_secs(3));
    let worker = collie::hq::Worker::from_environment(|| {})?.unwrap();
    rt.update(move |s, tx| {
        s.hq_worker = Some(worker);
        open(s, tx);
    });
    wait(rt, ready)?;
    wait(rt, |s| s.flow_watch.has_notice(&id))?;
    tap(rt, "flow-close")?;
    tap(rt, "flow-result")?;
    wait(rt, |s| {
        ready(s) && s.workflows.as_ref().unwrap().detail["id"] == id
    })?;
    ensure!(!rt.state.flow_watch.has_notice(&id), "Duplicate notice");
    tap(rt, "flow-back")?;
    wait(rt, ready)?;
    tap(rt, "wf-history-open")?;
    wait(rt, |s| {
        ready(s) && s.workflows.as_ref().unwrap().history.is_object()
    })?;
    tap(rt, "wf-query")?;
    rt.ime(rune::Ime::Commit(value(&id)[..8].into()));
    step(rt);
    rt.key(rune::Key::Enter.into());
    step(rt);
    wait(rt, |s| {
        ready(s)
            && s.workflows.as_ref().unwrap().history["matches"]
                .as_array()
                .is_some_and(|r| r.len() == 1 && r[0]["id"] == id)
    })?;
    tap(rt, "wf-filter-complete")?;
    wait(rt, ready)?;
    tap(rt, &format!("flow-{id}"))?;
    wait(rt, |s| {
        ready(s) && s.workflows.as_ref().unwrap().detail["state"] == "complete"
    })?;
    tap(rt, "flow-back")?;
    let d = rt.state.workflows.as_ref().unwrap();
    ensure!(
        d.filter == "complete"
            && d.query.text == value(&id)[..8]
            && d.history.is_object()
            && d.detail.is_null(),
        "Lost history on Back"
    );
    tap(rt, &format!("flow-{id}"))?;
    wait(rt, |s| {
        ready(s) && s.workflows.as_ref().unwrap().detail["state"] == "complete"
    })?;
    let result = &rt.state.workflows.as_ref().unwrap().detail;
    ensure!(
        result["profile"] == "Practice-High" && result["retry_of"].is_string(),
        "Rerun identity lost"
    );
    tap(rt, "flow-location-findings-0")?;
    for width in [1100, 390] {
        rt.set_viewport((width as f32, 780.), 1.);
        for _ in 0..4 {
            step(rt)
        }
        screenshot(rt, &dir.join(format!("connected-{width}.png")))?;
    }
    tap(rt, "flow-trail")?;
    wait(rt, |s| {
        s.trails
            .trace
            .as_ref()
            .is_some_and(|t| t.run.id == id && !t.nodes.is_empty())
    })?;
    let worker = rt.state.hq_worker.as_ref().unwrap();
    let rich = worker.supports_trails(worker.primary_server());
    ensure!(
        rt.state.trails.trace.as_ref().unwrap().legacy != rich,
        "Expected host-appropriate history"
    );
    screenshot(
        rt,
        &dir.join(if rich {
            "connected-trail.png"
        } else {
            "legacy-trail.png"
        }),
    )?;
    Ok(())
}

pub(crate) fn author_proof(
    rt: &mut rune::Runtime<State>,
    dir: &std::path::Path,
) -> anyhow::Result<()> {
    use crate::proof::{screenshot, step, tap, wait};
    use anyhow::ensure;
    let owner = rt.state.workflows.as_ref().unwrap().owner.clone().unwrap();
    let source = "ctx.artifact('scope',ctx.input.data); return 'Ready';";
    let proposal = std::env::var("COLLIE_CHAT_WORKFLOW_PROOF")?;
    // The provider staged this draft through the same tracked CLI as a real
    // conversation. No model calls or GitHub access are needed to approve it.
    tap(rt, "flow-close")?;
    wait(rt, |s| {
        crate::chat::agent(s)
            .and_then(|a| a.workflow.as_ref())
            .is_some_and(|p| p.id == proposal)
    })?;
    tap(rt, "chat-workflow")?;
    let bottom = |rt: &mut rune::Runtime<State>| {
        rt.update(|_, tx| tx.scroll_to_bottom_instant("flow-scroll"));
        step(rt);
    };

    wait(rt, |s| {
        s.workflows.as_ref().unwrap().detail["receipt"].is_string()
    })?;
    ensure!(rt.state.workflows.as_ref().unwrap().detail["proposal"] == proposal);
    let original = rt.state.workflows.as_ref().unwrap().detail.clone();
    ensure!(original["profile"] == "Demo");
    tap(rt, "wf-route-Alternate")?;
    wait(rt, |s| {
        s.workflows.as_ref().unwrap().detail["profile"] == "Alternate"
    })?;
    let updated = &rt.state.workflows.as_ref().unwrap().detail;
    ensure!(
        updated["receipt"] != original["receipt"]
            && updated["expires"] == original["expires"]
            && updated["source"] == source
            && updated["calls"] == 1
            && updated["routes"]["reviewer"]["effort"] == "low",
        "Unexpected proposal after changing profile"
    );
    screenshot(rt, &dir.join("workflow-preview.png"))?;
    bottom(rt);
    tap(rt, "flow-start")?;
    wait(rt, |s| {
        s.workflows.as_ref().unwrap().detail["state"] == "complete"
    })?;
    let run = &rt.state.workflows.as_ref().unwrap().detail;
    ensure!(run["owner"] == owner && run["artifacts"]["scope"] == "Demo input");
    bottom(rt);
    tap(rt, "wf-save-run")?;
    rt.update(|_, tx| tx.scroll_to_instant("flow-scroll", 0., 0.));
    step(rt);
    tap(rt, "wf-name")?;
    rt.ime(rune::Ime::Commit("Example".into()));
    step(rt);
    bottom(rt);
    tap(rt, "flow-save")?;
    wait(rt, |s| {
        s.workflows.as_ref().unwrap().catalog["config"]["programs"]["Example"]["source"] == source
    })?;
    let top = |rt: &mut rune::Runtime<State>| {
        rt.update(|_, tx| tx.scroll_to_instant("flow-scroll", 0., 0.));
        step(rt)
    };
    top(rt);
    tap(rt, "wf-library")?;
    tap(rt, "flow-edit-profiles-Alternate")?;
    tap(rt, "wf-section-Limits")?;
    tap(rt, "wf-calls-1")?;
    tap(rt, "flow-save")?;
    wait(rt, |s| {
        s.workflows.as_ref().unwrap().catalog["config"]["profiles"]["Alternate"]["calls"] == 2
    })?;
    top(rt);
    tap(rt, "wf-run")?;
    tap(rt, "wf-text")?;
    ensure!(
        rt.state
            .workflows
            .as_ref()
            .unwrap()
            .input_program
            .is_empty(),
        "A program was selected implicitly"
    );
    tap(rt, "flow-program-Example")?;
    tap(rt, "flow-focus")?;
    rt.ime(rune::Ime::Commit("Second input".into()));
    step(rt);
    tap(rt, "flow-profile-Alternate")?;
    bottom(rt);
    tap(rt, "flow-preview")?;
    wait(rt, |s| {
        s.workflows.as_ref().unwrap().detail["program"] == "Example"
    })?;
    let preview = &rt.state.workflows.as_ref().unwrap().detail;
    ensure!(
        preview["input"] == "Second input"
            && preview["program_version"] == 1
            && preview["profile"] == "Alternate"
            && preview["calls"] == 2
            && preview["source"] == source
            && preview["proposal"].is_null()
            && preview["owner"] == owner,
        "Saved program lost revision, profile, owner or input"
    );
    top(rt);
    screenshot(rt, &dir.join("workflow-saved-preview.png"))?;
    Ok(())
}

// Enter through a real cross-workspace link and return to the exact same
// run through its action surface. Cover both narrow pane navigation and
// desktop tab reachability without seeding a second, synthetic timeline.
fn trace_proof(
    rt: &mut rune::Runtime<State>,
    dir: &std::path::Path,
    kind: &str,
    id: &str,
) -> anyhow::Result<()> {
    use crate::proof::{android_back, screenshot, step, tap, visible_controls, wait};
    use anyhow::{Context, ensure};

    wait(rt, |s| {
        s.trails.open
            && s.trails
                .trace
                .as_ref()
                .is_some_and(|trace| trace.run.id == id && !trace.nodes.is_empty())
    })
    .with_context(|| format!("Missing {kind} execution for {id}"))?;
    let trace = rt.state.trails.trace.as_ref().unwrap();
    ensure!(
        !trace.legacy && trace.run.kind == kind,
        "Unexpected execution for {id}"
    );
    if kind != "review" {
        ensure!(trace.run.state == "waiting", "Expected a gated {kind}");
    }

    let active = format!("trail-node-{}", trace.focus().unwrap().key);
    let tabs = [
        "workspace-command",
        "show-trails",
        "show-today",
        "show-review",
        "show-epic",
    ];
    let name = if kind == "feature" {
        "trails".to_owned()
    } else {
        format!("trails-{kind}")
    };
    for width in [390, 256, 1100] {
        rt.set_viewport((width as f32, 780.), 1.);
        for _ in 0..16 {
            step(rt);
        }
        if width < 720 {
            visible_controls(rt, &["trail-runs", "trail-execution", "trail-details"])?;
            tap(rt, "trail-execution")?;
        } else {
            visible_controls(rt, &tabs)?;
        }
        visible_controls(rt, &["trail-actions", &active])?;
        screenshot(rt, &dir.join(format!("{name}-{width}.png")))?;
        if kind == "feature" && width == 256 {
            tap(rt, "mobile-sessions")?;
            for _ in 0..16 {
                step(rt);
            }
            visible_controls(rt, &tabs)?;
            screenshot(rt, &dir.join("trails-drawer-256.png"))?;
            android_back(rt);
            ensure!(rt.state.compact_drawer.is_none() && rt.state.trails.open);
            tap(rt, "trail-details")?;
            android_back(rt);
            ensure!(
                rt.state.trails.open,
                "Back from the inspector must stay in Trails"
            );
            visible_controls(rt, &["trail-actions"])?;
            rt.set_viewport((664., 800.), 1.);
            rt.set_display_features([rune::DisplayFeature::hinge(
                [320., 0., 24., 800.],
                rune::DisplayFeatureOrientation::Vertical,
                rune::DisplayFeatureState::Flat,
            )]);
            for _ in 0..12 {
                step(rt);
            }
            tap(rt, "trail-runs")?;
            tap(rt, "trails-query")?;
            rt.set_keyboard_inset(340.);
            for _ in 0..12 {
                step(rt);
            }
            let query = rt
                .presented("trails-query")
                .context("Missing folded search")?
                .0;
            ensure!(
                query[0] + query[2] <= 320.5
                    && query[1] + query[3] <= 460.5
                    && crate::proof::focused(rt, "trails-query"),
                "Folded search crossed hinge or lost focus {query:?}"
            );
            visible_controls(
                rt,
                &[
                    "trail-runs",
                    "trail-execution",
                    "trail-details",
                    "trail-new",
                    "trails-query",
                ],
            )?;
            screenshot(rt, &dir.join("trails-folded-search.png"))?;
            rt.set_keyboard_inset(0.);
            rt.set_display_features([]);
            step(rt);
            tap(rt, "trail-execution")?;
        }
    }
    if kind == "feature" {
        let selected = rt.state.snapshot.selected.clone();
        rt.key(crate::proof::app_chord('b'));
        step(rt);
        ensure!(
            !rt.state.trails.open,
            "The Flock shortcut must leave Trails"
        );
        rt.key(crate::proof::app_chord('j'));
        step(rt);
        ensure!(
            rt.state.trails.open
                && rt.state.snapshot.selected == selected
                && rt
                    .state
                    .trails
                    .trace
                    .as_ref()
                    .is_some_and(|t| t.run.id == id),
            "Returning to Trails should retain the selected run and terminal"
        );
    }
    let step_key = rt
        .state
        .trails
        .trace
        .as_ref()
        .and_then(|trace| {
            trace.nodes.iter().find(|n| match kind {
                "epic" => !n.child.is_empty(),
                "feature" => n.kind == "decision" && n.evidence,
                _ => n.role == "reviewer" && n.evidence,
            })
        })
        .with_context(|| format!("Missing inspectable {kind} step"))?
        .key
        .clone();
    let key = format!("trail-node-{step_key}");
    rt.update(|_, tx| tx.scroll_center_in_instant("trail-graph", key.clone()));
    for _ in 0..8 {
        step(rt);
    }
    tap(rt, &key)?;
    if kind == "review" {
        rt.set_viewport((1440., 900.), 1.);
        for _ in 0..12 {
            step(rt);
        }
        tap(rt, "trail-toggle-runs")?;
        for _ in 0..12 {
            step(rt);
        }
        visible_controls(rt, &[&key, "trail-resize", "trail-toggle-details"])?;
        rt.update(|_, tx| tx.focus("trail-graph", true));
        step(rt);
        rt.key(rune::Key::Down.into());
        step(rt);
        ensure!(
            crate::trails_ui::resume(&rt.state)["location"]["node"] != step_key,
            "Review map did not move to the next worker"
        );
        rt.key(rune::Key::Up.into());
        step(rt);
        ensure!(
            crate::trails_ui::resume(&rt.state)["location"]["node"] == step_key,
            "Review map lost the selected worker"
        );
        screenshot(rt, &dir.join("trails-parallel.png"))?;
        tap(rt, "trail-toggle-details")?;
        for _ in 0..12 {
            step(rt);
        }
        visible_controls(rt, &[&key])?;
        screenshot(rt, &dir.join("trails-map.png"))?;
        tap(rt, "trail-toggle-details")?;
        tap(rt, "trail-toggle-runs")?;
        rt.set_viewport((1100., 780.), 1.);
        for _ in 0..12 {
            step(rt);
        }
    }
    if kind == "epic" {
        rt.update(|_, tx| tx.scroll_into_view_in("trail-inspector", "trail-child"));
        for _ in 0..16 {
            step(rt);
        }
        tap(rt, "trail-child")?;
        wait(rt, |s| {
            s.trails.trace.as_ref().is_some_and(|t| t.run.parent == id)
        })?;
        screenshot(rt, &dir.join("trails-child.png"))?;
        tap(rt, "trail-up")?;
        wait(rt, |s| {
            s.trails.trace.as_ref().is_some_and(|t| t.run.id == id)
        })?;
        ensure!(
            rt.find("trail-child").is_some(),
            "Back lost the parent story"
        );
    } else {
        rt.update(|_, tx| tx.scroll_into_view_in("trail-inspector", "trail-evidence"));
        for _ in 0..16 {
            step(rt);
        }
        tap(rt, "trail-evidence")?;
        wait(rt, |s| s.trails.has_evidence())?;
        tap(rt, "trail-linear")?;
        for _ in 0..8 {
            step(rt);
        }
        screenshot(rt, &dir.join(format!("trails-{kind}-evidence.png")))?;
        tap(rt, "trail-linear")?;
        tap(rt, "trail-live")?;
    }
    tap(rt, "trail-actions")?;
    wait(rt, |s| {
        s.workflows.as_ref().is_some_and(|d| {
            d.error.is_some()
                || d.pending.is_none()
                    && d.open_id.is_none()
                    && (d.detail["id"] == id || d.native.data["id"] == id)
        })
    })?;
    let d = rt.state.workflows.as_ref().unwrap();
    ensure!(
        d.error.is_none(),
        "Opening actions for {id} failed: {:?}",
        d.error
    );
    Ok(())
}

pub(crate) fn flock_proof(
    rt: &mut rune::Runtime<State>,
    dir: &std::path::Path,
    input: &str,
) -> anyhow::Result<()> {
    use crate::proof::{screenshot, step, wait};
    let tap = |rt: &mut rune::Runtime<State>, key: &str| -> anyhow::Result<()> {
        step(rt);
        rt.update(|_, tx| tx.scroll_into_view_in("flow-scroll", key));
        for _ in 0..16 {
            step(rt)
        }
        eprintln!("Trails proof · {key}");
        crate::proof::tap(rt, key)
    };
    use anyhow::{Context, ensure};
    let plans: V = serde_json::from_str(input)?;
    activity::verify_notices();
    let worker = collie::hq::Worker::from_environment(|| {})?.context("Missing test HQ")?;
    rt.update(move |s, _| {
        s.hq_worker = Some(worker);
    });
    wait(rt, |s| {
        s.hq_worker
            .as_ref()
            .is_some_and(|w| w.supports_flock(w.primary_server()))
    })
    .context("Task host did not advertise native workflows")?;
    rt.update(open);
    let ready = |s: &State| {
        s.workflows
            .as_ref()
            .is_some_and(|d| d.pending.is_none() && d.catalog.is_object())
    };
    wait(rt, ready)?;
    let capture = |rt: &mut rune::Runtime<State>, name: &str| -> anyhow::Result<()> {
        for width in [390, 1100] {
            rt.set_viewport((width as f32, 780.), 1.);
            rt.update(|_, tx| tx.scroll_to_instant("flow-scroll", 0., 0.));
            for _ in 0..5 {
                step(rt)
            }
            screenshot(rt, &dir.join(format!("{name}-{width}.png")))?;
        }
        Ok(())
    };
    let response = |rt: &mut rune::Runtime<State>, state: &str| -> anyhow::Result<()> {
        wait(rt, |s| {
            s.workflows.as_ref().is_some_and(|d| {
                d.error.is_some()
                    || d.pending.is_none()
                        && if state == "approval" {
                            d.native.approval()
                        } else {
                            d.native.data["state"] == state || d.native.data["state"] == "failed"
                        }
            })
        })?;
        let d = rt.state.workflows.as_ref().unwrap();
        ensure!(
            d.error.is_none() && d.native.data["state"] != "failed",
            "Trails {state} failed {:?} {}",
            d.error,
            d.native.data["error"]
        );
        Ok(())
    };
    if plans["wave"].is_object() {
        tap(rt, "flock-epic")?;
        let wave = plans["wave"].clone();
        rt.update(move |s, _| s.workflows.as_mut().unwrap().native.fixture(wave));
        tap(rt, "flow-profile-Work")?;
        tap(rt, "flock-preview")?;
        response(rt, "approval")?;
        capture(rt, "epic-approval")?;
        tap(rt, "flock-approve")?;
        response(rt, "waiting")?;
        capture(rt, "wave-approval")?;
        tap(rt, "flock-wave-start")?;
        response(rt, "waiting")?;
        capture(rt, "wave-result")?;
        let wave_id = rt.state.workflows.as_ref().unwrap().native.data["id"].clone();
        tap(rt, "flock-child-DEMO-11")?;
        response(rt, "complete")?;
        capture(rt, "wave-child")?;
        tap(rt, "flow-close")?;
        let reader = rt.state.hq_worker.as_ref().unwrap().epic(|| {})?;
        rt.update(move |s, tx| {
            s.epic.replace_reader(Some(reader));
            s.show_epic_at("DEMO-10", tx);
        });
        for _ in 0..250 {
            step(rt);
            if rt.find("epic-flock").is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        screenshot(rt, &dir.join("epic-workspace.png"))?;
        crate::proof::tap(rt, "epic-flock")?;
        trace_proof(rt, dir, "epic", value(&wave_id))?;
        response(rt, "waiting")?;
        ensure!(rt.state.workflows.as_ref().unwrap().native.data["epic"] == "DEMO-10");
        let id = rt.state.workflows.as_ref().unwrap().native.data["id"].clone();
        tap(rt, "flow-close")?;
        let request =
            collie::hq::flock::parse("/trail-epic demo-10 --finish", "/another-checkout")?;
        rt.update(move |s, tx| launch(s, tx, "task", "/another-checkout", request));
        response(rt, "waiting")?;
        ensure!(rt.state.workflows.as_ref().unwrap().native.data["id"] == id);
        ensure!(
            rt.find("flock-finish-confirm").is_some(),
            "Reopening must require confirmation"
        );
        capture(rt, "finish")?;
        return Ok(());
    }
    if let Some(target) = plans["review"].as_str() {
        rt.update(|s, _| {
            let d = s.workflows.as_mut().unwrap();
            d.repo = TextEdit::new(target);
            d.native.repo = TextEdit::new(value(&plans["checkout"]));
        });
        tap(rt, "wf-pr")?;
        tap(rt, "flow-program-full")?;
        tap(rt, "flock-review-more")?;
        tap(rt, "flock-option-prepare_draft")?;
        capture(rt, "review")?;
        tap(rt, "flow-preview")?;
        wait(rt, ready)?;
        let preview = &rt.state.workflows.as_ref().unwrap().detail;
        ensure!(
            preview["profile"] == "Work" && preview["target"] == "demo/engine#7",
            "Resolve the task checkout and its project profile"
        );
        capture(rt, "review-plan")?;
        tap(rt, "flow-start")?;
        wait(rt, |s| {
            s.workflows.as_ref().is_some_and(|d| {
                d.error.is_some()
                    || d.detail["state"] == "complete"
                    || d.detail["state"] == "incomplete"
            })
        })?;
        capture(rt, "review-result")?;
        let id = rt.state.workflows.as_ref().unwrap().detail["id"].clone();
        tap(rt, "flow-trail")?;
        trace_proof(rt, dir, "review", value(&id))?;
        tap(rt, "flock-report")?;
        wait(rt, ready)?;
        capture(rt, "findings")?;
        let report = &rt.state.workflows.as_ref().unwrap().native.data;
        let i = report["findings"]
            .as_array()
            .context("Missing findings")?
            .iter()
            .position(|f| f["id"] == "access")
            .context("Missing contested finding")?;
        tap(rt, &format!("flock-restore-{i}"))?;
        wait(rt, ready)?;
        tap(rt, "flock-draft")?;
        response(rt, "approval")?;
        capture(rt, "pending")?;
        tap(rt, "flock-approve")?;
        response(rt, "pending")?;
        return capture(rt, "posted");
    }
    tap(rt, "flow-close")?;
    let help = collie::hq::flock::parse("/trails help", "")?;
    rt.update(move |s, tx| launch(s, tx, "task", "", help));
    wait(rt, ready)?;
    capture(rt, "help-review")?;
    tap(rt, "flock-epic")?;
    capture(rt, "help-epic")?;
    tap(rt, "flock-feature")?;
    capture(rt, "help-feature")?;
    tap(rt, "flock-copy-example")?;
    tap(rt, "flock-hide-help")?;
    tap(rt, "flow-close")?;
    rt.update(open);
    wait(rt, ready)?;
    tap(rt, "wf-library")?;
    tap(rt, "flow-profile-new")?;
    tap(rt, "wf-name")?;
    rt.ime(rune::Ime::Commit("Personal".into()));
    step(rt);
    tap(rt, "wf-allowed-claude")?;
    tap(rt, "wf-allowed-codex")?;
    tap(rt, "wf-reviewer-claude")?;
    tap(rt, "wf-model-0")?;
    rt.ime(rune::Ime::Commit("fixture-personal".into()));
    step(rt);
    tap(rt, "wf-reviewer-medium")?;
    tap(rt, "wf-copy-route")?;
    tap(rt, "wf-inherit-builder")?;
    tap(rt, "flow-save")?;
    wait(rt, ready)?;
    let profiles = &rt.state.workflows.as_ref().unwrap().catalog["config"]["profiles"];
    ensure!(profiles["Work"]["roles"]["reviewer"]["provider"] == "codex");
    ensure!(profiles["Personal"]["roles"]["builder"].is_null());
    ensure!(
        profiles["Personal"]["roles"]["planner"]
            == json!({"provider":"claude","model":"fixture-personal","effort":"medium"})
    );
    capture(rt, "profiles")?;
    tap(rt, "wf-run")?;
    tap(rt, "flock-feature")?;
    let mut feature = plans[0].clone();
    feature["context"] = json!(["missing.md"]);
    feature["exclusions"] = json!(["Keep the interface"]);
    rt.update(move |s, _| s.workflows.as_mut().unwrap().native.fixture(feature));
    step(rt);
    tap(rt, "flow-profile-Personal")?;
    tap(rt, "flock-preview")?;
    wait(rt, |s| {
        s.workflows
            .as_ref()
            .is_some_and(|d| d.error.as_deref().is_some_and(|e| e.contains("missing.md")))
    })?;
    rt.update(|s, _| s.workflows.as_mut().unwrap().native.clear_context());
    tap(rt, "flock-field-context")?;
    rt.ime(rune::Ime::Commit("answer.txt".into()));
    step(rt);
    screenshot(rt, &dir.join("corrected-context.png"))?;
    tap(rt, "flock-preview")?;
    response(rt, "approval")?;
    let personal = &rt.state.workflows.as_ref().unwrap().native.data;
    ensure!(
        personal["execution"]["roles"]["builder"]["model"] == "fixture-personal",
        "Builder should follow reviewer"
    );
    ensure!(
        personal["brief"]["context"]
            .as_array()
            .is_some_and(|a| a.len() == 1)
    );
    ensure!(
        personal["brief"]["exclusions"]
            .to_string()
            .contains("Keep the interface")
    );
    capture(rt, "personal")?;
    tap(rt, "flow-back")?;
    rt.update(|s, _| s.workflows.as_mut().unwrap().native.clear_context());
    tap(rt, "flow-profile-Work")?;
    capture(rt, "feature")?;
    tap(rt, "flock-preview")?;
    response(rt, "approval")?;
    ensure!(rt.state.workflows.as_ref().unwrap().native.data["brief"]["context"] == json!([]));
    capture(rt, "approval")?;
    rt.update(|s, _| s.workflows.as_mut().unwrap().deadline = Some(Instant::now()));
    wait(rt, |s| s.workflows.as_ref().is_some_and(|d| d.expired))?;
    capture(rt, "expired")?;
    ensure!(
        rt.find("flock-approve").is_none(),
        "Expired approval remained available"
    );
    tap(rt, "flock-expired-back")?;
    wait(rt, ready)?;
    tap(rt, "flock-preview")?;
    response(rt, "approval")?;
    tap(rt, "flock-approve")?;
    response(rt, "waiting")?;
    capture(rt, "plan")?;
    let id = rt.state.workflows.as_ref().unwrap().native.data["id"].clone();
    tap(rt, "flow-trail")?;
    trace_proof(rt, dir, "feature", value(&id))?;
    tap(rt, "flock-approve")?;
    response(rt, "complete")?;
    capture(rt, "result")?;
    tap(rt, "flock-details")?;
    tap(rt, "flock-copy-id")?;
    capture(rt, "details")?;
    let id = rt.state.workflows.as_ref().unwrap().native.data["id"].clone();
    tap(rt, "flow-close")?;
    rt.update(|s, tx| open(s, tx));
    wait(rt, ready)?;
    step(rt);
    tap(rt, &format!("flock-run-{}", value(&id)))?;
    response(rt, "complete")?;
    tap(rt, "flow-back")?;
    tap(rt, "flock-epic")?;
    let epic = plans[1].clone();
    rt.update(move |s, _| s.workflows.as_mut().unwrap().native.fixture(epic));
    step(rt);
    capture(rt, "epic")?;
    tap(rt, "flock-preview")?;
    response(rt, "dry-run")?;
    ensure!(
        rt.find("flock-ranked-0-DEMO-11").is_some() && rt.find("flock-ranked-1-DEMO-1").is_some(),
        "Dry run must rank the dependency first"
    );
    capture(rt, "wave")?;
    ensure!(
        rt.find("flock-approve").is_none(),
        "Dry run should have no launch"
    );
    Ok(())
}
