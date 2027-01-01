//! Sample the actual touch route, starting with the first frame after release.
use super::*;
use crate::ui::Drawer;

fn touch(rt: &mut Runtime<State>, key: &str, time: &mut f64) -> Result<()> {
    let (x, y) = rt
        .find(key)
        .with_context(|| format!("Missing touch target {key}"))?;
    rt.touch(1, rune::TouchPhase::Started, x, y, *time);
    rt.frame(1.0 / 60.0);
    *time += 0.05;
    rt.touch(1, rune::TouchPhase::Ended, x, y, *time);
    *time += 0.5;
    rt.frame(1.0 / 60.0);
    Ok(())
}

fn settle(rt: &mut Runtime<State>) {
    for _ in 0..20 {
        rt.frame(1.0 / 60.0);
    }
}

// Sample the live touch route, including polls that run alongside the first tap.
pub(super) fn slide(
    rt: &mut Runtime<State>,
    time: &mut f64,
    dir: &Path,
    from: &str,
    to: &str,
    reduced: bool,
) -> Result<()> {
    settle(rt);
    let rect = |rt: &Runtime<State>, key: &str| {
        rt.presented(key)
            .map(|p| p.0)
            .with_context(|| format!("Missing {key}"))
    };
    let start = rect(rt, &format!("{from}/selection"))?;
    let end = rect(rt, to)?;
    let center = |r: [f32; 4]| r[0] + r[2] / 2.;
    touch(rt, to, time)?;
    let mut previous = 0.;
    for frame in 0..10 {
        let fill = rect(rt, &format!("{to}/selection"))?;
        let line = rect(rt, &format!("{to}/underline"))?;
        let progress = (center(fill) - center(start)) / (center(end) - center(start));
        ensure!(
            rect(rt, to)? == end
                && fill[1] == end[1]
                && fill[3] == end[3]
                && (center(line) - center(fill)).abs() < 0.1
                && line[2] == 16.
                && (line[1] + line[3] - (fill[1] + fill[3] - 1.)).abs() < 0.1,
            "{to} moved off track at frame {frame}: {start:?} -> {end:?}, {fill:?}, {line:?}"
        );
        if reduced || frame >= 8 {
            ensure!(fill == end, "{to} did not settle at frame {frame}");
        } else {
            ensure!(
                progress >= previous && (frame != 0 || (0.1..0.4).contains(&progress)),
                "{to} skipped its slide at frame {frame}: {progress}"
            );
        }
        if !reduced && frame == 1 {
            capture_presented(rt, &dir.join(format!("slide-{}.png", to.replace('/', "-"))))?;
        }
        previous = progress;
        rt.frame(1. / 60.);
    }
    Ok(())
}

fn check_workspace_exit(
    rt: &mut Runtime<State>,
    page: &str,
    outgoing: (&str, &str),
    reduced: bool,
    dir: &Path,
) -> Result<()> {
    let (title, body) = outgoing;
    let mut previous = 0.0;
    for frame in 0..20 {
        let elements = rt.elements();
        let find = |key: &str| elements.iter().find(|e| e.key.as_deref() == Some(key));
        if let Some(panel) = find("compact-drawer") {
            ensure!(
                !reduced && panel.exiting && panel.rect[0] < previous && frame < 19,
                "Drawer should slide off the left edge over {page}, frame {frame}"
            );
            previous = panel.rect[0];
            ensure!(
                find("compact-drawer-title").is_some_and(|e| e.text.as_deref() == Some(title))
                    && find("workspace-tabs").is_some_and(|e| e.exiting)
                    && find(body).is_some_and(|e| e.exiting),
                "Drawer changed from {title} while closing over {page}, frame {frame}"
            );
            if frame == 4 {
                let from = title.to_ascii_lowercase().replace(' ', "-");
                capture_presented(rt, &dir.join(format!("switch-{from}-{page}.png")))?;
            }
        } else {
            ensure!(reduced || frame > 4, "Drawer vanished on the way to {page}");
        }
        rt.frame(1.0 / 60.0);
    }
    Ok(())
}

pub(super) fn run(mut state: State, dir: &Path) -> Result<()> {
    state.last_server_read = Some(0);
    // Avoid GPU-only rotation in the sample frames, while keeping real drawer motion.
    Arc::make_mut(&mut state.snapshot.sessions)[0].blocks[0].statuses[0].state = "done".into();
    // Returning to Command with a pending question refreshes relative ages
    // in the same frame as the tab press, just as a live workspace does.
    state.attention.questions.push(collie::server_api::Question {
        asynchronous: false,
        id: "other-task".into(),
        target: collie::backend::Target {
            session: "session:demo".into(),
            block: "block:review".into(),
        },
        agent: None,
        body: "Ready for review?".into(),
        created: 1,
        kind: "question".into(),
        review: None,
        details: None,
    });
    let size = (412.0, 800.0);
    let spec = rune::AppSpec {
        families: ("Inter", "ui-monospace"),
        // The real same-frame poll merges focus changes with the tap.
        poll: Some(poll),
        on_key: Some(crate::client_key),
        ..rune::AppSpec::new("Collie drawer motion", size, crate::init, |s, cx| {
            ui::view_for_device(s, cx, true)
        })
    };
    let mut rt = rune::App::new(spec)
        .init(move || state)
        .headless_runtime(size, Env::new(true, 1.0));
    cpu_boot::attach_text(&mut rt.text.atlas);
    let mut time = 0.0;
    settle(&mut rt);
    touch(&mut rt, "mobile-details", &mut time)?;
    settle(&mut rt);
    slide(
        &mut rt,
        &mut time,
        dir,
        "attention-all",
        "attention-current",
        false,
    )?;
    slide(
        &mut rt,
        &mut time,
        dir,
        "attention-current",
        "attention-all",
        false,
    )?;
    touch(&mut rt, "close-compact-drawer", &mut time)?;
    settle(&mut rt);
    let mut failures = Vec::new();
    for reduced in [false, true] {
        rt.set_system_reduced_motion(reduced);
        settle(&mut rt);
        for side in [Drawer::Sessions, Drawer::Details] {
            for (route, page, outgoing) in [
                ("show-today", "today", ("Sessions", "block/block:demo")),
                ("today-command", "command", ("Today", "mobile-today-sidebar")),
                ("show-review", "review", ("Sessions", "block/block:demo")),
                ("review-back", "command", ("Review queue", "review-queue")),
                ("show-today", "today", ("Sessions", "block/block:demo")),
                ("show-review", "review", ("Today", "mobile-today-sidebar")),
                ("show-epic", "epic", ("Review queue", "review-queue")),
                ("workspace-command", "command", ("Epics", "epic-index")),
            ] {
                touch(&mut rt, "mobile-sessions", &mut time)?;
                settle(&mut rt);
                touch(&mut rt, route, &mut time)?;
                if side == Drawer::Sessions {
                    check_workspace_exit(&mut rt, page, outgoing, reduced, dir)?;
                } else {
                    settle(&mut rt);
                }
                visible_controls(&rt, &["mobile-sessions", "mobile-details"])?;
                ensure!(rt.state.compact_drawer.is_none());
                for round in 1..=2 {
                    touch(&mut rt, side.trigger(), &mut time)?;
                    let ([left, _, width, _], _) = rt
                        .presented("compact-drawer-overlay")
                        .context("Missing workspace overlay")?;
                    let mut trace = Vec::new();
                    for n in 0..18 {
                        let ([x, _, w, _], opacity) = rt
                            .presented("compact-drawer")
                            .context("Drawer not mounted")?;
                        let amount = if side == Drawer::Sessions {
                            x + w - left
                        } else {
                            left + width - x
                        };
                        trace.push(amount.round() as i32);
                        if !reduced && round == 1 && page == "today" && matches!(n, 0 | 3 | 15) {
                            capture_presented(
                                &mut rt,
                                &dir.join(format!("{page}-{}-{n}.png", side.trigger())),
                            )?;
                        }
                        ensure!(opacity > 0.0, "Drawer invisible");
                        let (_, heading) = rt.presented("compact-drawer-header").context("Drawer heading")?;
                        ensure!(heading + 0.01 >= opacity, "{page} drawer heading faded to {heading} inside panel at {opacity} on frame {n}, reduced={reduced}");
                        if reduced {
                            ensure!(opacity >= 0.99, "Reduced motion faded {page} drawer frame {n} to {opacity}");
                        }
                        rt.frame(1.0 / 60.0);
                    }
                    let label =
                        format!("{page} {} reduced={reduced} round={round}", side.trigger());
                    println!("{label}: {trace:?}");
                    let first_frame_ok = if reduced {
                        trace[0] == 320
                    } else {
                        0 < trace[0] && trace[0] < trace[3] && trace[3] < 320
                    };
                    if !first_frame_ok
                        || trace[17] != 320
                        || !trace.windows(2).all(|w| w[1] >= w[0])
                    {
                        failures.push(label);
                    }
                    visible_controls(&rt, &["close-compact-drawer"])?;
                    touch(&mut rt, "close-compact-drawer", &mut time)?;
                    settle(&mut rt);
                }
            }
        }
    }
    ensure!(
        failures.is_empty(),
        "Unexpected opening motion: {failures:?}"
    );
    rt.update(|s, _| crate::servers::demo(s));
    // Demo mode has no agent service. Open the shared launcher through
    // New shell, then switch to an agent without touching a text field.
    for key in ["mobile-sessions", "sidebar-new", "new-shell", "choose-claude"] {
        touch(&mut rt, key, &mut time)?;
        settle(&mut rt);
    }
    screenshot(&mut rt, &dir.join("new-task.png"))?;
    ensure!(focused(&rt, "choose-claude"), "Touch launch must leave the keyboard closed");
    visible_controls(&rt, &["launch-server/mac", "launch-destination", "choose-shell", "launch-prompt"])?;
    let host = rt.presented("launch-server/mac").unwrap().0;
    let space = rt.presented("launch-destination").unwrap().0;
    ensure!((host[1] - space[1]).abs() < 4., "Host and space should share a row");
    rt.set_viewport((256., 640.), 1.);
    settle(&mut rt);
    screenshot(&mut rt, &dir.join("new-task-narrow.png"))?;
    visible_controls(&rt, &["launch-server/mac", "launch-destination", "choose-shell", "launch-choose-repo"])?;
    rt.set_viewport(size, 1.);
    settle(&mut rt);
    for key in ["choose-shell", "choose-claude"] {
        touch(&mut rt, key, &mut time)?;
        settle(&mut rt);
        ensure!(focused(&rt, key), "Switching to {key} should keep focus off editors");
    }
    touch(&mut rt, "launch-name", &mut time)?;
    rt.set_keyboard_inset(485.);
    settle(&mut rt);
    ensure!(focused(&rt, "launch-name"));
    rt.ime(rune::Ime::Commit("Resume rendering work".into()));
    settle(&mut rt);
    visible_controls(&rt, &["launch-name", "launch-cancel", "launch-start"])?;
    screenshot(&mut rt, &dir.join("new-task-keyboard.png"))?;
    rt.set_keyboard_inset(0.);
    settle(&mut rt);
    visible_controls(&rt, &["launch-server/mac", "launch-destination"])?;
    for reduced in [false, true] {
        rt.set_system_reduced_motion(reduced);
        settle(&mut rt);
        for (a, b) in [
            ("launch-server/", "launch-server/mac"),
            ("choose-claude", "choose-codex"),
        ] {
            slide(&mut rt, &mut time, dir, a, b, reduced)?;
            slide(&mut rt, &mut time, dir, b, a, reduced)?;
        }
    }
    Ok(())
}
