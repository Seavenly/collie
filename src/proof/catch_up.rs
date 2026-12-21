use super::*;

pub(super) fn run(rt: &mut Runtime<State>, dir: &Path) -> Result<()> {
    let target = rt.state.snapshot.selected.clone().context("demo target")?;
    let now = ui::unix_time();
    rt.update(|s, _| {
        s.attention.agents = vec![serde_json::from_value(json!({
            "id":"sync","provider":"claude","title":"VIP status synchronization",
            "session":target.session,"block":target.block,"starting":false,
            "standing":{"source":"brief","updated":now-120,
                "summary":"Both reviews finished. The first change ships disabled. The second enables the worker in Test.",
                "decisions":[],
                "handoff":{"updated":now-2400,"summary":"Keep customer benefits current when VIP status changes. A failed lookup is retried, but a widespread outage could go unnoticed for a day. Decide how soon to alert before enabling the worker.",
                    "decisions":["Keep retries separate from alerting so an outage can be reported while recovery continues."]}}
        })).unwrap()];
        s.attention.questions = ["question", "reply"].into_iter().map(|kind| serde_json::from_value(json!({
            "id":kind,"kind":kind,"session":target.session,"block":target.block,"agent":"sync",
            "body":if kind=="reply" {"Inferred suggestion"} else {"Should we alert within two hours if every lookup fails?"}
        })).unwrap()).collect();
    });
    step(rt);
    tap(rt, "show-shortcuts")?;
    tap_shortcut_setting(rt, "terminal-prefix-toggle")?;
    tap(rt, "close-shortcuts")?;
    tap(rt, "terminal")?;
    let rect = |rt: &Runtime<State>| {
        rt.presented("terminal-grid")
            .map(|(r, _)| r)
            .context("terminal grid")
    };
    let before = rect(rt)?;
    rt.key(terminal_prefix_chord());
    rt.key(Key::Text("u".into()).into());
    step(rt);
    ensure!(rt.find("catch-up-summary").is_some(), "No catch-up summary");
    ensure!(rect(rt)? == before, "Opening catch-up resized the terminal");
    ensure!(focused(rt, "catch-up-close"), "Close must have focus");
    ensure!(
        !rt.elements()
            .iter()
            .any(|item| item.text.as_deref() == Some("Inferred suggestion"))
    );
    screenshot(rt, &dir.join("catch-up.png"))?;
    rt.key(Key::Escape.into());
    step(rt);
    ensure!(
        rect(rt)? == before && focused(rt, "terminal") && rt.state.catch_up.is_none(),
        "Terminal did not recover focus"
    );
    laptop_scale(rt, true);
    rt.key(palette_chord());
    step(rt);
    rt.paste("catch up on this session");
    step(rt);
    tap(rt, "palette-command/catch-up")?;
    expect_element(rt, "catch-up-summary")?;
    screenshot(rt, &dir.join("catch-up-laptop.png"))?;
    rt.set_viewport((510., 430.), 1.);
    step(rt);
    visible_controls(rt, &["catch-up-close"])?;
    screenshot(rt, &dir.join("catch-up-small.png"))?;
    rt.key(Key::End.into());
    step(rt);
    ensure!(
        rt.elements().iter().any(|e| e
            .text
            .as_deref()
            .is_some_and(|t| t.starts_with("Keep retries"))
            && e.visible[3] > 10.),
        "Cannot scroll to the last decision"
    );
    rt.update(|s, _| s.attention.agents[0].id = "replacement".into());
    step(rt);
    ensure!(
        rt.find("catch-up-summary").is_none(),
        "Reused pane exposed the wrong handoff"
    );
    tap(rt, "catch-up-close")?;
    println!("PASS catch-up prefix, palette, focus, terminal geometry and ownership");
    Ok(())
}
