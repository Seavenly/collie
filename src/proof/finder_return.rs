//! Returning to a live task and browsing the archive on the same phone.
use super::*;
use crate::command_ui::navigation;

pub(super) fn run(rt: &mut Runtime<State>, dir: &Path) -> Result<()> {
    let current = rt
        .state
        .snapshot
        .selected
        .clone()
        .context("Demo terminal")?;
    let previous = collie::backend::Target {
        session: current.session.clone(),
        block: "block:review".into(),
    };
    rt.set_viewport((360.0, 780.0), 1.0);
    rt.update(|s, _| {
        s.last_server_read = Some(0);
        s.attention_loaded = true;
        s.snapshot.selected = Some(previous.clone());
        navigation::observe(s);
        s.snapshot.selected = Some(current.clone());
        navigation::observe(s);
    });
    step(rt);
    tap(rt, "show-finder")?;
    screenshot(rt, &dir.join("finder-previous.png"))?;
    let first = search_highlight(rt, "finder-input", "finder-results")?;
    ensure!(
        first.as_deref() == Some("finder-result/block:review"),
        "Previous terminal missing: {first:?}"
    );
    ensure!(rt.elements().iter().any(|el| {
        el.key.as_deref() == Some("finder-context/block:review")
            && el
                .text
                .as_deref()
                .is_some_and(|text| text.starts_with("Previous · "))
    }));
    rt.key(Key::Down.into());
    step(rt);
    let second = search_highlight(rt, "finder-input", "finder-results")?;
    ensure!(second.as_deref() == Some("finder-result/block:demo"));
    tap(rt, "finder-commands")?;
    rt.set_viewport((256., 780.), 1.);
    step(rt);
    tap(rt, "palette-tasks")?;
    ensure!(search_highlight(rt, "finder-input", "finder-results")? == second);
    visible_controls(rt, &["finder-result/block:demo"])?;
    screenshot(rt, &dir.join("finder-return-selection.png"))?;
    rt.set_viewport((360., 780.), 1.);
    rt.key(Key::Up.into());
    step(rt);
    ensure!(search_highlight(rt, "finder-input", "finder-results")? == first);
    rt.set_keyboard_inset(600.0);
    step(rt);
    screenshot(rt, &dir.join("finder-filter-keyboard.png"))?;
    visible_controls(
        rt,
        &[
            "finder-input",
            "finder-all",
            "finder-inbox",
            "finder-pinned",
            "finder-working",
            "finder-result/block:review",
        ],
    )?;
    tap(rt, "finder-working")?;
    ensure!(focused(rt, "finder-input"));
    visible_controls(rt, &["finder-result/block:demo"])?;
    ensure!(rt.find("finder-result/block:review").is_none());
    rt.paste("Codex");
    step(rt);
    visible_controls(rt, &["finder-clear"])?;
    tap(rt, "finder-clear")?;
    ensure!(focused(rt, "finder-input") && rt.find("finder-clear").is_none());
    ensure!(rt.find("finder-result/block:review").is_none(), "Clearing the query removed Working");
    tap(rt, "finder-all")?;
    ensure!(search_highlight(rt, "finder-input", "finder-results")? == first);
    // The same task field is the entry point for Commands on a phone.
    rt.paste("agent usage");
    step(rt);
    screenshot(rt, &dir.join("finder-empty.png"))?;
    rt.set_viewport((195., 780.), 1.);
    step(rt);
    screenshot(rt, &dir.join("finder-empty-narrow.png"))?;
    let field = rt.presented("finder-input").context("Narrow search input")?.0;
    ensure!(field[2] >= 84., "Leave room for query and clear control: {field:?}");
    rt.set_viewport((360., 780.), 1.);
    step(rt);
    visible_controls(rt, &["finder-search-commands"])?;
    tap(rt, "finder-search-commands")?;
    visible_controls(rt, &["palette-command/agent-usage"])?;
    ensure!(rt.find("usage-dialog").is_none() && focused(rt, "palette-query"));
    screenshot(rt, &dir.join("finder-usage.png"))?;
    rt.set_viewport((195., 780.), 1.);
    step(rt);
    screenshot(rt, &dir.join("finder-usage-narrow.png"))?;
    let field = rt.presented("palette-query").context("Narrow search input")?.0;
    ensure!(field[2] >= 84., "Leave room for query and clear control: {field:?}");
    rt.set_viewport((360., 780.), 1.);
    step(rt);
    tap(rt, "palette-clear")?;
    ensure!(focused(rt, "palette-query") && rt.find("palette-clear").is_none());
    tap(rt, "palette-tasks")?;
    ensure!(focused(rt, "finder-input"));
    ensure!(
        accessibility_node(&rt.accessibility_json(), "finder-input").unwrap()["value"]
            == "agent usage"
    );
    tap(rt, "finder-close")?;
    tap(rt, "show-finder")?;
    for key in [Key::Down, Key::Up] {
        rt.key(key.into());
        step(rt);
    }
    ensure!(search_highlight(rt, "finder-input", "finder-results")? == first);
    tap(rt, "finder-commands")?;
    let sessions = rt.state.snapshot.sessions.clone();
    rt.update(|s, _| {
        for session in Arc::make_mut(&mut s.snapshot.sessions) {
            session
                .blocks
                .retain(|block| block.block_id != previous.block);
        }
    });
    step(rt);
    tap(rt, "palette-tasks")?;
    screenshot(rt, &dir.join("finder-lost-selection.png"))?;
    rt.key(Key::Enter.into());
    step(rt);
    ensure!(focused(rt, "finder-input"), "Enter opened a replacement for a vanished task");
    ensure!(search_highlight(rt, "finder-input", "finder-results")?.is_none());
    rt.key(Key::Down.into());
    step(rt);
    ensure!(search_highlight(rt, "finder-input", "finder-results")? == second);
    tap(rt, "finder-close")?;
    rt.update(|s, _| s.snapshot.sessions = sessions);
    step(rt);
    tap(rt, "show-finder")?;
    rt.update(|s, _| crate::command_ui::traffic::fixture(s, 128_600_000, 120));
    rt.paste("data saver");
    step(rt);
    rt.key(Key::Enter.into());
    step(rt);
    visible_controls(rt, &["palette-command/data-usage"])?;
    ensure!(rt.find("shortcuts-dialog").is_none());
    tap(rt, "palette-close")?;
    tap(rt, "show-finder")?;
    rt.set_viewport((195., 780.), 1.);
    step(rt);
    for _ in 0..10 {
        if focused(rt, "finder-working") { break; }
        rt.key(Key::Tab.into());
        step(rt);
    }
    for _ in 0..16 { step(rt); }
    screenshot(rt, &dir.join("finder-filter-focus.png"))?;
    ensure!(focused(rt, "finder-working"), "Keyboard should reach the last task filter");
    visible_controls(rt, &["finder-working"])?;
    rt.key(Key::Enter.into());
    step(rt);
    ensure!(focused(rt, "finder-input"));
    // Fold or float the keyboard after choosing a scope. The filter strip
    // no longer fits, but the active filter still limits the same query.
    rt.paste("Codex");
    step(rt);
    tap(rt, "finder-commands")?;
    rt.paste("rename");
    rt.set_keyboard_inset(460.);
    step(rt);
    tap(rt, "palette-tasks")?;
    ensure!(focused(rt, "finder-input"));
    screenshot(rt, &dir.join("finder-return-filter.png"))?;
    ensure!(rt.find("finder-result/block:review").is_none(), "Commands lost Working filter");
    visible_controls(rt, &["finder-working"])?;
    rt.set_keyboard_inset(600.);
    rt.set_viewport((195., 760.), 1.);
    step(rt);
    screenshot(rt, &dir.join("finder-scope-narrow.png"))?;
    let field = rt.presented("finder-input").context("Filtered search input")?.0;
    ensure!(field[2] >= 84., "Scope overlaps query: {field:?}");
    rt.set_viewport((280.0, 760.0), 1.0);
    step(rt);
    screenshot(rt, &dir.join("finder-short-scope.png"))?;
    visible_controls(rt, &["finder-input", "finder-clear-scope", "finder-close"])?;
    ensure!(rt.find("finder-result/block:review").is_none());
    tap(rt, "finder-clear-scope")?;
    visible_controls(rt, &["finder-result/block:review", "finder-commands"])?;
    ensure!(focused(rt, "finder-input"));
    ensure!(
        accessibility_node(&rt.accessibility_json(), "finder-input").unwrap()["value"] == "Codex"
    );
    tap(rt, "finder-close")?;
    rt.set_viewport((360.0, 780.0), 1.0);
    step(rt);
    tap(rt, "show-finder")?;
    rt.set_keyboard_inset(0.0);
    step(rt);
    rt.paste("Claude");
    step(rt);
    ensure!(search_highlight(rt, "finder-input", "finder-results")? != first);
    tap(rt, "finder-close")?;
    ensure!(rt.state.snapshot.selected.as_ref() == Some(&current));
    rt.update(|s, _| {
        for (id, provider, title) in [
            ("a", "codex", "Keep the composer anchored"),
            ("b", "claude", "Sidebar motion on first open after switching to Review"),
            ("c", "codex", "Earlier layout"),
        ] {
            s.attention.agents.push(
                serde_json::from_value(json!({
                    "id": id, "provider": provider, "title": title,
                    "session":"archive", "block":id, "archived_at":crate::ui::unix_time() - 45 * 86400,
                    "starting": false, "archive_hidden": id == "c",
                    "cwd":"/home/demo/collie", "archive_old": true
                }))
                .unwrap(),
            );
        }
        s.archive = Arc::new(s.attention.take_legacy_archive());
        s.archive_loaded = Some("proof".into());
    });
    step(rt);
    tap(rt, "mobile-details")?;
    select_inspector_panel(rt, "inspector-archive")?;
    // Allow Details to finish entering before checking the settled card.
    for _ in 0..15 {
        step(rt);
    }
    screenshot(rt, &dir.join("archive-folded.png"))?;
    tap(rt, "archive-search")?;
    rt.key(Key::Down.into());
    step(rt);
    visible_controls(rt, &["archive-selection/b"])?;
    let archive = rt.state.archive.clone();
    rt.update(|s, _| {
        s.archive_loaded = None;
        s.attention_loaded = false;
        s.archive_error = Some("The server could not load the archive. Check the Collie Server connection.".into());
    });
    rt.set_viewport((195., 780.), 1.);
    rt.set_keyboard_inset(500.);
    step(rt);
    screenshot(rt, &dir.join("archive-offline-narrow.png"))?;
    visible_controls(rt, &["archive-servers", "archive-search", "inspector-panel-picker"])?;
    ensure!(rt.find("archive-toggle-filters").is_none());
    rt.set_viewport((360., 780.), 1.);
    rt.set_keyboard_inset(0.);
    rt.update(|s, _| {
        s.archive_loaded = Some("proof".into());
        s.attention_loaded = true;
        s.archive_error = None;
    });
    step(rt);
    rt.update(|s, _| {
        s.attention.agents.extend(s.archive.agents.iter().cloned().map(|mut agent| {
            if agent.id == "b" {
                agent.archived_at = agent.archived_at.map(|at| at + 1);
            }
            agent
        }));
        s.archive = Arc::new(s.attention.take_legacy_archive());
    });
    step(rt);
    screenshot(rt, &dir.join("archive-replaced.png"))?;
    ensure!(rt.elements().iter().any(|item| item.key.as_deref() == Some("archive-title/b")
        && !item.text_cut), "Full archive title should fit in two lines");
    ensure!(rt.find("archive-selection/b").is_none(), "Selection moved to a new archive revision");
    ensure!(rt.find("archive-selection/a").is_none(), "Selection fell back to another task");
    let notice = rt.state.notice.clone();
    rt.key(Key::Enter.into());
    step(rt);
    ensure!(rt.state.notice == notice && focused(rt, "archive-search"));
    rt.key(Key::Down.into());
    step(rt);
    visible_controls(rt, &["archive-selection/b"])?;
    rt.update(|s, _| s.archive = archive);
    step(rt);
    rt.key(Key::Up.into());
    step(rt);
    visible_controls(rt, &["archive-selection/b"])?;
    rt.key(Key::Up.into());
    step(rt);
    visible_controls(rt, &["archive-selection/a"])?;
    rt.set_keyboard_inset(500.0);
    step(rt);
    screenshot(rt, &dir.join("archive-keyboard.png"))?;
    ensure!(
        focused(rt, "archive-search"),
        "Keyboard resize dropped archive search focus"
    );
    visible_controls(
        rt,
        &[
            "archive-search",
            "archive-toggle-filters",
            "agent-resume/a",
            "archive-visibility/a",
        ],
    )?;
    tap(rt, "archive-toggle-filters")?;
    visible_controls(
        rt,
        &["archive-claude", "archive-codex", "archive-hide-older"],
    )?;
    tap(rt, "archive-claude")?;
    visible_controls(rt, &["archive-search", "agent-resume/b"])?;
    ensure!(rt.find("agent-resume/a").is_none());
    tap(rt, "archive-search")?;
    rt.paste("no match");
    step(rt);
    visible_controls(rt, &["archive-search", "archive-clear"])?;
    ensure!(rt.find("agent-resume/b").is_none());
    tap(rt, "archive-clear")?;
    ensure!(focused(rt, "archive-search") && rt.find("archive-clear").is_none());
    visible_controls(rt, &["agent-resume/b"])?;
    ensure!(rt.find("agent-resume/a").is_none(), "Clearing search removed the provider filter");
    tap(rt, "archive-toggle-filters")?;
    tap(rt, "archive-hidden")?;
    tap(rt, "archive-search")?;
    rt.paste("Earlier layout");
    step(rt);
    screenshot(rt, &dir.join("archive-hidden-filter.png"))?;
    visible_controls(rt, &["archive-show-providers"])?;
    for width in [195., 256., 320.] {
        rt.set_viewport((width, 780.), 1.);
        step(rt);
        screenshot(rt, &dir.join(format!("archive-hidden-{width}.png")))?;
        visible_controls(rt, &["archive-search", "archive-toggle-filters", "archive-clear", "archive-show-providers",
            "connection-details", "show-agent-usage", "close-compact-drawer"])?;
        let input = rt.presented("archive-search").context("Query")?.0;
        let clear = rt.presented("archive-clear").context("Clear")?.0;
        ensure!(clear[0] - input[0] >= 106., "Archive query clipped at {width}");
    }
    rt.set_viewport((360., 780.), 1.);
    step(rt);
    tap(rt, "archive-show-providers")?;
    ensure!(focused(rt, "archive-search"));
    ensure!(accessibility_node(&rt.accessibility_json(), "archive-search")
        .context("Archive field")?["value"] == "Earlier layout");
    visible_controls(rt, &["archive-visibility/c"])?;
    ensure!(rt.find("agent-resume/c").is_none());
    tap(rt, "archive-clear")?;
    tap(rt, "archive-toggle-filters")?;
    tap(rt, "archive-hidden")?;
    tap(rt, "archive-toggle-filters")?;
    tap(rt, "archive-all")?;
    rt.set_keyboard_inset(580.0);
    step(rt);
    ensure!(
        focused(rt, "archive-search"),
        "Short IME dropped archive search focus"
    );
    rt.update(|_, tx| tx.scroll_into_view_in("inspector-archive-scroll", "agent-resume/a"));
    for _ in 0..20 {
        step(rt);
    }
    screenshot(rt, &dir.join("archive-keyboard-actions.png"))?;
    visible_controls(rt, &["agent-resume/a", "archive-visibility/a"])?;
    rt.set_keyboard_inset(0.0);
    step(rt);
    let targets = [
        "archive-search",
        "archive-all",
        "archive-claude",
        "archive-codex",
        "archive-hidden",
        "archive-hide-older",
        "agent-resume/a",
        "agent-rename/a",
        "archive-visibility/a",
    ];
    visible_controls(rt, &targets)?;
    for key in targets {
        let (rect, _) = rt.presented(key).context("Missing archive control")?;
        ensure!(
            rect[2] >= 44.0 && rect[3] >= 44.0,
            "Touch target {key}: {rect:?}"
        );
    }
    android_back(rt);
    if rt.state.compact_drawer.is_some() {
        android_back(rt);
    }
    ensure!(rt.state.compact_drawer.is_none(), "Archive drawer still covers search");
    for _ in 0..15 {
        step(rt);
    }
    rt.update(|s, _| {
        for session in Arc::make_mut(&mut s.snapshot.sessions) {
            session
                .blocks
                .retain(|block| block.block_id != previous.block);
        }
    });
    step(rt);
    tap(rt, "show-finder")?;
    screenshot(rt, &dir.join("finder-after-archive.png"))?;
    ensure!(focused(rt, "finder-input"), "Finder failed to open after Archive");
    ensure!(
        rt.find("finder-result/block:review").is_none()
            && !rt.elements().iter().any(|item| item
                .text
                .as_deref()
                .is_some_and(|text| text.starts_with("Previous · "))),
        "Closing a terminal must retire its Previous suggestion"
    );
    println!("PASS live and closed previous terminal, filtered search and archive touch controls");
    Ok(())
}
