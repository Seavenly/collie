//! Desktop capture cases and connected workflow journeys.
mod hosts;
mod pages;
mod trails;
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
    let worker = collie::server_api::Worker::from_environment(|| {})?
        .context("Proof needs disposable Collie Server")?;
    rt.update(move |s, tx| {
        s.server_worker = Some(worker);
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
    for _ in 0..32 {
        step(rt);
    }
    tap(rt, "wf-discard-confirm")?;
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
        s.server_worker = None;
        s.snapshot.connection_epoch += 1;
    });
    std::thread::sleep(Duration::from_secs(3));
    let worker = collie::server_api::Worker::from_environment(|| {})?.unwrap();
    rt.update(move |s, tx| {
        s.server_worker = Some(worker);
        open(s, tx);
    });
    wait(rt, ready)?;
    wait(rt, |s| s.flow_watch.has_notice(&id))
        .context("Missing completion notice after reconnect")?;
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
    let worker = rt.state.server_worker.as_ref().unwrap();
    let rich = worker.supports_trails(worker.primary_server());
    ensure!(
        rt.state.trails.trace.as_ref().unwrap().legacy != rich,
        "Expected host-appropriate history"
    );
    if !rich {
        let trace = rt.state.trails.trace.as_ref().unwrap();
        ensure!(trace.focus().is_some_and(|n| n.key == "step-1"));
        ensure!(
            rt.find("trail-stages").is_none(),
            "Snapshot repeated the final role"
        );
    }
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
    wait(rt, |s| {
        s.workflows.as_ref().unwrap().approval_ready_at.is_none()
    })?;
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
    ensure!(
        rt.find("flow-trail").is_none() && rt.find("wf-origin").is_none(),
        "Report navigation can dismiss unsaved program changes"
    );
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
    let worker = collie::server_api::Worker::from_environment(|| {})?
        .context("Missing test Collie Server")?;
    if let Some(second) = plans["secondary"].as_str() {
        return hosts::verify(rt, dir, worker, second);
    }
    rt.update(move |s, _| {
        s.server_worker = Some(worker);
    });
    wait(rt, |s| {
        s.server_worker
            .as_ref()
            .is_some_and(|w| w.supports_flock(w.primary_server()))
    })
    .context("Task host did not advertise native workflows")?;
    if plans["junction"] == true {
        return trails::large(rt, dir);
    }
    if plans["pages"] == true {
        return pages::verify(rt, dir, value(&plans["replacement"]));
    }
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
    // These waits include real Git operations and provider subprocesses.
    let wait_run = |rt: &mut rune::Runtime<State>, check: &dyn Fn(&State) -> bool| {
        crate::proof::wait_for(rt, std::time::Duration::from_secs(35), false, check)
    };
    let response = |rt: &mut rune::Runtime<State>, state: &str| -> anyhow::Result<()> {
        wait_run(rt, &|s| {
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
    let approve_preview = |rt: &mut rune::Runtime<State>| -> anyhow::Result<()> {
        tap(rt, "flock-approve")?;
        let d = rt.state.workflows.as_ref().unwrap();
        ensure!(
            d.pending.is_none() && d.native.approval(),
            "Repeated tap approved {}",
            d.native.data["operation"]
        );
        for _ in 0..32 {
            step(rt);
        }
        if rt.state.workflows.as_ref().unwrap().native.data["operation"] == "epic_preview" {
            capture(rt, "epic-approval")?;
        }
        tap(rt, "flock-approve")
    };
    if plans["wave"].is_object() {
        tap(rt, "flock-epic")?;
        let wave = plans["wave"].clone();
        rt.update(move |s, _| s.workflows.as_mut().unwrap().native.fixture(wave));
        tap(rt, "flow-profile-Work")?;
        tap(rt, "flock-preview")?;
        response(rt, "approval")?;
        approve_preview(rt)?;
        response(rt, "waiting")?;
        // Exercise a tight two-provider wave in the disposable UI only.
        // The live Epic fixture separately verifies approval and billing.
        let original = rt.state.workflows.as_ref().unwrap().native.data.clone();
        let mut sample = original.clone();
        sample["operation"] = json!("epic_inspect");
        sample["revision"] = json!(original["revision"].as_u64().unwrap() + 1);
        sample["concurrency"] = json!(2);
        sample["wave"] = json!(["DEMO-11", "DEMO-18"]);
        sample["stories"]["DEMO-18"] = original["stories"]["DEMO-11"].clone();
        sample["stories"]["DEMO-18"]["summary"] = json!("Restore the selection after refresh");
        sample["stories"]["DEMO-18"]["brief"]["goal"] = json!("Keep the selected answer");
        sample["waveBudget"] = json!({"version":1,"fit":1,"stories":2,
            "perStory":{"codex":5,"claude":1},"available":{"codex":28,"claude":1,"total":28},
            "limits":{"total":30},"spentCalls":2,"heldCalls":0,
            "warning":"Claude needs 2 calls with 1 available.",
            "grant":{"id":sample["id"],"revision":sample["revision"],"summary":"Claude 1 → 2"}});
        rt.update(move |s, _| s.workflows.as_mut().unwrap().native.receive(sample));
        capture(rt, "wave-shortfall")?;
        rt.set_viewport((256., 360.), 1.);
        tap(rt, "flock-wave-start")?;
        ensure!(ready(&rt.state), "An over-budget wave was submitted");
        tap(rt, "flock-allowance")?;
        crate::proof::visible_controls(rt, &["flock-allowance-confirm", "flock-allowance-keep"])?;
        screenshot(rt, &dir.join("wave-grant-small.png"))?;
        tap(rt, "flock-allowance-keep")?;
        tap(rt, "flock-wave-DEMO-18")?;
        tap(rt, "flock-defer")?;
        tap(rt, "flock-group")?;
        ensure!(
            rt.find("flock-goal-DEMO-18").is_none() && ready(&rt.state),
            "Narrow wave controls are unreachable"
        );
        screenshot(rt, &dir.join("wave-options-small.png"))?;
        rt.update(move |s, _| s.workflows.as_mut().unwrap().native.receive(original));
        capture(rt, "wave-approval")?;
        rt.set_viewport((256., 360.), 1.);
        for _ in 0..8 {
            step(rt);
        }
        crate::proof::visible_controls(rt, &["flock-wave-start", "flock-wave-reject"])?;
        screenshot(rt, &dir.join("wave-small.png"))?;
        crate::proof::visible_controls(rt, &["flock-wave-DEMO-11"])?;
        let reject_point = rt
            .find("flock-wave-reject")
            .context("Missing wave rejection")?;
        tap(rt, "flock-wave-reject")?;
        crate::proof::visible_controls(rt, &["flock-wave-keep", "flock-wave-confirm"])?;
        ensure!(ready(&rt.state) && crate::proof::focused(rt, "flock-wave-keep"));
        screenshot(rt, &dir.join("wave-reject-small.png"))?;
        rt.pointer_down(reject_point.0, reject_point.1);
        rt.pointer_up(reject_point.0, reject_point.1);
        step(rt);
        ensure!(ready(&rt.state), "Repeated tap confirmed rejection");
        if rt.find("flock-wave-keep").is_some() {
            tap(rt, "flock-wave-keep")?;
        }
        ensure!(rt.find("flock-goal-DEMO-11").is_some());
        rt.set_viewport((390., 780.), 1.);
        tap(rt, "flock-wave-DEMO-11")?;
        ensure!(rt.find("flock-goal-DEMO-11").is_none());
        tap(rt, "flock-wave-start")?;
        ensure!(
            rt.state
                .workflows
                .as_ref()
                .is_some_and(|d| d.pending.is_none() && d.error.is_none()),
            "An empty wave was submitted"
        );
        capture(rt, "wave-empty")?;
        tap(rt, "flock-wave-DEMO-11")?;
        rt.update(|_, tx| tx.scroll_into_view_in("flow-scroll", "flock-wave-start"));
        for _ in 0..16 {
            step(rt);
        }
        tap(rt, "flock-wave-start")?;
        response(rt, "waiting")?;
        capture(rt, "wave-result")?;
        let wave_id = rt.state.workflows.as_ref().unwrap().native.data["id"].clone();
        tap(rt, "flock-child-DEMO-11")?;
        response(rt, "complete")?;
        capture(rt, "wave-child")?;
        tap(rt, "flow-close")?;
        let reader = rt.state.server_worker.as_ref().unwrap().epic(|| {})?;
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
        wait(rt, |s| {
            s.trails
                .trace
                .as_ref()
                .is_some_and(|t| t.run.id == value(&wave_id))
        })?;
        rt.update(|s, tx| s.back_in_trails(tx));
        wait(rt, |s| s.epic.open && s.epic.live_visit(value(&wave_id)))?;
        crate::proof::tap(rt, "epic-flock")?;
        trails::verify(rt, dir, "epic", value(&wave_id))?;
        response(rt, "waiting")?;
        ensure!(rt.state.workflows.as_ref().unwrap().native.data["epic"] == "DEMO-10");
        rt.set_viewport((390., 780.), 1.);
        let done = "flock-done-DEMO-13";
        rt.update(|_, tx| tx.scroll_center_in_instant("flow-scroll", done));
        for _ in 0..16 {
            step(rt);
        }
        let (x, y) = rt.find(done).context("Missing human-only story action")?;
        screenshot(rt, &dir.join("trails-epic-human.png"))?;
        crate::proof::tap(rt, done)?;
        ensure!(
            ready(&rt.state) && rt.find("flock-done-confirm").is_some(),
            "One tap dispatched human completion"
        );
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        step(rt);
        ensure!(ready(&rt.state));
        if rt.find("flock-done-keep").is_some() {
            rt.key(rune::Key::Escape.into());
            step(rt);
        }
        ensure!(crate::proof::focused(rt, done));
        tap(rt, done)?;
        for _ in 0..32 {
            step(rt);
        }
        screenshot(rt, &dir.join("trails-human-confirm.png"))?;
        // Hold a simulated write so Escape and Back run between the request and reply.
        let (reply, pending) = std::sync::mpsc::channel();
        rt.update(move |s, _| {
            let d = s.workflows.as_mut().unwrap();
            d.reading = false;
            d.pending = Some(pending);
        });
        step(rt);
        rt.key(rune::Key::Escape.into());
        step(rt);
        ensure!(
            rt.find("flock-done-confirm").is_some(),
            "Escape dismissed a pending write"
        );
        crate::proof::tap(rt, "flow-back")?;
        ensure!(
            rt.find("flock-done-confirm").is_some(),
            "Back dismissed a pending write"
        );
        reply
            .send(Err("Epic changed. Reopen it before deciding.".into()))
            .unwrap();
        step(rt);
        ensure!(
            rt.find("flock-done-confirm").is_none(),
            "Rejected confirmation still actionable"
        );
        crate::proof::visible_controls(rt, &["flock-refresh"])?;
        screenshot(rt, &dir.join("trails-stale-decision.png"))?;
        tap(rt, "flock-refresh")?;
        response(rt, "waiting")?;
        tap(rt, done)?;
        for _ in 0..32 {
            step(rt);
        }
        tap(rt, "flock-done-confirm")?;
        response(rt, "waiting")?;
        let data = &rt.state.workflows.as_ref().unwrap().native.data;
        ensure!(data["stories"]["DEMO-13"]["humanDone"] == true);
        rt.update(|_, tx| tx.scroll_center_in_instant("flow-scroll", "flock-finish"));
        for _ in 0..16 {
            step(rt);
        }
        let (x, y) = rt.find("flock-finish").context("Missing Finish epic")?;
        crate::proof::tap(rt, "flock-finish")?;
        crate::proof::visible_controls(rt, &["flock-finish-keep", "flock-finish-confirm"])?;
        ensure!(crate::proof::focused(rt, "flock-finish-keep"));
        screenshot(rt, &dir.join("trails-epic-finish.png"))?;
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        step(rt);
        ensure!(
            ready(&rt.state)
                && rt.state.workflows.as_ref().unwrap().native.data["state"] == "waiting",
            "A repeated tap closed the epic"
        );
        if rt.find("flock-finish-keep").is_some() {
            rt.key(rune::Key::Escape.into());
            step(rt);
        }
        ensure!(crate::proof::focused(rt, "flock-finish"));
        let id = rt.state.workflows.as_ref().unwrap().native.data["id"].clone();
        tap(rt, "flow-close")?;
        let request =
            collie::server_api::flock::parse("/trail-epic demo-10 --finish", "/another-checkout")?;
        rt.update(move |s, tx| launch(s, tx, "task", "/another-checkout", request));
        response(rt, "waiting")?;
        ensure!(rt.state.workflows.as_ref().unwrap().native.data["id"] == id);
        ensure!(
            rt.find("flock-finish-confirm").is_some(),
            "Reopening must require confirmation"
        );
        capture(rt, "finish")?;
        tap(rt, "flock-finish-confirm")?;
        response(rt, "complete")?;
        let closed = &rt.state.workflows.as_ref().unwrap().native.data;
        ensure!(closed["stage"] == "finished" && value(&closed["report"]).contains("Follow-up"));
        return Ok(());
    }
    if let Some(target) = plans["review"].as_str() {
        rt.update(|s, _| {
            let d = s.workflows.as_mut().unwrap();
            d.repo = TextEdit::new(target);
            d.review_checkout = value(&plans["checkout"]).to_owned();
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
        wait_run(rt, &|s| {
            s.workflows.as_ref().is_some_and(|d| {
                d.error.is_some()
                    || d.detail["state"] == "complete"
                    || d.detail["state"] == "incomplete"
            })
        })?;
        capture(rt, "review-result")?;
        let id = rt.state.workflows.as_ref().unwrap().detail["id"].clone();
        tap(rt, "flow-trail")?;
        trails::verify(rt, dir, "review", value(&id))?;
        capture(rt, "regenerate-action")?;
        tap(rt, "flow-regenerate")?;
        wait(rt, ready)?;
        let preview = &rt.state.workflows.as_ref().unwrap().detail;
        ensure!(preview["regenerate"] == id && preview["routes"]["reviewer"].is_null());
        ensure!(preview["expected_calls"] == 5);
        wait(rt, |s| {
            s.workflows
                .as_ref()
                .is_some_and(|d| d.approval_ready_at.is_none())
        })?;
        capture(rt, "regenerate-plan")?;
        tap(rt, "flow-start")?;
        wait_run(rt, &|s| {
            s.workflows.is_none()
                && s.trails.trace.as_ref().is_some_and(|t| {
                    t.run.id == id
                        && t.has_report
                        && t.run.report_history.iter().any(|a| a.state == "complete")
                })
        })?;
        ensure!(
            rt.find("trail-report-history").is_some(),
            "Missing report history"
        );
        capture(rt, "regenerate-result")?;
        ensure!(
            rt.find("flow-completion").is_none(),
            "A regeneration notice covered the original review"
        );
        #[cfg(collie_webview)]
        {
            let version = rt
                .state
                .trails
                .trace
                .as_ref()
                .unwrap()
                .run
                .report_history
                .iter()
                .find(|a| a.state == "original")
                .context("Missing original report")?;
            let key = format!("trail-history-{}", version.id);
            crate::proof::tap(rt, &key)?;
            wait(rt, crate::local_html::trail_document_loaded)?;
            ensure!(rt.state.trails.open);
            crate::proof::tap(rt, "show-terminal")?;
            wait(rt, |s| s.trails.open && !s.html.open())?;
        }
        tap(rt, "trail-actions")?;
        wait(rt, |s| {
            s.workflows
                .as_ref()
                .is_some_and(|d| d.detail["id"] == id && d.pending.is_none())
        })?;
        ensure!(rt.state.workflows.as_ref().unwrap().detail["regenerated_by"].is_string());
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
        tap(rt, &format!("flock-edit-{i}"))?;
        ensure!(
            crate::proof::focused(rt, "flock-field-finding"),
            "Edit lost keyboard focus"
        );
        tap(rt, "flock-correct")?;
        ensure!(
            ready(&rt.state) && rt.find("flock-field-finding").is_some(),
            "Saving an unchanged finding dispatched an edit"
        );
        tap(rt, "flock-field-finding")?;
        let mut select_all = crate::proof::app_chord('a');
        select_all.mods.shift = false;
        rt.key(select_all);
        step(rt);
        rt.paste("Check the anonymous case. Signed-out visitors can open a protected page.");
        step(rt);
        tap(rt, "flock-tier-critical")?;
        ensure!(
            ready(&rt.state) && rt.find("flock-field-finding").is_some(),
            "Choosing severity submitted the unsaved comment"
        );
        capture(rt, "finding-editor")?;
        tap(rt, "flock-cancel-edit")?;
        ensure!(crate::proof::focused(rt, &format!("flock-edit-{i}")));
        let before = &rt.state.workflows.as_ref().unwrap().native.data;
        let revision = before["revision"]
            .as_u64()
            .context("Missing report revision")?;
        ensure!(before["findings"][i]["tier"] == "important");
        tap(rt, &format!("flock-edit-{i}"))?;
        let mut select_all = crate::proof::app_chord('a');
        select_all.mods.shift = false;
        rt.key(select_all);
        step(rt);
        rt.paste("Check the anonymous case. Signed-out visitors can open a protected page.");
        step(rt);
        tap(rt, "flock-tier-critical")?;
        tap(rt, "flock-correct")?;
        wait(rt, ready)?;
        let after = &rt.state.workflows.as_ref().unwrap().native.data;
        ensure!(
            after["revision"] == revision + 1
                && after["findings"][i]["tier"] == "critical"
                && value(&after["findings"][i]["body"])
                    == "Check the anonymous case. Signed-out visitors can open a protected page.",
            "Comment and severity did not save together"
        );
        ensure!(crate::proof::focused(rt, &format!("flock-edit-{i}")));
        tap(rt, &format!("flock-restore-{i}"))?;
        wait(rt, ready)?;
        tap(rt, "flock-draft")?;
        response(rt, "approval")?;
        capture(rt, "pending")?;
        tap(rt, "flock-payload")?;
        rt.key(rune::Key::Escape.into());
        step(rt);
        ensure!(
            crate::proof::focused(rt, "flock-draft"),
            "Preview lost the draft action"
        );
        ensure!(rt.find("flock-draft").is_some() && rt.find("flock-approve").is_none());
        tap(rt, "flock-draft")?;
        response(rt, "approval")?;
        approve_preview(rt)?;
        response(rt, "pending")?;
        return capture(rt, "posted");
    }
    let public = plans[0]["researchFixture"] == true
        && rt.state.workflows.as_ref().unwrap().catalog["dynamic"] == true;
    if public {
        for (preset, output) in [
            ("quick", "audit"),
            ("full", "assessment"),
            ("feature", "change"),
            ("epic", "delivery"),
            ("research", "investigation"),
        ] {
            tap(rt, "wf-library")?;
            if preset == "quick" {
                capture(rt, "trail-definitions")?;
            }
            tap(rt, &format!("wf-preset-{preset}"))?;
            let original =
                rt.state.workflows.as_ref().unwrap().catalog["definitions"][preset].clone();
            ensure!(original["manifest"]["api"] == 2 && original["manifest"]["output"] == output);
            ensure!(rt.find("wf-manifest").is_some() && rt.find("wf-try").is_none());
            let name = format!("Copy-{preset}");
            tap(rt, "wf-name")?;
            rt.ime(rune::Ime::Commit(name.clone().into()));
            step(rt);
            if preset == "research" {
                tap(rt, "wf-copy-definition")?;
                capture(rt, "trail-definition-editor")?;
            }
            tap(rt, "flow-save")?;
            wait(rt, ready)?;
            let d = rt.state.workflows.as_ref().unwrap();
            let saved = &d.catalog["config"]["programs"][&name];
            ensure!(
                d.editor.is_none()
                    && ["manifest", "source", "roles", "decisions"]
                        .iter()
                        .all(|key| saved[*key] == original[*key]),
                "Failed to copy {preset} {:?}",
                d.error
            );
            tap(rt, &format!("wf-use-{name}"))?;
            let d = rt.state.workflows.as_ref().unwrap();
            ensure!(d.pending.is_none() && d.detail.is_null() && d.page == Page::Run);
            match output {
                "audit" | "assessment" => ensure!(
                    d.native.kind == "review" && d.mode == Target::Pull && d.program == name
                ),
                "change" | "delivery" => {
                    ensure!(d.native.kind == preset && flock::preview_request(d)["program"] == name)
                }
                _ => ensure!(d.native.kind == "research" && d.native.program == name),
            }
        }
    } else {
        tap(rt, "flock-research")?;
    }
    tap(rt, "research-objective")?;
    rt.ime(rune::Ime::Commit("Compare offline map formats".into()));
    tap(rt, "research-resumed")?;
    if plans[0]["researchFixture"] == true {
        tap(rt, "research-local")?;
        tap(rt, "research-repo")?;
        rt.ime(rune::Ime::Commit(
            value(&plans[0]["repo"]).to_owned().into(),
        ));
        tap(rt, "research-paths")?;
        rt.ime(rune::Ime::Commit("answer.txt".into()));
        tap(rt, "research-experiments")?;
        tap(rt, "flow-profile-Work")?;
        tap(rt, "flow-preview")?;
        wait(rt, ready)?;
        let d = rt.state.workflows.as_ref().unwrap();
        ensure!(
            plan::active(d)
                && d.detail["research"]["web"] == false
                && d.detail["local"]["files"]["answer.txt"].is_string()
                && d.detail["local"]["experiments"] == true,
            "Local preview failed {:?}",
            d.error
        );
        if public {
            ensure!(
                d.detail["program"] == "Copy-research"
                    && d.detail["manifest"]["output"] == "investigation"
                    && d.detail["program_version"] == 1
            );
            tap(rt, "wf-source-toggle")?;
            ensure!(rt.state.workflows.as_ref().unwrap().show_source);
            for width in [390, 1100] {
                rt.set_viewport((width as f32, 780.), 1.);
                step(rt);
                rt.update(|_, tx| tx.scroll_center_in_instant("flow-scroll", "wf-source-toggle"));
                for _ in 0..5 {
                    step(rt);
                }
                screenshot(
                    rt,
                    &dir.join(format!("trail-definition-preview-{width}.png")),
                )?;
            }
            tap(rt, "wf-source-toggle")?;
        }
        capture(rt, "research-local")?;
        tap(rt, "flow-back")?;
        wait(rt, ready)?;
        if public {
            tap(rt, "wf-predefined")?;
            ensure!(
                rt.state
                    .workflows
                    .as_ref()
                    .unwrap()
                    .native
                    .program
                    .is_empty()
            );
            tap(rt, "wf-definition-Copy-research")?;
        }
    }
    tap(rt, "research-web")?;
    tap(rt, "flow-profile-Work")?;
    capture(rt, "research-form")?;
    tap(rt, "flow-preview")?;
    wait(rt, ready)?;
    let d = rt.state.workflows.as_ref().unwrap();
    ensure!(
        plan::active(d)
            && d.detail["research"]["web"] == true
            && d.detail["research"]["local"].is_null()
            && d.detail["research"]["lead"] == "resumed"
            && d.detail["research"]["objective"] == "Compare offline map formats",
        "Research preview failed {:?}",
        d.error
    );
    wait(rt, |s| {
        s.workflows
            .as_ref()
            .is_some_and(|d| d.approval_ready_at.is_none())
    })?;
    capture(rt, "research-preview")?;
    if plans[0]["researchFixture"] == true {
        ensure!(
            rt.state.workflows.as_ref().unwrap().detail["routes"]["reviewer"]["model"]
                == "fixture-codex"
        );
        tap(rt, "flow-start")?;
        wait_run(rt, &|s| {
            s.workflows.as_ref().is_some_and(|d| {
                d.error.is_some()
                    || d.detail["id"].is_string()
                        && (d.detail["progress"]["findings"]
                            .as_u64()
                            .is_some_and(|n| n > 0)
                            || !busy(&d.detail))
            })
        })?;
        // Freeze polling while both viewports render the same live checkpoint.
        // The disposable provider pauses briefly during its second round.
        let d = rt.state.workflows.as_ref().unwrap();
        ensure!(
            busy(&d.detail) && d.detail["progress"]["latest"].is_string(),
            "No live research checkpoint {:?} {:?}",
            d.error,
            d.detail["progress"]
        );
        rt.update(|s, _| {
            s.workflows.as_mut().unwrap().next = Instant::now() + Duration::from_secs(60)
        });
        capture(rt, "research-progress")?;
        rt.update(|s, _| s.workflows.as_mut().unwrap().next = Instant::now());
        wait_run(rt, &|s| {
            s.workflows.as_ref().is_some_and(|d| {
                d.error.is_some()
                    || matches!(
                        value(&d.detail["state"]),
                        "complete" | "incomplete" | "failed"
                    )
            })
        })?;
        let d = rt.state.workflows.as_ref().unwrap();
        ensure!(
            d.detail["report"]["summary"] == "Keep the tile cache"
                && d.detail["report"]["rounds"] == 2
                && d.detail["report"]["objections"][0].is_string(),
            "Research report missing: {:?} {:?}",
            d.error,
            d.detail["error"]
        );
        let id = d.detail["id"].clone();
        capture(rt, "research-report")?;
        for width in [390, 1100] {
            rt.set_viewport((width as f32, 780.), 1.);
            step(rt);
            rt.update(|_, tx| tx.scroll_center_in_instant("flow-scroll", "research-investigate-0"));
            for _ in 0..5 {
                step(rt);
            }
            crate::proof::visible_controls(rt, &["research-investigate-0"])?;
            screenshot(rt, &dir.join(format!("research-evidence-{width}.png")))?;
        }
        tap(rt, "research-save")?;
        wait(rt, ready)?;
        let d = rt.state.workflows.as_ref().unwrap();
        ensure!(
            d.detail["id"] == id
                && d.detail["savedPlan"]
                    .as_str()
                    .is_some_and(|path| std::path::Path::new(path).is_file()),
            "Save did not retain the research report {:?}",
            d.error
        );
        let plan_text = std::fs::read_to_string(value(&d.detail["savedPlan"]))?;
        for field in [
            "Confidence",
            "Corroboration",
            "Recorded",
            "Keep the cache",
            "F1",
            "tile measurement",
            "https://example.org/tiles",
        ] {
            ensure!(plan_text.contains(field), "Saved plan lost {field}");
        }
        tap(rt, "research-actions")?;
        capture(rt, "research-actions")?;
        tap(rt, "research-schedule")?;
        let d = rt.state.workflows.as_ref().unwrap();
        ensure!(d.scheduling && d.pending.is_none() && d.approval_ready_at.is_some());
        tap(rt, "research-schedule-cancel")?;
        let d = rt.state.workflows.as_ref().unwrap();
        ensure!(!d.scheduling && d.pending.is_none() && d.detail["schedule"]["status"].is_null());
        tap(rt, "research-schedule")?;
        wait(rt, |s| {
            s.workflows
                .as_ref()
                .is_some_and(|d| d.approval_ready_at.is_none())
        })?;
        if public {
            ensure!(
                rt.state.workflows.as_ref().unwrap().detail["program"] == "Copy-research"
                    && rt.find("wf-source-toggle").is_some()
            );
        }
        capture(rt, "research-schedule")?;
        tap(rt, "research-schedule-confirm")?;
        wait(rt, ready)?;
        let d = rt.state.workflows.as_ref().unwrap();
        ensure!(
            !d.scheduling
                && d.detail["id"] == id
                && d.detail["schedule"]["status"] == "active"
                && d.detail["schedule"]["remaining"] == 7
                && d.detail["schedule"]["next"].is_number(),
            "Could not schedule research {:?} {:?}",
            d.error,
            d.detail["schedule"]
        );
        capture(rt, "research-scheduled")?;
        tap(rt, "research-unschedule")?;
        wait(rt, ready)?;
        let d = rt.state.workflows.as_ref().unwrap();
        ensure!(
            d.detail["schedule"]["status"] == "stopped"
                && d.detail["schedule"]["consumed"] == true
                && rt.find("research-schedule").is_none()
                && d.detail["savedPlan"].is_string(),
            "Schedule did not stop cleanly {:?} {:?}",
            d.error,
            d.detail["schedule"]
        );
        for (key, expected) in [
            ("research-challenge", "Challenge"),
            ("research-investigate-0", "Investigate finding F1"),
        ] {
            tap(rt, key)?;
            wait(rt, ready)?;
            let d = rt.state.workflows.as_ref().unwrap();
            ensure!(
                plan::active(d)
                    && (!public || d.detail["program"] == "Copy-research")
                    && d.detail["research"]["continue_from"] == id
                    && value(&d.detail["research"]["follow_up"]).starts_with(expected),
                "Wrong follow-up request {:?}",
                d.error
            );
            if key == "research-investigate-0" {
                ensure!(
                    d.detail["notebook"]["root"] == id
                        && d.detail["notebook"]["priorRuns"] == 1
                        && d.detail["notebook"]["history"][0]["summary"] == "Keep the tile cache"
                );
                capture(rt, "research-follow-up")?;
                tap(rt, "research-history")?;
                capture(rt, "research-notebook")?;
            }
            tap(rt, "flow-back")?;
            wait(rt, ready)?;
        }
        tap(rt, "research-continue")?;
        wait(rt, ready)?;
        let preview = &rt.state.workflows.as_ref().unwrap().detail;
        ensure!(preview["research"]["continue_from"] == id && preview["id"].is_null());
        tap(rt, "flow-back")?;
        wait(rt, ready)?;
        tap(rt, "research-feature")?;
        let d = rt.state.workflows.as_ref().unwrap();
        let draft = flock::preview_request(d);
        ensure!(
            draft["action"] == "feature_preview"
                && draft["gated"] == true
                && [
                    "Confidence",
                    "Keep the cache · F1",
                    "F1 · A tile fits",
                    "tile measurement",
                    "https://example.org/tiles",
                    "Independent challenge"
                ]
                .iter()
                .all(|s| value(&draft["goal"]).contains(*s))
                && draft["gate"].is_null()
                && draft["repo"] == ""
                && d.pending.is_none(),
            "Feature handoff should be an editable gated draft without checks or a checkout"
        );
        capture(rt, "research-feature")?;
    }
    tap(rt, "flow-close")?;
    let help = collie::server_api::flock::parse("/trails help", "")?;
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
    tap(rt, "flock-preview")?;
    ensure!(
        ready(&rt.state) && rt.state.workflows.as_ref().unwrap().error.is_none(),
        "Incomplete feature submitted a preview"
    );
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
    rt.update(|_, tx| tx.scroll_center_in_instant("flow-scroll", "flock-field-context-container"));
    for _ in 0..8 {
        step(rt);
    }
    crate::proof::visible_controls(rt, &["flock-field-context"])?;
    tap(rt, "flock-field-context")?;
    ensure!(
        crate::proof::focused(rt, "flock-field-context"),
        "Context field lost focus"
    );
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
    approve_preview(rt)?;
    response(rt, "waiting")?;
    capture(rt, "plan")?;
    let id = rt.state.workflows.as_ref().unwrap().native.data["id"].clone();
    tap(rt, "flow-trail")?;
    trails::verify(rt, dir, "feature", value(&id))?;
    tap(rt, "flock-approve")?;
    response(rt, "complete")?;
    capture(rt, "result")?;
    tap(rt, "flock-details")?;
    tap(rt, "flock-copy-id")?;
    capture(rt, "details")?;
    let id = rt.state.workflows.as_ref().unwrap().native.data["id"].clone();
    tap(rt, "flow-close")?;
    rt.update(open);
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
        rt.find("flow-trail").is_none(),
        "Dry run exposed an execution link"
    );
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
