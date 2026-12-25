use super::{laptop_scale, return_on, screenshot, step, tap, wait};
use crate::State;
use anyhow::{Context, Result, ensure};
use rune::Runtime;
use std::path::Path;

pub(super) fn run(
    rt: &mut Runtime<State>,
    dir: &Path,
    home: &str,
    remote: &str,
    agent: &str,
    other: &str,
    shell: &str,
) -> Result<()> {
    let task = format!("block/{agent}");
    let second = format!("block/{other}");
    let terminal = format!("block/{shell}");
    let selected = rt.state.snapshot.selected.clone();
    ensure!(rt.find(&terminal).is_none() && rt.find("terminal-tab-scroll/all-shells").is_none());
    let home_pill = format!("space-pill/{agent}");
    let remote_pill = format!("space-pill/{other}");
    ensure!(rt.find(&home_pill).is_none() && rt.find(&remote_pill).is_some(),
        "Only custom Spaces should have a leading pill");
    rt.set_viewport((412., 800.), 1.);
    step(rt);
    tap(rt, "mobile-sessions")?;
    for _ in 0..24 {
        step(rt);
    }
    ensure!(rt.find(&home_pill).is_none() && rt.find(&remote_pill).is_some());
    screenshot(rt, &dir.join("phone-custom.png"))?;
    tap(rt, "close-compact-drawer")?;
    rt.set_viewport((1360., 840.), 1.);
    step(rt);
    laptop_scale(rt, true);
    screenshot(rt, &dir.join("agents.png"))?;
    return_on(rt, "space-filter")?;
    let first = format!("space/{home}");
    let next = format!("space/{remote}");
    return_on(rt, &first)?;
    ensure!(rt.state.command.single_space() == Some(home));
    for _ in 0..24 {
        step(rt);
    }
    screenshot(rt, &dir.join("picker.png"))?;
    let (x, y) = rt.find(&first).context("Space color menu")?;
    rt.secondary_down(x, y);
    rt.secondary_up(x, y);
    step(rt);
    rt.resolve_popup(Some("color/Mint"))?;
    step(rt);
    tap(rt, &next)?;
    tap(rt, "space-filter-done")?;
    ensure!(rt.find(&second).is_some() && rt.find(&task).is_some());
    tap(rt, "space-filter")?;
    tap(rt, &first)?;
    tap(rt, "space-filter-done")?;
    ensure!(rt.find(&task).is_none() && rt.find(&second).is_some());
    ensure!(rt.state.snapshot.selected == selected);
    ensure!(rt.find("space-filter-attention").is_some());
    screenshot(rt, &dir.join("filtered.png"))?;
    rt.update(|s, tx| s.begin_launch(tx));
    step(rt);
    ensure!(rt.state.launch.session.as_deref() == Some(remote));
    rt.update(|s, tx| s.cancel_launch(tx));
    step(rt);
    tap(rt, "collapse-spaces")?;
    ensure!(rt.find(&terminal).is_none());
    tap(rt, "space-filter-attention")?;
    ensure!(rt.find("space-filter-attention").is_none());
    ensure!(rt.find(&terminal).is_some());
    laptop_scale(rt, false);
    rt.set_viewport((1360., 840.), 1.);
    step(rt);
    tap(rt, "space-filter")?;
    tap(rt, "space-create")?;
    rt.paste("Design");
    step(rt);
    tap(rt, "rename-save")?;
    wait(rt, |s| {
        s.snapshot
            .sessions
            .iter()
            .any(|space| space.label == "Design" && space.blocks.is_empty())
    })
    .context("Create an empty space")?;
    let design = rt
        .state
        .snapshot
        .sessions
        .iter()
        .find(|space| space.label == "Design")
        .unwrap()
        .session_id
        .clone();
    // Make the empty Space the default. The former default must gain
    // a move control without any agent moving or losing focus.
    tap(rt, "space-filter")?;
    let (x, y) = rt.find(&format!("space/{design}")).context("New Space")?;
    rt.secondary_down(x, y);
    rt.secondary_up(x, y);
    step(rt);
    rt.resolve_popup(Some("default-space"))?;
    step(rt);
    tap(rt, "space-filter-done")?;
    ensure!(rt.find(&home_pill).is_some() && rt.state.snapshot.selected == selected);
    tap(rt, &format!("task-space/{other}"))?;
    rt.resolve_popup(Some(&format!("transfer/{design}")))?;
    wait(rt, |s| {
        s.snapshot.sessions.iter().any(|space| {
            space.session_id == design && space.blocks.iter().any(|b| b.block_id == other)
        })
    })
    .context("Move a background agent without changing focus")?;
    ensure!(rt.state.snapshot.selected == selected);
    ensure!(rt.find(&remote_pill).is_none(), "Moving into the default removes the pill");
    let (x, y) = rt.find(&terminal).context("Background terminal")?;
    rt.secondary_down(x, y);
    rt.secondary_up(x, y);
    step(rt);
    rt.resolve_popup(Some(&format!("transfer/{design}")))?;
    wait(rt, |s| {
        s.snapshot.sessions.iter().any(|space| {
            space.session_id == design && space.blocks.iter().any(|b| b.block_id == shell)
        })
    })
    .context("Move a background terminal without changing focus")?;
    ensure!(rt.state.snapshot.selected == selected);
    let (x, y) = rt.find(&task).context("Active agent")?;
    rt.secondary_down(x, y);
    rt.secondary_up(x, y);
    step(rt);
    rt.resolve_popup(Some("task-shell"))?;
    wait(rt, |s| {
        s.snapshot
            .selected
            .as_ref()
            .is_some_and(|t| t.session == home && t.block != agent)
            && crate::command_ui::split::visible(s)
    })
    .context("Open shell next to the agent")?;
    ensure!(!rt.elements().iter().any(|e| e.key.as_deref().is_some_and(|key|
        key.starts_with("terminal-tab-scroll/"))), "Wide shell view repeated the terminal list");
    screenshot(rt, &dir.join("wide-shell.png"))?;
    let split = rt.state.snapshot.selected.clone().unwrap();
    tap(rt, &format!("task-space/{agent}"))?;
    rt.resolve_popup(Some("transfer-new"))?;
    step(rt);
    rt.paste("Android");
    step(rt);
    tap(rt, "rename-save")?;
    wait(rt, |s| {
        s.snapshot.sessions.iter().any(|space| {
            space.label == "Android"
                && [agent, &split.block]
                    .iter()
                    .all(|id| space.blocks.iter().any(|b| b.block_id == **id))
                && s.snapshot
                    .selected
                    .as_ref()
                    .is_some_and(|t| t.session == space.session_id && t.block == split.block)
        })
    })
    .context("Split ownership and active pane follow the move")?;
    tap(rt, "collapse-spaces")?;
    rt.set_viewport((412., 800.), 1.);
    step(rt);
    tap(rt, "mobile-sessions")?;
    step(rt);
    screenshot(rt, &dir.join("sessions.png"))?;
    tap(rt, "space-filter")?;
    tap(rt, &format!("space/{design}"))?;
    screenshot(rt, &dir.join("phone-picker.png"))?;
    tap(rt, "space-filter-done")?;
    ensure!(rt.find(&task).is_none() && rt.find(&second).is_some());
    tap(rt, "space-filter")?;
    tap(rt, "space-filter-all")?;
    rt.set_viewport((195., 640.), 1.);
    step(rt);
    tap(rt, "space-filter")?;
    screenshot(rt, &dir.join("narrow-picker.png"))?;
    super::visible_controls(
        rt,
        &["space-filter-all", "space-create", "space-filter-done"],
    )?;
    tap(rt, "space-filter-all")?;
    rt.set_viewport((1360., 840.), 1.);
    step(rt);
    super::tap_sidebar_new(rt, "new-session")?;
    wait(rt, |s| {
        s.snapshot
            .sessions
            .iter()
            .any(|space| space.label == "Shell fixture" && !space.blocks.is_empty())
    })
    .context("Create a named space with a shell")?;
    println!(
        "PASS space filters, launch destination, empty spaces, background moves, contextual shells, split transfers and Sessions"
    );
    Ok(())
}
