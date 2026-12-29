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
    for (block, next) in [(agent, format!("task-title/{agent}")), (other, remote_pill.clone())] {
        let icon = format!("task-provider/{block}");
        super::visible_controls(rt, &[&icon])?;
        let ([x, _, w, _], _) = rt.presented(&icon).context("Provider icon")?;
        let ([left, ..], _) = rt.presented(&next).context("Space or title")?;
        ensure!(x + w <= left, "Provider must precede the space and task title");
    }
    screenshot(rt, &dir.join("phone-custom.png"))?;
    tap(rt, "close-compact-drawer")?;
    rt.set_viewport((1360., 840.), 1.);
    step(rt);
    screenshot(rt, &dir.join("agents-desktop.png"))?;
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
    rt.update(|s, tx| s.begin_launch(tx));
    step(rt);
    ensure!(rt.state.launch.session.as_ref() == Some(&design));
    super::visible_controls(rt, &["choose-claude", "choose-codex"])?;
    screenshot(rt, &dir.join("launch-providers.png"))?;
    let saved = rt.state.command.interface_theme();
    rt.update(|s, tx| crate::command_ui::CommandView::set_interface_theme(s, crate::theme::Theme::Paper, tx));
    step(rt);
    screenshot(rt, &dir.join("launch-providers-light.png"))?;
    rt.update(|s, tx| {
        crate::command_ui::CommandView::set_interface_theme(s, saved, tx);
        s.cancel_launch(tx);
    });
    step(rt);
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
    ensure!(rt.find(&format!("task-provider/{shell}")).is_none());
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
    tap(rt, &format!("space-more/{design}"))?;
    ensure!(rt.resolve_popup(Some("remove-space")) ==
        Err(rune::PopupMenuError::Disabled("remove-space".into())));
    rt.resolve_popup(None)?;
    step(rt);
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
    let actions = |rt: &mut Runtime<State>, id: &str, item: &str| -> Result<()> {
        tap(rt, "space-filter")?;
        tap(rt, &format!("space-more/{id}"))?;
        rt.resolve_popup(Some(item))?;
        step(rt);
        Ok(())
    };
    actions(rt, home, "remove-space")?;
    ensure!(rt.find("remove-space-confirm").is_none(), "An untracked agent must block removal");
    tap(rt, "remove-space-cancel")?;
    actions(rt, remote, "rename-space")?;
    rt.paste("Experiment");
    step(rt);
    tap(rt, "rename-save")?;
    wait(rt, |s| s.snapshot.sessions.iter().any(|space| space.session_id == remote && space.label == "Experiment"))?;
    actions(rt, remote, "remove-space")?;
    ensure!(super::focused(rt, "remove-space-cancel"));
    screenshot(rt, &dir.join("remove-shell.png"))?;
    tap(rt, "remove-space-cancel")?;
    ensure!(rt.state.snapshot.sessions.iter().any(|space| space.session_id == remote && space.blocks.len() == 1));
    actions(rt, remote, "remove-space")?;
    tap(rt, "remove-space-confirm")?;
    wait(rt, |s| !s.snapshot.sessions.iter().any(|space| space.session_id == remote))
        .context("Remove the renamed Space and stop its terminal")?;
    ensure!(rt.state.snapshot.selected.as_ref().is_some_and(|t| t.block == split.block));
    tap(rt, "space-filter")?;
    tap(rt, "space-create")?;
    rt.paste("Empty");
    step(rt);
    tap(rt, "rename-save")?;
    wait(rt, |s| s.snapshot.sessions.iter().any(|space| space.label == "Empty"))?;
    let empty = rt.state.snapshot.sessions.iter().find(|space| space.label == "Empty").unwrap().session_id.clone();
    actions(rt, &empty, "remove-space")?;
    tap(rt, "remove-space-confirm")?;
    wait(rt, |s| !s.snapshot.sessions.iter().any(|space| space.session_id == empty))?;
    println!("PASS Space menu, default and untracked safeguards, rename, cancel, shell and empty removal");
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

pub(super) fn tracked(rt: &mut Runtime<State>, dir: &Path, fixture: &str) -> Result<()> {
    let [agent, space, default]: [String; 3] = serde_json::from_str(fixture)?;
    wait(rt, |s| s.tracked_agent(&agent).is_some() && s.snapshot.sessions.iter()
        .any(|r| r.session_id == space && r.blocks.len() == 2))?;
    if !rt.state.attention.default_spaces.is_empty() {
        rt.update(|s, tx| s.begin_launch(tx));
        step(rt);
        ensure!(rt.state.launch.session.as_ref() == Some(&default) && !rt.state.launch.new_session);
        screenshot(rt, &dir.join("default-launch.png"))?;
        tap(rt, "launch-destination")?;
        rt.resolve_popup(Some(&format!("space/{space}")))?;
        step(rt);
        ensure!(rt.state.launch.session.as_ref() == Some(&space));
        rt.update(|s, tx| s.cancel_launch(tx));
        step(rt);
    }
    let show = |rt: &mut Runtime<State>| -> Result<()> {
        tap(rt, "space-filter")?;
        tap(rt, &format!("space-more/{space}"))?;
        rt.resolve_popup(Some("remove-space"))?;
        step(rt);
        super::visible_controls(rt, &["remove-space-confirm", "remove-space-cancel"])
    };
    let stale = "a".repeat(32);
    let replace = |rt: &mut Runtime<State>, from: &str, to: &str| {
        rt.update(|s, _| {
            if let Some(owner) = s.attention.agents.iter_mut().find(|a| a.id == from) {
                owner.id = to.to_owned();
            }
        });
        step(rt);
    };
    replace(rt, &agent, &stale);
    show(rt)?;
    tap(rt, "remove-space-confirm")?;
    for _ in 0..150 {
        step(rt);
        if rt.find("remove-space-cancel").is_some() { break; }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    ensure!(rt.find("remove-space-confirm").is_none());
    screenshot(rt, &dir.join("failed-archive.png"))?;
    tap(rt, "remove-space-cancel")?;
    replace(rt, &stale, &agent);
    wait(rt, |s| s.tracked_agent(&agent).is_some() && s.snapshot.sessions.iter()
        .any(|r| r.session_id == space && r.blocks.len() == 2))?;
    rt.set_viewport((412.,800.), 1.);
    step(rt);
    tap(rt, "mobile-sessions")?;
    for _ in 0..24 { step(rt); }
    show(rt)?;
    screenshot(rt, &dir.join("remove-mixed.png"))?;
    tap(rt, "remove-space-confirm")?;
    if let Err(e) = wait(rt, |s| !s.snapshot.sessions.iter().any(|r| r.session_id == space)) {
        screenshot(rt, &dir.join("remove-error.png"))?;
        return Err(e).context("Archive the tracked conversation, stop its neighboring shell and remove the Space");
    }
    wait(rt, |s| s.archive.find_agent(&agent).is_some()).context("Agent missing from Archive")?;
    let at = rt.state.archive.find_agent(&agent).unwrap().archived_at.unwrap();
    rt.update(|s,_| s.resume_agent(&agent, at));
    wait(rt, |s| s.tracked_agent(&agent).is_some_and(|a| a.archived_at.is_none() && a.target.session == default))
        .context("Resume the archived agent in the default Space")?;
    println!("PASS failed archive preserves shells and confirmed removal resumes into the default Space");
    Ok(())
}
