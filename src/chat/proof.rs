use super::*;
use crate::{
    proof::{screenshot, step, tap},
    ui,
};
use anyhow::{Context, Result, ensure};
use collie_protocol::chat::Kind;
use rune::{Env, render::cpu_boot};
use std::{path::Path, sync::Arc};

fn feature_invitation(rt: &mut rune::Runtime<State>, dir: &Path) -> Result<()> {
    for (width, height) in [(1380., 880.), (510., 430.), (256., 700.)] {
        rt.set_viewport((width, height), 1.);
        rt.update(|s, tx| {
            crate::workflows_ui::proof(s, serde_json::json!({
                "flock":"feature", "operation":"feature_preview", "receipt":"demo", "invitation":"demo",
                "goal":"Resume interrupted uploads when the phone switches networks without sending the same file twice.",
                "repo":"/workspace/mobile", "branch":"feature/resume-uploads", "baseSha":"8d15862ea133",
                "execution":{"name":"Default","calls":128}, "gated":true, "dirty":true,
                "gate":{"suiteCmd":"cargo test --locked --workspace","timeoutSec":900},
                "brief":{
                    "description":"Context\nSwitching from Wi-Fi to cellular can interrupt large uploads.\nThe current client starts again at the beginning of the file.\nGoal\nContinue from the last confirmed chunk.\nAcceptance criteria\nRecover when the connection returns.\nNever create a duplicate.\nOut of scope\nChanging server storage.\nNotes\nKeep the progress indicator visible while waiting for a connection.",
                    "acceptance":[{"id":"A1","text":"After reconnecting, send only the chunks the server has not acknowledged."},{"id":"A2","text":"If the last chunk reached the server before the interruption, show the completed upload without creating a duplicate."}],
                    "constraints":["Keep the existing upload protocol.","Support both Wi-Fi and cellular connections."],
                    "exclusions":["Changes to server storage."]
                }
            }));
            tx.scroll_to_instant("flow-scroll", 0., 0.);
        });
        for _ in 0..10 {
            step(rt);
        }
        screenshot(rt, &dir.join(format!("feature-invitation-{width}.png")))?;
        let dismiss = rt.presented("flock-dismiss").context("Missing Dismiss")?.0;
        let approve = rt.presented("flock-approve").context("Missing approval")?.0;
        ensure!(
            (dismiss[2] - approve[2]).abs() <= 1.
                && dismiss[3] == approve[3]
                && approve[1] + approve[3] <= height,
            "Unbalanced approval controls at {width}: {dismiss:?} {approve:?}"
        );
        ensure!(rt.find("flock-description-body").is_none());
        rt.update(|_, tx| tx.scroll_into_view_in("flow-scroll", "flock-description"));
        for _ in 0..12 {
            step(rt);
        }
        tap(rt, "flock-description")?;
        rt.update(|_, tx| tx.scroll_into_view_in("flow-scroll", "flock-description-body"));
        for _ in 0..12 {
            step(rt);
        }
        ensure!(
            rt.find("flock-description-body").is_some(),
            "Missing full description"
        );
        screenshot(rt, &dir.join(format!("feature-description-{width}.png")))?;
        rt.update(crate::workflows_ui::close);
        rt.update(|s, _| crate::workflows_ui::proof(s, serde_json::json!({
            "receipt":"demo", "proposal":"proposal-demo", "fixture":true,
            "program":"adhoc", "target":"input", "plan":"Summarize upload retries."
        })));
        for _ in 0..6 { step(rt); }
        screenshot(rt, &dir.join(format!("workflow-invitation-{width}.png")))?;
        let reject = rt
            .presented("wf-reject")
            .context("Missing workflow Dismiss")?
            .0;
        let start = rt
            .presented("flow-start")
            .context("Missing workflow approval")?
            .0;
        ensure!(
            (reject[2] - start[2]).abs() <= 1. && start[2] > 120. && start[1] + start[3] <= height,
            "Workflow controls at {width}: {reject:?} {start:?}"
        );
        rt.update(crate::workflows_ui::close);
    }
    Ok(())
}

/// Model, effort and context use at desktop, split and phone widths.
fn status_views(rt: &mut rune::Runtime<State>, dir: &Path) -> Result<()> {
    let before = rt.state.chat.as_ref().unwrap().usage.clone();
    for (name, model, effort, tokens, window) in [
        ("claude", "claude-opus-5-6", Some("medium"), Some(126_431), Some(1_000_000)),
        ("full", "gpt-6.3-astra", Some("xhigh"), Some(251_000), Some(272_000)),
        ("unknown", "claude-haiku-5-5", None, Some(48_200), None),
    ] {
        rt.update(|s, _| s.chat.as_mut().unwrap().usage = collie_protocol::chat::Usage {
            model: Some(model.into()), effort: effort.map(Into::into), tokens, window,
        });
        for width in [1380., 760., 412., 256.] {
            rt.set_viewport((width, 820.), 1.);
            for _ in 0..8 { step(rt); }
            screenshot(rt, &dir.join(format!("chat-status-{name}-{width}.png")))?;
            // Desktop Chat has a line above the draft. Touch layouts use the draft handle.
            let desk = rt.find("chat-status").is_some();
            ensure!(desk == (width == 1380. || width == 256.), "Status line at {width}");
            if desk {
                let rect = |key: &str| rt.presented(key).map(|p| p.0).with_context(|| format!("Missing {key}"));
                let bar = rect("chat-status")?;
                let (model, context) = (rect("chat-status-model")?, rect("chat-status-context")?);
                ensure!(bar[1] + bar[3] <= rect("compact-composer-controls")?[1] + 0.5, "Status below the draft at {width}");
                ensure!(model[0] >= bar[0] && model[0] + model[2] <= context[0]
                    && context[0] + context[2] <= bar[0] + bar[2] + 0.5,
                    "Status overlaps at {width}: {bar:?} {model:?} {context:?}");
            }
        }
    }
    rt.update(|s, _| s.chat.as_mut().unwrap().usage = before);
    Ok(())
}

pub(crate) fn run(mut state: State, dir: &Path) -> Result<()> {
    Arc::make_mut(&mut state.snapshot.sessions)[0].blocks[0].statuses[0].state = "done".into();
    let target = state.snapshot.selected.clone().context("Demo terminal")?;
    state.attention.agents.retain(|a| a.target != target);
    let registered = serde_json::from_value(serde_json::json!({
        "id":"chat-demo","cwd":"/workspace","provider":"codex","title":"Recover interrupted uploads","session":target.session,"block":target.block,"starting":false
    }))?;
    let previous = state.snapshot.sessions[0].blocks[0].statuses.clone();
    Arc::make_mut(&mut state.snapshot.sessions)[0].blocks[0].statuses = serde_json::from_value(serde_json::json!([{
        "app":"codex","effective_app":"codex","state":"idle","owner":{"name":"collie-server","pid":1234}
    }]))?;
    let status = &mut Arc::make_mut(&mut state.snapshot.sessions)[0].blocks[0].statuses[0];
    let owner = status.owner.take();
    ensure!(!available(&state), "An app name alone must not enable Chat");
    Arc::make_mut(&mut state.snapshot.sessions)[0].blocks[0].statuses[0].owner = owner;
    state
        .compact_drafts
        .insert(target.clone(), TextEdit::new("Keep my notes"));
    let size = (412., 820.);
    let spec = rune::AppSpec {
        families: ("Inter", "ui-monospace"),
        on_key: Some(crate::client_key),
        poll: Some(crate::poll),
        ..rune::AppSpec::new("Chat", size, crate::init, |s, cx| {
            let touch = cx.window_size().0 < 1200.;
            ui::view_for_device(s, cx, touch)
        })
    };
    let mut rt = rune::App::new(spec)
        .init(move || state)
        .in_window_popup_menus(true)
        .on_popup_menu(ui::show_popup_menu)
        .headless_runtime(size, Env::new(true, 1.));
    cpu_boot::attach_text(&mut rt.text.atlas);
    for _ in 0..10 {
        step(&mut rt);
    }
    ensure!(rt.find("chat-toggle").is_some(), "New Codex launch has no Chat button before registration");
    tap(&mut rt, "chat-toggle")?;
    ensure!(visible(&rt.state) && rt.find("compact-terminal-input").is_some());
    screenshot(&mut rt, &dir.join("chat-before-registration.png"))?;
    const FIRST: &str = "Can we resume an upload after the phone switches networks?";
    rt.update(|s, tx| {
        let _ = sent(s, &target, FIRST, tx);
        receipt(s, &target, FIRST, true);
        Arc::make_mut(&mut s.snapshot.sessions)[0].blocks[0].statuses[0].state = "working".into();
    });
    for _ in 0..6 { step(&mut rt); }
    ensure!(visible(&rt.state) && rt.find("chat-outgoing/0").is_some());
    rt.update(move |s, _| {
        Arc::make_mut(&mut s.snapshot.sessions)[0].blocks[0].statuses = previous;
        s.attention.agents.push(registered);
    });
    for _ in 0..6 { step(&mut rt); }
    ensure!(visible(&rt.state) && rt.state.chat.as_ref().unwrap().owner == "chat-demo");
    ensure!(rt.state.compact_drafts[&target].text == "Keep my notes");
    ensure!(rt.state.chat.as_ref().unwrap().outbox.len() == 1);
    let entries = [
        (Kind::User, "", FIRST, ""),
        (
            Kind::Progress,
            "",
            "I’ll check how the client handles an interrupted transfer.",
            "",
        ),
        (Kind::Tool, "Read", "src/worker/upload.rs", "r"),
        (
            Kind::Patch,
            "Edit",
            "src/worker/upload.rs\n-let start = 0;\n+let start = confirmed;",
            "p",
        ),
        (Kind::Result, "Output", "Applied successfully", "p"),
        (Kind::Tool, "Run", "cargo test upload", "test"),
        (Kind::Result, "Output", "3 passed, 0 failed", "test"),
        (
            Kind::Assistant,
            "",
            "**Uploads now resume** from the last confirmed byte. The client checks that the file hasn’t changed before continuing.\n\n- Tested a Wi-Fi handoff\n- Verified a changed file starts over\n\nRun the focused checks with `cargo test upload`.",
            "",
        ),
    ];
    rt.update(move |s, _| {
        let c = s.chat.as_mut().unwrap();
        let mut page = Page {
            generation: "first".into(), start: 0, end: entries.len() as u64,
            source_end: entries.len() as u64, newer: false,
            entries: vec![], usage: Default::default(),
        };
        for (index, (kind, title, body, call)) in entries.into_iter().enumerate() {
            page.entries.push(Entry {
                kind,
                title: title.into(),
                text: body.into(),
                call: call.into(),
                // A past year keeps the gallery stamp independent of today's date.
                time: "2024-12-24T15:34:00Z".into(),
                offset: index as u64,
                index: 0,
                failed: false,
                images: 0,
                recorded: false,
                preview: false,
            });
        }
        c.merge(page);
    });
    let chat = rt.state.chat.as_ref().unwrap();
    ensure!(chat.outbox.is_empty() && chat.entries.iter().filter(|e| e.text == FIRST).count() == 1);
    for _ in 0..8 {
        step(&mut rt);
    }
    screenshot(&mut rt, &dir.join("chat-phone.png"))?;
    ensure!(rt.find("terminal-attention").is_none());
    for reason in ["startup", "inbox"] {
        rt.update(move |s, _| {
            let a = s.attention.agents.iter_mut().find(|a| a.id == "chat-demo").unwrap();
            a.terminal_attention = Some(reason.into());
        });
        for _ in 0..4 { step(&mut rt); }
        ensure!(rt.find("terminal-attention").is_some(), "No dot for {reason}");
    }
    rt.update(|s, _| {
        s.attention.agents.iter_mut().find(|a| a.id == "chat-demo").unwrap().terminal_attention = None;
    });
    for _ in 0..4 { step(&mut rt); }
    ensure!(rt.find("terminal-attention").is_none(), "Stale Terminal dot");
    tap(&mut rt, "compact-terminal-input")?;
    rt.update(|s, _| s.compact_drafts.get_mut(&target).unwrap().clear());
    rt.ime(rune::Ime::Commit("/collie-ret".into()));
    for _ in 0..6 { step(&mut rt); }
    ensure!(rt.presented("completion-1").is_some(), "Both retro commands");
    screenshot(&mut rt, &dir.join("chat-retro-menu.png"))?;
    tap(&mut rt, "completion-0")?;
    ensure!(rt.state.compact_drafts[&target].text == "/collie-retro ");
    ensure!(rt.state.chat.as_ref().unwrap().outbox.is_empty());
    rt.update(|s, _| {
        s.compact_drafts.insert(target.clone(), TextEdit::new("Keep my notes"));
    });
    for _ in 0..5 { step(&mut rt); }
    // A prompt that ran a slash command shows the command as a chip.
    rt.update(|s, _| {
        let c = s.chat.as_mut().unwrap();
        let mut command = c.entries[0].clone();
        command.offset = c.entries.len() as u64;
        command.title = "/i-have-adhd".into();
        command.text = "/i-have-adhd give me an overview of where we stand".into();
        c.entries.push(command);
    });
    for _ in 0..8 {
        step(&mut rt);
    }
    ensure!(rt.find(&format!("chat-message/{}/0", entries.len())).is_some());
    screenshot(&mut rt, &dir.join("chat-command.png"))?;
    rt.update(|s, _| {
        s.chat.as_mut().unwrap().entries.pop();
    });
    for _ in 0..4 {
        step(&mut rt);
    }
    rt.pointer_move(0., 0.);
    let old = rt.state.chat.as_ref().unwrap().entries.clone();
    rt.update(|s, tx| {
        let c = s.chat.as_mut().unwrap();
        let mut boundary = c.entries[1].clone();
        boundary.kind = Kind::Notice;
        boundary.title = "Conversation compacted".into();
        boundary.text.clear();
        boundary.offset = 2;
        c.entries[2] = boundary;
        let mut prompt = c.entries[0].clone();
        prompt.offset = 1;
        prompt.text = "Can we merge the upload fix after the review?\n\nPlease check how it behaves on a slower connection and confirm that resuming the upload keeps all earlier bytes.".into();
        c.entries[1] = prompt;
        c.entries[0].kind = Kind::Assistant;
        c.entries[0].text = "Earlier conversation.\n\n".repeat(23);
        c.jumps = Default::default();
        c.jumps.observe(&Page {
            entries: c.entries.clone(), start: 0, end: c.end, source_end: c.end,
            generation: c.generation.clone(), newer: false, usage: Default::default(),
        });
        c.entries[7].text = "## Start reading here\n\n".to_owned()
            + &"One paragraph of a long answer. Check that the first line remains readable after the jump.\n\n".repeat(22);
        tx.scroll_to_bottom_instant(LOG);
    });
    for _ in 0..10 { step(&mut rt); }
    screenshot(&mut rt, &dir.join("chat-jump-bottom.png"))?;
    let rect = |key: &str| rt.elements().into_iter().find(|e| e.key.as_deref() == Some(key)).unwrap().rect;
    let answer = rect("chat-message/7/0");
    ensure!(answer[1] + answer[3] <= rect("chat-jumps")[1], "Navigation covers last line");
    // Earlier content can shrink while the bottom stays pinned. The prompt
    // keeps its screen position, but its distance from the log start changes.
    rt.update(|s, _| {
        s.chat.as_mut().unwrap().entries[0].text = "Earlier conversation.\n\n".repeat(20);
    });
    for _ in 0..8 { step(&mut rt); }
    tap(&mut rt, "chat-last-prompt")?;
    for _ in 0..8 { step(&mut rt); }
    screenshot(&mut rt, &dir.join("chat-jump-reflow.png"))?;
    let prompt_top = rt.elements().into_iter().find(|e| e.key.as_deref() == Some("chat-message/1/0"))
        .context("Prompt after reflow")?.rect[1] - rt.state.chat.as_ref().unwrap().viewport_top;
    ensure!((11.0..=14.0).contains(&prompt_top), "Earlier rows resized, prompt clipped at {prompt_top}");
    tap(&mut rt, "chat-latest")?;
    for _ in 0..50 { step(&mut rt); }
    tap(&mut rt, "chat-last-answer")?;
    for _ in 0..8 { step(&mut rt); }
    let y = |rt: &rune::Runtime<State>, id: &str| -> Result<f32> {
        Ok(rt.elements().into_iter().find(|e| e.key.as_deref() == Some(id))
            .context("Jump target")?.rect[1] - rt.state.chat.as_ref().unwrap().viewport_top)
    };
    let start = y(&rt, "chat-message/7/0")?;
    ensure!(start.abs() < 14., "Answer begins at {start}");
    screenshot(&mut rt, &dir.join("chat-jump-answer.png"))?;
    ensure!(rt.find("chat-latest").is_some());
    // Interrupt an animated return to Latest, as on a phone during momentum scrolling.
    tap(&mut rt, "chat-latest")?;
    for _ in 0..4 { step(&mut rt); }
    tap(&mut rt, "chat-last-prompt")?;
    for _ in 0..24 { step(&mut rt); }
    screenshot(&mut rt, &dir.join("chat-jump-prompt.png"))?;
    let top = y(&rt, "chat-message/1/0")?;
    let height = rt.elements().into_iter().find(|e| e.key.as_deref() == Some("chat-message/1/0"))
        .context("Multiline prompt")?.rect[3];
    ensure!((11.0..=14.0).contains(&top) && top + height <= rt.state.chat.as_ref().unwrap().viewport_height,
        "Expected a full prompt with a 12 point margin, got top={top}, height={height}");
    tap(&mut rt, "chat-last-answer")?;
    for _ in 0..8 { step(&mut rt); }
    ensure!(y(&rt, "chat-message/7/0")?.abs() < 14.);
    tap(&mut rt, "chat-latest")?;
    for _ in 0..50 { step(&mut rt); }
    ensure!(!rt.state.chat.as_ref().unwrap().away);
    rt.update(move |s, tx| {
        let c = s.chat.as_mut().unwrap();
        c.jumps = Default::default();
        c.jumps.observe(&Page {
            entries: old.clone(), start: 0, end: c.end, source_end: c.end,
            generation: c.generation.clone(), newer: false, usage: Default::default(),
        });
        c.entries = old;
        tx.scroll_to_bottom_instant(LOG);
    });
    for _ in 0..8 { step(&mut rt); }
    live_reading(&mut rt, dir)?;
    // Typing in the composer must reuse every transcript row.
    tap(&mut rt, "compact-terminal-input")?;
    step(&mut rt);
    let draft = rt.state.compact_drafts[&target].clone();
    let built = view::row_builds();
    for _ in 0..5 {
        rt.key(rune::Key::Text("a".into()).into());
        step(&mut rt);
    }
    ensure!(rt.state.compact_drafts[&target].text.ends_with("aaaaa"), "Typing reached the draft");
    ensure!(view::row_builds() == built, "Typing rebuilt {} transcript rows", view::row_builds() - built);
    rt.update(|s, _| {
        s.compact_drafts.insert(target.clone(), draft);
    });
    step(&mut rt);
    let original_theme = rt.state.command.interface_theme();
    let original_entries = rt.state.chat.as_ref().unwrap().entries.clone();
    let mut natural = None;
    for (width, count) in [(412., 1u8), (412., 3), (412., 5), (256., 8), (1380., 3)] {
        rt.set_viewport((width, 820.), 1.);
        rt.update(|s, tx| {
            let c = s.chat.as_mut().unwrap();
            c.entries[0].images = count;
            tx.scroll_to_instant(LOG, 0., 0.);
        });
        for _ in 0..6 {
            step(&mut rt);
        }
        screenshot(&mut rt, &dir.join(format!("chat-images-{width}-{count}.png")))?;
        let tree = rt.elements();
        let rect = |key: &str| tree.iter().find(|e| e.key.as_deref() == Some(key))
            .map(|e| e.rect).context("Image layout");
        let strip = rect("chat-images/0/0")?;
        let first = rect("chat-image/0/0")?;
        let last = rect(&format!("chat-image/0/{}", count - 1))?;
        ensure!(first[2] >= 44. && first[3] >= 44. && (first[2] - last[2]).abs() <= 1.,
            "Equal, usable image buttons: {first:?}, {last:?}");
        // Buttons keep the single image's width, never stretch to fill the
        // row, and give way evenly down to their hit area before scrolling.
        let cell = *natural.get_or_insert(first[2]);
        let n = f32::from(count);
        let expected = (cell * n + 4. * (n - 1.)).min(strip[2]).max(52. * n - 4.);
        ensure!(first[2] <= cell + 1. && (last[0] + last[2] - first[0] - expected).abs() <= 2.,
            "Image buttons should keep their size in {strip:?}: {first:?} to {last:?}");
    }
    rt.set_viewport((412., 820.), 1.);
    // A demo visit deliberately disables link activation. Use the fixture's online
    // snapshot without a worker so we can inspect the exact requested Rex path.
    let notice = rt.state.notice.clone();
    // Polling without a worker can set a connection error and schedule a retry.
    // Preserve the demo conversation for the subsequent gallery captures.
    let chat = rt.state.chat.as_ref().unwrap();
    let prior_read = (chat.error.clone(), chat.due);
    rt.update(|s, _| s.demo = false);
    const IMAGE: &str = "file:///workspace/artifacts/navigation/workspace-390-command.png";
    // Written links, then addresses and paths an agent leaves as plain text, which Chat
    // links the way a terminal does.
    for (body, url) in [
        (format!("[Preview the updated drawer]({IMAGE})"), IMAGE),
        ("[Preview the updated drawer](artifacts/navigation/workspace-390-command.png)".into(),
            "artifacts/navigation/workspace-390-command.png"),
        (format!("The drawer is at {IMAGE}."), IMAGE),
        (format!("Saved at `{IMAGE}`."), IMAGE),
        ("Saved to /workspace/artifacts/navigation/workspace-390-command.png, as before.".into(), IMAGE),
    ] {
        rt.update(move |s, tx| {
            let message = s.chat.as_mut().unwrap().entries.last_mut().unwrap();
            message.text = body;
            tx.scroll_to_bottom_instant(LOG);
        });
        for _ in 0..5 {
            step(&mut rt);
        }
        let (x, y) = rt.find(url).context("Rendered Markdown preview link")?;
        rt.touch(42, rune::TouchPhase::Started, x, y, 0.);
        rt.touch(42, rune::TouchPhase::Ended, x, y, 0.05);
        for _ in 0..4 {
            step(&mut rt);
        }
        ensure!(rt.elements().iter().any(|e| e.text.as_deref() ==
            Some("/workspace/artifacts/navigation/workspace-390-command.png")),
            "Tapping {url} should open the preview in the agent's working directory");
        tap(&mut rt, "rex-close")?;
    }
    rt.update(|s, _| {
        s.demo = true;
        s.notice = notice;
        let chat = s.chat.as_mut().unwrap();
        (chat.error, chat.due) = prior_read;
    });
    // A bare report address and one in backticks link; code that only mentions one stays text.
    let report = format!("collie://report/{}", "c".repeat(48));
    rt.update({
        let report = report.clone();
        move |s, tx| {
            let message = s.chat.as_mut().unwrap().entries.last_mut().unwrap();
            message.text = format!("Mocks are in the report: {report}. Page: `{report}/notes.html`. Run `open {report}/run.html`.");
            tx.scroll_to_bottom_instant(LOG);
        }
    });
    for _ in 0..5 {
        step(&mut rt);
    }
    ensure!(rt.find(&report).is_some() && rt.find(&format!("{report}/notes.html")).is_some()
        && rt.find(&format!("{report}/run.html")).is_none(),
        "Report addresses should link, bare or in backticks, but not inside a command");
    println!("PASS tapping written links, bare file URLs and bare paths selects the same Rex file; report addresses link");
    rt.update(|s,tx| {
        let c = s.chat.as_mut().unwrap();
        c.entries.retain(|e| matches!(e.kind,Kind::User|Kind::Assistant));
        c.entries[0].images = 0;
        c.entries[1].text = "### Upload recovery\n\n**Resume from the confirmed byte.** The *only change* lives in `src/worker/upload.rs`. Run `cargo test upload` to verify it.\n\n```rust\nfn resume(bytes: u64) -> u64 {\n    // Skip the saved prefix\n    bytes.max(0)\n}\n```\n\n```diff\n-let start = 0;\n+let start = confirmed;\n```\n\nSee the [recovery notes](https://example.com/recovery) for details.".into();
        tx.scroll_to_bottom_instant(LOG);
    });
    let messages = rt.state.chat.as_ref().unwrap().entries.clone();
    let trail = "collie://k7m2/trail/feature-7b5ab5cb-14f0-4340-afa6-607919d342bf";
    let session = "collie://k7m2/agent/0f3c9a1e5b7d4c2a8e6f1b0d9c4a7e2f";
    rt.update(move |s, tx| {
        let chat = s.chat.as_mut().unwrap();
        chat.entries[0].text = format!("Why did this run retry?\n{trail}");
        chat.entries[1].text = format!(
            "The first check timed out. See [the agent session]({session}) for the retry log."
        );
        tx.scroll_to_bottom_instant(LOG);
    });
    for _ in 0..6 {
        step(&mut rt);
    }
    ensure!(
        rt.find(trail).is_some() && rt.find(session).is_some(),
        "References should link in both prompts and replies"
    );
    screenshot(&mut rt, &dir.join("chat-references.png"))?;
    rt.update(move |s, _| s.chat.as_mut().unwrap().entries = messages);
    for appearance in crate::theme::Theme::ALL {
        rt.update(|s, tx| command_ui::CommandView::set_interface_theme(s, appearance, tx));
        for _ in 0..5 {
            step(&mut rt);
        }
        ensure!(rt.find("chat-code/7/0/0").is_some());
        screenshot(
            &mut rt,
            &dir.join(format!("chat-color-{}.png", appearance.key())),
        )?;
    }
    rt.update(|s, tx| {
        command_ui::CommandView::set_interface_theme(s, original_theme, tx);
        s.chat.as_mut().unwrap().entries = original_entries.clone();
    });
    for _ in 0..5 {
        step(&mut rt);
    }
    rt.update(|s, _| {
        let c = s.chat.as_mut().unwrap();
        c.usage.tokens = Some(64000);
        c.usage.window = Some(128000);
        c.entries.last_mut().unwrap().text = "| Step | Result | Duration |\n|---|---|---:|\n| Restore | Passed | 3 s |\n| Build | Waiting for the Android SDK | 42 s |\n| Tests | **Passed** | 18 s |\n| Package | Signed | 6 s |".into();
    });
    for width in [412., 1380.] {
        rt.set_viewport((width, 820.), 1.);
        for _ in 0..6 {
            step(&mut rt);
        }
        screenshot(&mut rt, &dir.join(format!("chat-table-{width}.png")))?;
        ensure!(rt.find("chat-context").is_some() == rt.find("expand-terminal-draft").is_some());
    }
    status_views(&mut rt, dir)?;
    // A desktop draft grows with its text up to a cap, inside the reading column.
    let rect = |rt: &rune::Runtime<State>, key: &str| {
        rt.elements().into_iter().find(|e| e.key.as_deref() == Some(key)).map(|e| e.rect)
            .with_context(|| format!("Missing {key}"))
    };
    let one_line = rect(&rt, "compact-terminal-input-viewport")?;
    for (lines, file) in [(4, "chat-composer-grown.png"), (40, "chat-composer-max.png")] {
        let draft_target = target.clone();
        rt.update(move |s, _| {
            let draft = s.compact_drafts.get_mut(&draft_target).unwrap();
            *draft = TextEdit::new(&"Edit a longer draft here and read it back before sending.\n".repeat(lines));
        });
        for _ in 0..8 { step(&mut rt); }
        let grown = rect(&rt, "compact-terminal-input-viewport")?;
        let controls = rect(&rt, "compact-composer-controls")?;
        ensure!(grown[3] > one_line[3] + 40. && grown[3] <= 221., "Draft height {grown:?} from {one_line:?}");
        ensure!(controls[2] <= crate::chat::COLUMN_WIDTH + 0.5, "Composer width {controls:?}");
        screenshot(&mut rt, &dir.join(file))?;
    }
    let draft_target = target.clone();
    rt.update(move |s, _| *s.compact_drafts.get_mut(&draft_target).unwrap() = TextEdit::new("Keep my notes"));
    for _ in 0..4 { step(&mut rt); }
    rt.set_viewport((412., 700.), 1.);
    rt.update(|s, tx| {
        s.chat.as_mut().unwrap().entries.last_mut().unwrap().text = concat!(
            "| Language | Agent familiarity | Dynamic execution | Rust integration | My assessment |\n",
            "|---|---|---|---|---|\n",
            "| JavaScript | Excellent | Excellent | Good | Preferred |\n",
            "| Lua | Good | Excellent | Excellent | Strong alternative |\n",
            "| Rhai | Limited | Excellent | Excellent | Interesting for simpler workflows |\n",
            "| Python | Excellent | Excellent | More involved | Larger runtime footprint |\n",
            "| Rust | Excellent | Requires compilation | Native | Best for engine implementation |\n",
            "| YAML/JSON | Excellent | Limited | Excellent | Useful for metadata and settings |",
        ).into();
        tx.scroll_to_bottom_instant(LOG);
    });
    for _ in 0..6 {
        step(&mut rt);
    }
    screenshot(&mut rt, &dir.join("chat-table-start.png"))?;
    let last_column = |rt: &rune::Runtime<State>| {
        rt.elements().into_iter().find(|e| e.key.as_deref() == Some("c4"))
            .map(|e| e.rect).context("Last table column")
    };
    let before = last_column(&rt)?;
    let y = before[1] + before[3] + 20.;
    // Start inside the drawer gesture bands, on a body row.
    let swipe = |rt: &mut rune::Runtime<State>, x: f32, dx: f32, dy: f32, t: f64| -> Result<()> {
        use rune::TouchPhase::{Ended, Moved, Started};
        rt.touch(82, Started, x, y, t);
        rt.touch(82, Moved, x + dx * 0.2, y + dy * 0.2, t + 0.03);
        rt.touch(82, Moved, x + dx, y + dy, t + 0.08);
        rt.touch(82, Ended, x + dx, y + dy, t + 0.1);
        for _ in 0..90 {
            step(rt);
        }
        ensure!(rt.state.compact_drawer.is_none() && rt.state.drawer_drag.is_none());
        Ok(())
    };
    swipe(&mut rt, 350., -310., 0., 1.)?;
    screenshot(&mut rt, &dir.join("chat-table-end.png"))?;
    let after = last_column(&rt)?;
    ensure!(after[0] < before[0] && after[0] + after[2] <= 412. && after[1] == before[1],
        "Table swipe should reveal the last column in place: {before:?} -> {after:?}");
    swipe(&mut rt, 40., 310., 0., 2.)?;
    let restored = last_column(&rt)?;
    ensure!((restored[0] - before[0]).abs() < 1., "Swipe back to the first column: {before:?} -> {restored:?}");
    let bottom = rt.state.chat.as_ref().unwrap().viewport.offset();
    swipe(&mut rt, 350., 0., 100., 3.)?;
    ensure!(rt.state.chat.as_ref().unwrap().viewport.offset() < bottom, "Scroll Chat over the table");
    rt.set_viewport((412., 820.), 1.);
    rt.update(|s, _| {
        let c = s.chat.as_mut().unwrap();
        c.entries = original_entries;
        c.usage = Default::default();
    });
    for _ in 0..6 {
        step(&mut rt);
    }
    ensure!(rt.find("chat-context").is_none());
    let search_at = rt.find("chat-find");
    let attach_at = rt.find("composer-attach-image").context("Idle Attach")?;
    let send_at = rt.find("compact-terminal-send").context("Idle Send")?;
    screenshot(&mut rt, &dir.join("chat-idle.png"))?;
    let saved = rt.state.compact_drafts.remove(&target);
    // On desktop, a decision waiting in its card leaves commands available, while a provider
    // prompt that would take the next Return keeps them closed.
    rt.set_viewport((1380., 820.), 1.);
    for (kind, decision, menu) in [("question", true, true), ("approval", false, false)] {
        let mut request = serde_json::json!({
            "id":"slash-request","agent":"chat-demo","session":target.session,"block":target.block,
            "kind":kind,"body":"Which builds should I run?"});
        if decision {
            request["details"] = serde_json::json!({"context":"","groups":[{"heading":"",
                "options":[{"label":"A","text":"Both","recommended":true}]}],
                "decision":{"revision":1,"state":"open","messages":[],"blocking":true}});
        }
        let request: collie::server_api::Question = serde_json::from_value(request)?;
        rt.update(move |s, _| s.attention.questions.insert(0, request));
        for _ in 0..4 { step(&mut rt); }
        ensure!(rt.find("chat-request").is_some(), "Missing {kind} card");
        tap(&mut rt, "compact-terminal-input")?;
        rt.ime(rune::Ime::Commit("/".into()));
        for _ in 0..4 { step(&mut rt); }
        ensure!(rt.find("completion-0").is_some() == menu,
            "With a pending {kind}, the slash menu should be {}", if menu { "open" } else { "closed" });
        if menu {
            screenshot(&mut rt, &dir.join("chat-commands-desktop.png"))?;
        }
        rt.key(rune::Key::Escape.into());
        rt.update(|s, _| {
            s.attention.questions.retain(|q| q.id != "slash-request");
            s.compact_drafts.remove(&target);
        });
        for _ in 0..4 { step(&mut rt); }
    }
    rt.set_viewport((412., 820.), 1.);
    for _ in 0..4 { step(&mut rt); }
    tap(&mut rt, "compact-terminal-input")?;
    rt.ime(rune::Ime::Preedit("/".into(), None, Vec::new()));
    step(&mut rt);
    ensure!(rt.find("composer-suggestions").is_none());
    rt.ime(rune::Ime::Commit("/".into()));
    for _ in 0..4 { step(&mut rt); }
    ensure!(rt.find("completion-0").is_some(), "Missing slash menu");
    rt.key(rune::Key::Down.into());
    step(&mut rt);
    screenshot(&mut rt, &dir.join("chat-commands.png"))?;
    rt.key(rune::Key::Enter.into());
    step(&mut rt);
    ensure!(rt.state.compact_drafts[&target].text == "/diff ");
    ensure!(rt.find("composer-suggestions").is_none());
    rt.key(rune::Key::Command('a').into());
    step(&mut rt);
    rt.ime(rune::Ime::Commit("/mo".into()));
    for _ in 0..3 { step(&mut rt); }
    ensure!(rt.find("completion-0").is_some(), "No match for {:?}", rt.state.compact_drafts[&target].text);
    rt.key(rune::Key::Escape.into());
    step(&mut rt);
    ensure!(rt.find("composer-suggestions").is_none() && visible(&rt.state));
    ensure!(crate::proof::focused(&rt, "compact-terminal-input"), "Escape blurred the input");
    rt.ime(rune::Ime::Commit("d".into()));
    for _ in 0..3 { step(&mut rt); }
    ensure!(rt.find("completion-0").is_some(), "Menu did not reopen for {:?}", rt.state.compact_drafts[&target].text);
    rt.key(rune::Key::Tab.into());
    step(&mut rt);
    ensure!(rt.state.compact_drafts[&target].text == "/model ", "Tab left {:?}", rt.state.compact_drafts[&target].text);
    rt.state.compact_drafts.remove(&target);
    if let Some(draft) = saved { rt.state.compact_drafts.insert(target.clone(), draft); }
    for _ in 0..4 { step(&mut rt); }
    rt.update(|s, _| {
        s.attention
            .agents
            .iter_mut()
            .find(|a| a.id == "chat-demo")
            .unwrap()
            .phase = AgentPhase::Working;
    });
    for _ in 0..5 {
        step(&mut rt);
    }
    ensure!(rt.find("chat-stop").is_none() && rt.find("chat-find") == search_at);
    ensure!(rt.find("composer-attach-image") == Some(attach_at));
    ensure!(rt.find("compact-terminal-send") == Some(send_at));
    ensure!(rt.find("chat-working").is_none());
    let mark = rt.find("terminal-task-status").context("Working in Command header")?;
    let title = rt.find("terminal-task-title").context("Task title")?;
    ensure!(mark.0 < title.0 && (mark.1 - title.1).abs() < 5.);
    // The CPU capture cannot draw a rotated layer. Exercise the moving
    // ring above and capture its reduced-motion pose here.
    rt.set_system_reduced_motion(true);
    for _ in 0..5 {
        step(&mut rt);
    }
    screenshot(&mut rt, &dir.join("chat-working-draft.png"))?;
    rt.update(|s, _| {
        s.compact_drafts.remove(&target);
        let c = s.chat.as_mut().unwrap();
        c.usage.tokens = Some(94000);
        c.usage.window = Some(100000);
    });
    for _ in 0..6 {
        step(&mut rt);
    }
    ensure!(rt.find("chat-stop") == Some(send_at));
    ensure!(rt.find("compact-terminal-send").is_none());
    ensure!(rt.find("composer-attach-image") == Some(attach_at));
    ensure!(rt.find("chat-context").is_some());
    screenshot(&mut rt, &dir.join("chat-working.png"))?;
    rt.set_keyboard_inset(415.);
    rt.update(|_, tx| tx.scroll_to_bottom_instant(LOG));
    for _ in 0..8 { step(&mut rt); }
    let before_scroll = rt.find("terminal-task-status").context("Status with keyboard")?;
    let bottom = rt.state.chat.as_ref().unwrap().viewport.offset();
    rt.update(|_, tx| tx.scroll_to_instant(LOG, 0., 0.));
    for _ in 0..8 { step(&mut rt); }
    ensure!(bottom > rt.state.chat.as_ref().unwrap().viewport.offset() + 50.);
    ensure!(rt.find("terminal-task-status") == Some(before_scroll));
    screenshot(&mut rt, &dir.join("chat-working-history.png"))?;
    rt.set_keyboard_inset(0.);
    rt.update(|_, tx| tx.scroll_to_bottom_instant(LOG));
    rt.update(|s, _| {
        s.compact_drafts
            .insert(target.clone(), TextEdit::new("Keep my notes"));
        s.chat.as_mut().unwrap().usage = Default::default();
    });
    for _ in 0..5 {
        step(&mut rt);
    }
    ensure!(rt.find("compact-terminal-send") == Some(send_at));
    ensure!(rt.find("chat-stop").is_none());
    rt.set_system_reduced_motion(false);
    tap(&mut rt, "chat-menu")?;
    tap(&mut rt, "chat-agents")?;
    ensure!(rt.state.chat.as_ref().unwrap().panel == Panel::Activity);
    tap(&mut rt, "chat-panel-done")?;
    ensure!(rt.state.chat.as_ref().unwrap().panel == Panel::None, "Activity did not close");
    rt.update(|s, _| {
        s.attention
            .agents
            .iter_mut()
            .find(|a| a.id == "chat-demo")
            .unwrap()
            .phase = AgentPhase::Done
    });
    step(&mut rt);
    ensure!(rt.find("chat-stop").is_none());
    ensure!(rt.find("composer-attach-image") == Some(attach_at));
    ensure!(rt.find("compact-terminal-send") == Some(send_at));
    message_actions(&mut rt, "chat-message/7/0", true)?;
    tap(&mut rt, "context-menu-item-chat-select")?;
    for _ in 0..8 {
        step(&mut rt);
    }
    screenshot(&mut rt, &dir.join("chat-select.png"))?;
    let initial = rt.selected_text().context("Touch Select text")?;
    ensure!(
        !initial.is_empty() && !initial.contains('\n'),
        "Expected one line, got {initial:?}"
    );
    let handles = rt.touch_selection_snapshot().context("Selection handles")?;
    let end = handles.end.context("Trailing handle")?;
    ensure!(rt.touch_handle_grab(rune::TouchSelectionHandle::End, end.x, end.bottom));
    rt.touch_handle_drag(handles.start.x + 75., handles.start.top + 8.);
    rt.touch_handle_release();
    for _ in 0..4 {
        step(&mut rt);
    }
    let excerpt = rt.selected_text().context("Adjusted selection")?;
    ensure!(excerpt.len() < initial.len() && !excerpt.is_empty());
    tap(&mut rt, "chat-selection-quote")?;
    ensure!(rt.state.compact_drafts[&target].text == format!("Keep my notes\n\n> {excerpt}\n"));
    rt.update(|s, _| {
        s.compact_drafts
            .insert(target.clone(), TextEdit::new("Keep my notes"));
    });
    for _ in 0..4 {
        step(&mut rt);
    }
    message_actions(&mut rt, "chat-message/7/0", true)?;
    tap(&mut rt, "context-menu-item-chat-select")?;
    for _ in 0..8 {
        step(&mut rt);
    }
    let clipboard = rune::clipboard::memory();
    rt.use_clipboard(&clipboard);
    let copied = rt.selected_text().context("Passage to copy")?;
    tap(&mut rt, "chat-selection-copy")?;
    ensure!(clipboard.text().as_deref().map(String::as_str) == Some(copied.as_str()));
    ensure!(copied == initial);
    for _ in 0..4 {
        step(&mut rt);
    }
    ensure!(rt.find("chat-selection").is_none());
    message_actions(&mut rt, "chat-message/7/0", true)?;
    screenshot(&mut rt, &dir.join("chat-actions.png"))?;
    tap(&mut rt, "context-menu-item-chat-save")?;
    ensure!(
        rt.state
            .chat
            .as_ref()
            .unwrap()
            .visit
            .marks
            .contains(&(7, 0))
    );
    rt.update(|s, _| {
        let report = server_api::Report {
            id: "a".repeat(48),
            target: target.clone(),
            revision: None,
            modified: Some(1),
        };
        s.attention.reports.retain(|r| r.target != report.target);
        s.attention.reports.push(report.clone());
        s.chat.as_mut().unwrap().report = report::fixture(report);
    });
    step(&mut rt);
    ensure!(rt.find("chat-report-preview").is_none());
    tap(&mut rt, "chat-menu")?;
    tap(&mut rt, "chat-task-report")?;
    ensure!(rt.find("chat-report-preview").is_some());
    screenshot(&mut rt, &dir.join("chat-report.png"))?;
    tap(&mut rt, "chat-panel-done")?;
    ensure!(rt.find("chat-report-preview").is_none());
    for name in ["saved", "changes", "agents"] {
        tap(&mut rt, "chat-menu")?;
        screenshot(&mut rt, &dir.join("chat-menu.png"))?;
        let [x, y, w, h] = rt.presented("chat-menu").context("Chat menu target")?.0;
        let [left, top, width, height] = rt.presented("chat-menu/surface").context("Menu fill")?.0;
        ensure!(w >= 44. && h >= 44. && left >= x + 4. && top >= y + 4.
            && left + width <= x + w - 4. && top + height <= y + h - 4.,
            "Keep the menu highlight inside its full touch target");
        tap(&mut rt, &format!("chat-{name}"))?;
        screenshot(&mut rt, &dir.join(format!("chat-{name}.png")))?;
        tap(&mut rt, "chat-panel-done")?;
    }
    tap(&mut rt, "chat-tool/3/0")?;
    ensure!(rt.state.chat.as_ref().unwrap().expanded.contains(&(3, 0)));
    screenshot(&mut rt, &dir.join("chat-patch.png"))?;
    let previous = rt.state.chat.as_ref().unwrap().entries[3].text.clone();
    rt.update(|s, tx| {
        s.chat.as_mut().unwrap().entries[3].text = "+updated line\n".repeat(121);
        tx.scroll_center_in_instant(LOG, "chat-detail/3/0/nav");
    });
    for _ in 0..6 {
        step(&mut rt);
    }
    tap(&mut rt, "chat-detail/3/0/Next")?;
    ensure!(rt.find("chat-detail/3/0/Next-bottom").is_none());
    tap(&mut rt, "chat-detail/3/0/Previous")?;
    ensure!(rt.find("chat-detail/3/0/Next-bottom").is_some());
    rt.update(|s, tx| {
        s.chat.as_mut().unwrap().entries[3].text = previous;
        tx.scroll_to_bottom_instant(LOG);
    });
    step(&mut rt);
    tap(&mut rt, "chat-find")?;
    rt.ime(rune::Ime::Commit("confirmed byte".into()));
    step(&mut rt);
    ensure!(rt.find("chat-tool/3/0").is_none());
    screenshot(&mut rt, &dir.join("chat-search.png"))?;
    tap(&mut rt, "chat-search-clear")?;
    ensure!(
        rt.find("chat-hit/0/0").is_some(),
        "Clearing returns to prompts"
    );
    rt.ime(rune::Ime::Commit("Read".into()));
    step(&mut rt);
    ensure!(
        rt.find("chat-hit/2/0").is_some(),
        "Tool title must be searchable"
    );
    screenshot(&mut rt, &dir.join("chat-search-tool.png"))?;
    tap(&mut rt, "chat-search-clear")?;
    rt.ime(rune::Ime::Commit("focused checks".into()));
    step(&mut rt);
    screenshot(&mut rt, &dir.join("chat-search-deep.png"))?;
    ensure!(rt.state.compact_drafts[&target].text == "Keep my notes");
    tap(&mut rt, "chat-search-done")?;
    rt.key(crate::proof::app_chord('f'));
    step(&mut rt);
    ensure!(rt.find(QUERY).is_some() && visible(&rt.state), "Find shortcut left Chat");
    ensure!(rt.state.chat.as_ref().unwrap().query.text == "focused checks");
    rt.ime(rune::Ime::Commit("updated".into()));
    step(&mut rt);
    ensure!(rt.state.chat.as_ref().unwrap().query.text == "updated");
    ensure!(rt.state.compact_drafts[&target].text == "Keep my notes");
    rt.key(rune::Key::Enter.into());
    step(&mut rt);
    ensure!(rt.find(QUERY).is_some(), "Empty results must keep Find open");
    rt.key(rune::Key::Escape.into());
    step(&mut rt);
    ensure!(rt.find("chat-find").is_some(), "Escape should return to Chat");
    rt.key(crate::proof::app_chord('f'));
    step(&mut rt);
    rt.ime(rune::Ime::Commit("upload".into()));
    step(&mut rt);
    for key in [rune::Key::Down, rune::Key::Down, rune::Key::Down, rune::Key::Up] {
        rt.key(key.into());
        step(&mut rt);
    }
    ensure!(rt.state.chat.as_ref().unwrap().index.cursor == Some((5, 0)));
    screenshot(&mut rt, &dir.join("chat-search-keys.png"))?;
    rt.key(rune::Key::Enter.into());
    step(&mut rt);
    ensure!(rt.find(QUERY).is_none() && rt.state.chat.as_ref().unwrap().expanded.contains(&(5, 0)));
    ensure!(rt.state.compact_drafts[&target].text == "Keep my notes");
    tap(&mut rt, "chat-tool/5/0")?;
    rt.update(|_, tx| tx.scroll_to_bottom_instant(LOG));
    for _ in 0..6 {
        step(&mut rt);
    }
    message_actions(&mut rt, "chat-message/7/0", true)?;
    tap(&mut rt, "context-menu-item-chat-quote")?;
    ensure!(
        rt.state.compact_drafts[&target]
            .text
            .starts_with("Keep my notes\n\n> **Uploads")
    );
    for (name, w, h, inset) in [
        ("keyboard", 360., 780., 400.),
        ("narrow", 256., 600., 0.),
        ("fold", 932., 680., 0.),
        ("wide", 1380., 840., 0.),
    ] {
        if name == "narrow" {
            rt.update(|s, tx| {
                ui::close_expanded_terminal_draft(s, tx);
            });
        }
        rt.set_viewport((w, h), 1.);
        rt.set_keyboard_inset(inset);
        for _ in 0..12 {
            step(&mut rt);
        }
        screenshot(&mut rt, &dir.join(format!("chat-{name}.png")))?;
    }
    let (x, y) = rt.find("chat-message/0/0").context("Prompt")?;
    rt.pointer_down(x - 280., y);
    rt.pointer_move(x - 215., y);
    rt.pointer_up(x - 215., y);
    step(&mut rt);
    ensure!(
        rt.state.chat.as_ref().unwrap().selected.is_some(),
        "Drag to select prompt text"
    );
    message_actions(&mut rt, "chat-message/0/0", false)?;
    tap(&mut rt, "context-menu-item-chat-copy")?;
    rt.update(|s, tx| {
        let c = s.chat.as_mut().unwrap();
        for i in 0..8 {
            let mut call = c.entries[5].clone();
            let mut result = c.entries[6].clone();
            call.offset = 10 + i * 2;
            result.offset = call.offset + 1;
            call.call = format!("batch-{i}");
            result.call = call.call.clone();
            result.failed = i == 4;
            let (name, body) = match i {
                0 | 1 => ("Read", "src/worker/upload.rs"),
                2 => ("Glob", "*.rs"),
                3 => ("Grep", "upload"),
                4 => ("Run", "cargo test upload"),
                _ => ("exec", "await eval(load('helper'))('example')"),
            };
            call.title = name.into();
            call.text = body.into();
            result.text = if result.failed { "Process exited with code 1" } else { "fixture output" }.into();
            c.entries.push(call);
            if i == 5 {
                let mut operation = c.entries.last().unwrap().clone();
                operation.call.clear();
                operation.recorded = true;
                operation.title = "List".into();
                operation.text = "src/chat".into();
                operation.index = 1;
                c.entries.push(operation);
            }
            if i != 7 {
                c.entries.push(result);
            }
        }
        tx.scroll_to_bottom_instant(LOG);
    });
    for _ in 0..5 {
        step(&mut rt);
    }
    ensure!(rt.find("chat-tool/10/0").is_none());
    ensure!(rt.find("chat-tool/18/0").is_some());
    let tree = rt.accessibility_json();
    for (key, label) in [
        ("chat-group/10/0", "Show 2 reads · 2 searches"),
        ("chat-group/20/0", "Show 1 listing · 2 tool calls"),
        ("chat-tool/18/0", "Run failed cargo test upload"),
        ("chat-tool/24/0", "Tool call"),
    ] {
        let node = crate::proof::accessibility_node(&tree, key).context(key)?;
        ensure!(node["name"].as_str().map(str::trim) == Some(label), "{key}: {node}");
    }
    for width in [1380., 412., 256.] {
        rt.set_viewport((width, 800.), 1.);
        rt.update(|_, tx| tx.scroll_to_bottom_instant(LOG));
        for _ in 0..8 {
            step(&mut rt);
        }
        ensure!(rt.elements().iter().any(|e| e.key.as_deref() == Some("terminal-task-status")
            && e.visible[2] >= 11.), "Status clipped at {width}");
        screenshot(&mut rt, &dir.join(format!("chat-tools-{width}.png")))?;
    }
    tap(&mut rt, "chat-group/20/0")?;
    tap(&mut rt, "chat-tool/20/0")?;
    ensure!(rt.accessibility_json().to_string().contains("await eval(load"));
    screenshot(&mut rt, &dir.join("chat-tool-detail.png"))?;
    tap(&mut rt, "chat-group/20/0")?;
    ensure!(rt.find("chat-tool/20/0").is_none());
    // A pending call joins the previous group once the result arrives.
    // The open script must stay available until explicitly collapsed.
    tap(&mut rt, "chat-tool/24/0")?;
    rt.update(|s, tx| {
        let c = s.chat.as_mut().unwrap();
        let mut result = c.entries[6].clone();
        result.call = "batch-7".into();
        result.offset = 25;
        result.text = "Late result".into();
        c.entries.push(result);
        tx.scroll_to_bottom_instant(LOG);
    });
    for _ in 0..5 {
        step(&mut rt);
    }
    let tree = rt.accessibility_json();
    ensure!(tree.to_string().contains("Late result"));
    ensure!(
        crate::proof::accessibility_node(&tree, "chat-group/20/0")
            .is_some_and(|node| node["name"] == "Hide 1 listing · 3 tool calls")
    );
    rt.set_viewport((1380., 840.), 1.);
    for _ in 0..8 {
        step(&mut rt);
    }
    tap(&mut rt, "chat-group/20/0")?;
    ensure!(rt.find("chat-tool/24/0").is_none());
    tap(&mut rt, "chat-group/10/0")?;
    ensure!(rt.find("chat-tool/10/0").is_some());
    tap(&mut rt, "chat-menu")?;
    tap(&mut rt, "chat-activity")?;
    ensure!(rt.find("chat-tool/10/0").is_none() && rt.find("chat-tool/18/0").is_some());
    rt.update(|s, tx| index::jump(s, 11, tx));
    step(&mut rt);
    ensure!(
        rt.find("chat-tool/10/0").is_some()
            && rt.state.chat.as_ref().unwrap().expanded.contains(&(10, 0))
    );
    // A Codex task that set its wait in this turn and keeps polling inside the turn waits, as a
    // Claude task that ends its turn does. A newer turn, such as a new message, is work again.
    rt.set_viewport((1380., 760.), 1.);
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?.as_secs();
    let poll: collie::server_api::Wait = serde_json::from_value(serde_json::json!({
        "id":"poll","session":target.session,"block":target.block,"note":"Activity on #7",
        "until":0,"ready":false,"pr":null,"condition":null,"result":null,"watch_error":null,
        "set_at":now}))?;
    let saved_agent = rt.state.attention.agents.iter().find(|a| a.id == "chat-demo").cloned()
        .context("Demo agent")?;
    ensure!(saved_agent.provider == collie::server_api::Provider::Codex, "The demo task should be Codex");
    let shown = |rt: &rune::Runtime<State>, text: &str| rt.elements().iter().any(|e| e.text.as_deref() == Some(text));
    for (turn, waiting) in [(now - 60, true), (now + 60, false)] {
        let poll = poll.clone();
        rt.update(move |s, _| {
            let agent = s.attention.agents.iter_mut().find(|a| a.id == "chat-demo").unwrap();
            agent.phase = collie::server_api::AgentPhase::Working;
            agent.phase_changed_at = Some(turn);
            s.attention.waits.retain(|w| w.id != "poll");
            s.attention.waits.push(poll);
        });
        for _ in 0..4 { step(&mut rt); }
        ensure!(shown(&rt, "Waiting on") == waiting && (!waiting || shown(&rt, "Activity on #7"))
            && shown(&rt, "Working") != waiting,
            "A wait set in the current turn should show the task as waiting, and a newer turn as working");
        if waiting {
            screenshot(&mut rt, &dir.join("chat-polling-wait.png"))?;
        }
    }
    rt.update(move |s, _| {
        s.attention.waits.retain(|w| w.id != "poll");
        if let Some(agent) = s.attention.agents.iter_mut().find(|a| a.id == "chat-demo") {
            *agent = saved_agent;
        }
    });
    for _ in 0..4 { step(&mut rt); }
    // Freeze the activity ring for the CPU screenshot renderer.
    rt.set_system_reduced_motion(true);
    for (width, count) in [(390., 2), (1380., 1)] {
        rt.update(move |s, _| {
            let agent = s.attention.agents.iter_mut().find(|a| a.id == "chat-demo").unwrap();
            agent.workflow = Some(serde_json::from_value(serde_json::json!({
                "id":"review-demo","count":count,"title":"Full review · Checking the overview"
            })).unwrap());
        });
        rt.set_viewport((width, 760.), 1.);
        for _ in 0..6 { step(&mut rt); }
        if rt.state.compact_layout {
            tap(&mut rt, "mobile-sessions")?;
            for _ in 0..6 { step(&mut rt); }
        }
        screenshot(&mut rt, &dir.join(format!("chat-trail-running-{width}.png")))?;
        ensure!(rt.presented(&format!("task-trail-running/{}", target.block)).is_some(),
            "Running trail icon missing at {width}");
        ensure!(rt.presented(&format!("task-working/{}", target.block)).is_some(),
            "Keep the activity indicator");
        let key = format!("task-attention/{}", target.block);
        let expected = format!("{count} running · Full review · Checking the overview");
        ensure!(rt.elements().iter().any(|e| e.key.as_deref() == Some(&key)
            && e.text.as_deref() == Some(&expected)), "Keep the trail count and title");
        ensure!(rt.find(&format!("task-subagents/{}", target.block)).is_none());
        if rt.state.compact_layout {
            rt.key(rune::Key::Escape.into());
            step(&mut rt);
        }
    }
    // A Claude dynamic workflow can have the same count as a Trail.
    // Only a Collie run should carry the Trail icon.
    let previous = rt.state.snapshot.sessions[0].blocks[0].statuses.clone();
    rt.update(|s, _| {
        let agent = s.attention.agents.iter_mut().find(|a| a.id == "chat-demo").unwrap();
        agent.workflow = None;
        agent.provider = collie::server_api::Provider::Claude;
        Arc::make_mut(&mut s.snapshot.sessions)[0].blocks[0].statuses = serde_json::from_value(
            serde_json::json!([{"app":"claude-code","state":"working","id":"wkx62ztyj",
                "title":"Execution engine for /feature-flow"}])
        ).unwrap();
    });
    for _ in 0..6 { step(&mut rt); }
    screenshot(&mut rt, &dir.join("chat-claude-workflow.png"))?;
    ensure!(rt.find(&format!("task-trail-running/{}", target.block)).is_none(),
        "Claude workflows must not show a Trail icon");
    ensure!(shown(&rt, "workflow") && shown(&rt, "1 running · Execution engine for /feature-flow"),
        "Keep the Claude workflow label and progress");
    rt.update(move |s, _| {
        s.attention.agents.iter_mut().find(|a| a.id == "chat-demo").unwrap().provider =
            collie::server_api::Provider::Codex;
        Arc::make_mut(&mut s.snapshot.sessions)[0].blocks[0].statuses = previous;
    });
    for (width, id, state, title) in [
        (1380., "feature-demo", "waiting", "Feature · plan needs you"),
        (390., "epic-demo", "waiting", "Epic · wave needs you"),
        (1380., "feature-demo", "setup", "Feature · setup"),
        (390., "feature-demo", "setup", "Feature · setup"),
        (256., "feature-demo", "setup", "Feature · setup"),
        (1380., "flock-plan-demo", "plan", "Review workflow plan"),
        (390., "proposal-demo", "plan", "Review workflow plan"),
        (256., "flock-plan-demo", "plan", "Review workflow plan"),
    ] {
        rt.update(move |s, _| {
            let agent = s
                .attention
                .agents
                .iter_mut()
                .find(|a| a.id == "chat-demo")
                .unwrap();
            agent.workflow = Some(
                serde_json::from_value(serde_json::json!({
                    "id":id,"count":1,"title":title,"waiting":state == "waiting"
                }))
                .unwrap(),
            );
        });
        rt.set_viewport((width, 760.), 1.);
        for _ in 0..6 {
            step(&mut rt);
        }
        screenshot(&mut rt, &dir.join(format!("chat-trail-{state}-{width}.png")))?;
        let bar = rt
            .presented("chat-workflow-surface")
            .context("Missing trail bar")?
            .0;
        let composer = rt
            .presented("compact-composer-controls")
            .context("Missing composer")?
            .0;
        let inset = if width > 1000. { 6. } else { 0. };
        ensure!(
            (bar[0] - composer[0] - inset).abs() <= 1.
                && (bar[2] - composer[2] + 2. * inset).abs() <= 1.,
            "Trail {state} should align with composer at {width}"
        );
        if state == "waiting" {
            ensure!(shown(&rt, title), "Keep the specific action above the composer");
            if rt.state.compact_layout {
                tap(&mut rt, "mobile-sessions")?;
                for _ in 0..6 { step(&mut rt); }
                screenshot(&mut rt, &dir.join("chat-trail-waiting-drawer.png"))?;
            }
            ensure!(rt.presented(&format!("task-trail-plan/{}", target.block)).is_some(),
                "Missing Trail attention icon at {width}");
            ensure!(rt.find(&format!("task-attention/{}", target.block)).is_none(),
                "Trail attention should not add a second row");
            if rt.state.compact_layout {
                rt.key(rune::Key::Escape.into());
                step(&mut rt);
            }
        } else if state == "setup" {
            ensure!(shown(&rt, title), "Missing active trail title");
        } else if width > 1000. {
            let key = format!("task-trail-plan/{}", target.block);
            ensure!(
                rt.find(&format!("task-attention/{}", target.block))
                    .is_none()
            );
            tap(&mut rt, &key)?;
            ensure!(rt.state.workflows.is_some(), "Sidebar plan action");
            rt.update(crate::workflows_ui::close);
        }
    }
    rt.set_system_reduced_motion(false);
    feature_invitation(&mut rt, dir)?;
    rt.set_viewport((1380., 760.), 1.);
    for (needs_attention, title, name) in [
        (false, "Feature · complete", "done"),
        (true, "Feature · unresolved work", "unresolved"),
    ] {
        rt.update(|s, _| {
            let agent = s.attention.agents.iter_mut().find(|a| a.id == "chat-demo").unwrap();
            agent.workflow = None;
            agent.phase = AgentPhase::Idle;
            agent.trail_result = Some(server_api::TrailResult {
                id: "feature-demo".into(), token: "transition".into(), title: title.into(), needs_attention,
            });
        });
        for _ in 0..10 { step(&mut rt); }
        ensure!(shown(&rt, title), "Missing {name} Trail in Chat");
        ensure!(rt.presented(&format!("task-trail-plan/{}", target.block)).is_some(),
            "Missing {name} Trail in sidebar");
        screenshot(&mut rt, &dir.join(format!("trail-result-{name}.png")))?;
    }
    rt.update(|s, _| {
        s.attention.agents.iter_mut().find(|a| a.id == "chat-demo").unwrap().trail_result = None;
    });
    rt.update(|s, _| {
        let agent = s.attention.agents.iter_mut().find(|a| a.id == "chat-demo").unwrap();
        agent.workflow = None;
        agent.trail_issue = Some(collie::server_api::TrailIssue {
            interrupted: false,
            id: "feature-demo".into(), revision: 12,
            title: "DEV-1002 · Baseline test timed out (30s)".into(),
        });
    });
    rt.set_viewport((1380., 760.), 1.);
    for _ in 0..8 { step(&mut rt); }
    let cue = format!("task-trail-plan/{}", target.block);
    ensure!(rt.presented(&cue).is_some(), "Failed Trail missing in sidebar");
    tap(&mut rt, &cue)?;
    ensure!(rt.state.workflows.is_some());
    rt.update(crate::workflows_ui::close);
    rt.update(|s, _| {
        let agent = s.attention.agents.iter_mut().find(|a| a.id == "chat-demo").unwrap();
        let issue = agent.trail_issue.as_mut().unwrap();
        issue.interrupted = true;
        issue.title = "DEV-1002 · Build interrupted · Review and resume".into();
    });
    for width in [1380., 390.] {
        rt.set_viewport((width, 760.), 1.);
        for _ in 0..8 { step(&mut rt); }
        ensure!(rt.presented("chat-workflow-surface").is_some());
        if rt.state.compact_layout {
            tap(&mut rt, "mobile-sessions")?;
            for _ in 0..24 { step(&mut rt); }
        }
        ensure!(rt.presented(&cue).is_some() && rt.find(&format!("task-attention/{}", target.block)).is_none());
        screenshot(&mut rt, &dir.join(format!("interrupted-{width}.png")))?;
        if rt.state.compact_layout {
            rt.key(rune::Key::Escape.into());
            step(&mut rt);
        }
    }
    rt.update(|s, _| {
        let agent = s.attention.agents.iter_mut().find(|a| a.id == "chat-demo").unwrap();
        let issue = agent.trail_issue.as_mut().unwrap();
        issue.interrupted = false;
        issue.title = "DEV-1002 · Baseline test timed out (30s)".into();
    });
    for width in [1380., 390., 256.] {
        rt.set_viewport((width, 760.), 1.);
        for _ in 0..10 { step(&mut rt); }
        ensure!(rt.presented("chat-workflow-surface").is_some());
        screenshot(&mut rt, &dir.join(format!("baseline-chat-{width}.png")))?;
        rt.update(|s, tx| {
            crate::workflows_ui::proof(s, serde_json::json!({
                "flock":"feature","operation":"feature_inspect","id":"feature-demo","revision":12,
                "goal":"Recover interrupted uploads","baseSha":"455b12517c89","stage":"setup","state":"failed",
                "baselineFailure":"Baseline test timed out (30s)",
                "error":"Test timed out in 30000ms."
            }));
            tx.scroll_to_instant("flow-scroll", 0., 0.);
        });
        for _ in 0..10 { step(&mut rt); }
        ensure!(rt.presented("flock-retry-baseline").is_some() && rt.find("flock-resume").is_none());
        screenshot(&mut rt, &dir.join(format!("baseline-retry-{width}.png")))?;
        tap(&mut rt, "flock-failure-log")?;
        rt.update(crate::workflows_ui::close);
    }
    rt.update(|s, _| {
        s.attention.agents.iter_mut().find(|a| a.id == "chat-demo").unwrap().trail_issue = None;
    });
    rt.set_viewport((390., 760.), 1.);
    let structured = serde_json::from_value(serde_json::json!({
        "id":"chat-choice","agent":"chat-demo","session":target.session,"block":target.block,
        "kind":"question","body":"Which builds should I run?",
        "details":{"context":"Both builds use the same revision.","groups":[{"heading":"Build targets",
            "options":[{"label":"Android","text":"Check the mobile layout","recommended":true},
                       {"label":"Desktop","text":"Check the wide layout","recommended":false}]}],
            "decision":{"revision":1,"state":"open","messages":[],"blocking":true}}
    }))?;
    rt.update(move |s, _| s.attention.questions.insert(0, structured));
    rt.update(|s, _| {
        s.chat.as_mut().unwrap().error = None;
        s.attention.questions[0].body = "Which release should I prepare for the one-time manual upgrade?".into();
    });
    for width in [1380., 256., 390.] {
        rt.set_viewport((width, 760.), 1.);
        rt.pointer_move(0., 0.);
        for _ in 0..6 { step(&mut rt); }
        ensure!(rt.find("terminal-attention").is_none(), "Private decision flagged Terminal");
        let tree = rt.elements();
        let rect = |key: &str| tree.iter().find(|e| e.key.as_deref() == Some(key))
            .map(|e| e.rect).context("Decision bar");
        let target = rect("chat-request")?;
        let surface = rect("chat-request-surface")?;
        let composer = rect("compact-composer-controls")?;
        let right = |r: [f32; 4]| r[0] + r[2];
        // Narrow windows use touch controls, whose composer field spans the column.
        let wide = width > 1000.;
        let inset = if wide { 6. } else { 0. };
        ensure!(target[0] >= surface[0] && right(target) <= right(surface) && target[3] >= 28.
            && (surface[0] - composer[0] - inset).abs() <= 1.
            && (right(composer) - right(surface) - inset).abs() <= 1.,
            "The decision card should line up with the composer: {surface:?}, {composer:?}");
        ensure!(rt.find("chat-request-option-1").is_some() == wide,
            "Options show on the card only when the column has room");
        screenshot(&mut rt, &dir.join(format!("chat-decision-bar-{width}.png")))?;
        if wide {
            tap(&mut rt, "chat-request-option-1")?;
            for _ in 0..8 { step(&mut rt); }
            ensure!(rt.find("decision-send").is_some(), "An option on the card opens the decision");
            screenshot(&mut rt, &dir.join("chat-decision-bar-chosen.png"))?;
            tap(&mut rt, "decision-close")?;
            for _ in 0..8 { step(&mut rt); }
            let draft = ("chat-choice".to_owned(), "chat-demo".to_owned(), 1);
            ensure!(rt.state.decision_drafts.remove(&draft).is_some_and(|d|
                d.parts() == (Some("Desktop - Check the wide layout"), "")),
                "An option on the card should be chosen, not sent");
        }
    }
    rt.update(|s, _| s.attention.questions[0].body = "Which builds should I run?".into());
    step(&mut rt);
    tap(&mut rt, "chat-request")?;
    ensure!(rt.state.decisions.is_some() && rt.state.chat.as_ref().unwrap().panel == Panel::None,
        "One tap should open the native decision without replacing Chat");
    for _ in 0..8 { step(&mut rt); }
    ensure!(rt.find("decision-option-0-0").is_some() && rt.find("chat-answer").is_none());
    screenshot(&mut rt, &dir.join("chat-question.png"))?;
    let draft = ("chat-choice".to_owned(), "chat-demo".to_owned(), 1);
    tap(&mut rt, "decision-option-0-1")?;
    ensure!(!crate::proof::focused(&rt, "decision-field"), "Choosing an option opened the keyboard");
    tap(&mut rt, "decision-close")?;
    for _ in 0..8 { step(&mut rt); }
    ensure!(rt.state.decision_drafts[&draft].parts() == (Some("Desktop - Check the wide layout"), ""));
    tap(&mut rt, "chat-request")?;
    for _ in 0..8 { step(&mut rt); }
    tap(&mut rt, "decision-field")?;
    rt.paste("Use the dark theme.");
    step(&mut rt);
    tap(&mut rt, "decision-option-0-0")?;
    tap(&mut rt, "decision-option-0-0")?;
    tap(&mut rt, "decision-close")?;
    for _ in 0..8 { step(&mut rt); }
    ensure!(rt.state.decision_drafts[&draft].parts() == (None, "Use the dark theme."));
    tap(&mut rt, "chat-request")?;
    for _ in 0..8 { step(&mut rt); }
    tap(&mut rt, "decision-option-0-1")?;
    ensure!(rt.state.decisions.is_some(), "Choosing an option should only draft it");
    screenshot(&mut rt, &dir.join("chat-review-answer.png"))?;
    tap(&mut rt, "decision-close")?;
    for _ in 0..8 { step(&mut rt); }
    ensure!(rt.state.decision_drafts[&draft].parts()
        == (Some("Desktop - Check the wide layout"), "Use the dark theme."));
    ensure!(rt.state.decisions.is_none() && active(&rt.state) && rt.find("chat-request").is_some());
    tap(&mut rt, "chat-request")?;
    for _ in 0..8 { step(&mut rt); }
    ensure!(rt.state.decisions.is_some() && rt.find("decision-field").is_some()
        && !rt.state.decision_drafts.contains_key(&draft));
    rt.update(|s, tx| {
        crate::decisions::close(s, tx);
        s.attention.questions.retain(|q| q.id != "chat-choice");
    });
    let question: server_api::Question = serde_json::from_value(serde_json::json!({
        "id":"sync-question","agent":"chat-demo","session":target.session,"block":target.block,
        "kind":"question","body":"Choose a target"
    }))?;
    let mut background = question.clone();
    background.id = "background-question".into();
    background.asynchronous = true;
    rt.update(move |s, _| s.attention.questions.push(background));
    ensure!(!guarded(&rt.state));
    for _ in 0..4 { step(&mut rt); }
    ensure!(rt.find("terminal-attention").is_none());
    rt.update(move |s, _| s.attention.questions.push(question));
    ensure!(guarded(&rt.state) && blocking(&rt.state).unwrap().id == "sync-question");
    let approval = serde_json::from_value(serde_json::json!({
        "id":"test-permission","agent":"chat-demo","session":target.session,"block":target.block,
        "kind":"approval","body":"Allow this command?"
    }))?;
    rt.update(move |s, _| s.attention.questions.push(approval));
    step(&mut rt);
    ensure!(guarded(&rt.state));
    for width in [1380., 390.] {
        rt.set_viewport((width, 760.), 1.);
        for _ in 0..8 { step(&mut rt); }
        ensure!(rt.find("terminal-attention").is_some(), "Missing Terminal dot at {width}");
        screenshot(&mut rt, &dir.join(format!("terminal-attention-{width}.png")))?;
    }
    rt.update(|s, _| {
        s.chat.as_mut().unwrap().bridge.prompt = Some(server_api::chat::Permission {
            question: "test-permission".into(),
            tool: "Bash".into(),
            input: "{\n  \"command\": \"cargo test upload\"\n}".into(),
        })
    });
    for _ in 0..5 {
        step(&mut rt);
    }
    ensure!(rt.find("terminal-attention").is_none(), "Chat can already answer this approval");
    tap(&mut rt, "chat-request")?;
    ensure!(rt.find("chat-permission-allow").is_some());
    screenshot(&mut rt, &dir.join("chat-permission.png"))?;
    tap(&mut rt, "chat-panel-done")?;
    rt.update(|s, _| s.chat.as_mut().unwrap().bridge.prompt = None);
    step(&mut rt);
    tap(&mut rt, "chat-request")?;
    ensure!(
        !active(&rt.state)
            && rt.state.compact_drafts[&target]
                .text
                .contains("confirmed byte")
    );
    rt.update(|s, tx| {
        let mut a = agent(s).unwrap().clone();
        a.archived_at = Some(42);
        let mut archive = server_api::archive::Archive::default();
        archive.agents.push(a);
        s.archive = Arc::new(archive);
        archived(s, "chat-demo", 42, tx);
        let c = s.chat.as_mut().unwrap();
        c.entries.push(Entry {
            kind: Kind::Assistant,
            title: String::new(),
            text: "The upload resumed from the last confirmed byte.".into(),
            call: String::new(),
            time: "2026-12-24T15:34:00Z".into(),
            offset: 1,
            index: 0,
            failed: false,
            images: 0,
            recorded: false,
            preview: false,
        });
    });
    for _ in 0..5 {
        step(&mut rt);
    }
    ensure!(rt.find("chat-archive-close").is_some());
    screenshot(&mut rt, &dir.join("chat-archive.png"))?;
    rt.key(crate::proof::app_chord('f'));
    step(&mut rt);
    ensure!(rt.find(QUERY).is_some(), "Find inside the archive");
    rt.key(rune::Key::Escape.into());
    step(&mut rt);
    ensure!(rt.find("chat-archive-close").is_some() && rt.find(QUERY).is_none(),
        "Escape should leave the archive open");
    message_actions(&mut rt, "chat-message/1/0", true)?;
    ensure!(rt.find("context-menu-item-chat-quote").is_none());
    tap(&mut rt, "context-menu-item-chat-copy")?;
    message_actions(&mut rt, "chat-message/1/0", true)?;
    tap(&mut rt, "context-menu-item-chat-opinion")?;
    screenshot(&mut rt, &dir.join("chat-opinion.png"))?;
    tap(&mut rt, "chat-new-opinion")?;
    ensure!(
        rt.state.launch.open
            && rt.state.launch.prompt.text.contains("second opinion")
            && rt.state.launch.prompt.text.contains("> ")
    );
    step(&mut rt);
    ensure!(rt.find("chat-archive-close").is_none());
    screenshot(&mut rt, &dir.join("chat-opinion-draft.png"))?;
    println!("PASS Chat, tools, search, quote, draft and return to terminal");
    Ok(())
}

// Exercise earlier pages, live updates and the image viewer while reading.
fn live_reading(rt: &mut rune::Runtime<State>, dir: &Path) -> Result<()> {
    let row_top = |rt: &rune::Runtime<State>, key: &str| -> Result<f32> {
        Ok(rt.elements().into_iter().find(|e| e.key.as_deref() == Some(key))
            .context("Reading position lost during live update")?.rect[1])
    };
    let saved = rt.state.chat.take().unwrap();
    let mut live = Chat {
        owner: saved.owner.clone(),
        target: saved.target.clone(),
        viewport_top: saved.viewport_top,
        viewport_height: saved.viewport_height,
        ..Default::default()
    };
    let page = |start, end| Page {
        generation: "busy".into(), start, end, source_end: end, newer: false,
        usage: Default::default(),
        entries: (start..end).map(|offset| Entry {
            offset, images: u8::from(offset == 260), text: format!("Update {offset}"),
            ..saved.entries[0].clone()
        }).collect(),
    };
    // A short tail can reach the earlier-page threshold during a small drag.
    live.merge(page(100, 123));
    rt.update(|s, tx| {
        s.chat = Some(live);
        tx.scroll_to_bottom_instant(LOG);
    });
    for _ in 0..6 { step(rt); }
    let older = |rt: &rune::Runtime<State>| -> Result<bool> {
        let row = rt.elements().into_iter().find(|e| e.key.as_deref() == Some("chat-older"))
            .context("Load earlier messages")?;
        Ok(near_top(rt.state.chat.as_ref().unwrap(), row.rect))
    };
    ensure!(!older(rt)?, "Earlier page already in range at the bottom");
    rt.touch(8, rune::TouchPhase::Started, 190., 240., 0.1);
    for i in 1..=8 {
        rt.touch(8, rune::TouchPhase::Moved, 190., 240. + 16. * i as f32, 0.1 + i as f64 / 60.);
        step(rt);
    }
    let c = rt.state.chat.as_ref().unwrap();
    ensure!(older(rt)? && c.away, "Drag should bring earlier messages into range");
    let key = format!("chat-row/{}", c.anchor.context("Visible message")?);
    let top = row_top(rt, &key)?;
    rt.update(|s, tx| {
        let c = s.chat.as_mut().unwrap();
        c.request = ReadPage::Earlier;
        c.apply_page(page(0, 100), tx);
        c.request = ReadPage::Next;
    });
    for _ in 0..6 {
        step(rt);
        let after = row_top(rt, &key)?;
        ensure!((after - top).abs() < 1., "Loading earlier messages moved {key} from {top} to {after}");
    }
    screenshot(rt, &dir.join("chat-after-older.png"))?;
    rt.touch(8, rune::TouchPhase::Moved, 190., 400., 0.3);
    step(rt);
    ensure!((row_top(rt, &key)? - top - 32.).abs() < 1., "Drag should continue after paging");
    rt.touch(8, rune::TouchPhase::Ended, 190., 400., 0.6);
    let mut live = rt.state.chat.take().unwrap();
    live.request = ReadPage::Latest;
    live.merge(page(0, 300));
    live.request = ReadPage::Next;
    rt.update(|s, tx| {
        s.chat = Some(live);
        tx.scroll_to_bottom_instant(LOG);
    });
    for _ in 0..6 { step(rt); }
    // Hold a short drag while new output would evict rows above the viewport.
    rt.touch(9, rune::TouchPhase::Started, 190., 190., 1.);
    for i in 1..=12 {
        rt.touch(9, rune::TouchPhase::Moved, 190., 190. + 16. * i as f32, 1. + i as f64 / 60.);
        step(rt);
    }
    let held = rt.elements().into_iter().find(|e| {
        e.key.as_deref().is_some_and(|k| k.starts_with("chat-message/"))
            && e.rect[1] <= 382. && e.rect[1] + e.rect[3] + 6. > 382.
    }).context("Message under the finger")?;
    let top = held.rect[1];
    let key = held.key.unwrap();
    screenshot(rt, &dir.join("chat-live-drag.png"))?;
    rt.update(|s, _| { s.chat.as_mut().unwrap().merge(page(300, 320)); });
    for _ in 0..6 {
        step(rt);
        let after = row_top(rt, &key)?;
        ensure!((after - top).abs() < 1., "Live update moved the held row from {top} to {after}");
    }
    rt.touch(9, rune::TouchPhase::Ended, 190., 382., 2.);
    // Reload the live window for a separate update with the viewer open.
    rt.update(|s, tx| {
        let c = s.chat.as_mut().unwrap();
        c.request = ReadPage::Latest;
        c.merge(page(0, 300));
        c.request = ReadPage::Next;
        tx.scroll_to_bottom_instant(LOG);
    });
    for _ in 0..6 { step(rt); }
    rt.update(|_, tx| tx.scroll_center_in_instant(LOG, "chat-image/260/0"));
    for _ in 0..6 { step(rt); }
    ensure!(rt.state.chat.as_ref().unwrap().away, "Scrolled back to the earlier image");
    let before = row_top(rt, "chat-message/260/0")?;
    tap(rt, "chat-image/260/0")?;
    ensure!(viewer_open(&rt.state));
    rt.update(|s, _| { s.chat.as_mut().unwrap().merge(page(300, 301)); });
    for _ in 0..6 { step(rt); }
    ensure!(viewer_open(&rt.state), "Live update closed the image");
    tap(rt, "chat-image-close")?;
    ensure!((row_top(rt, "chat-message/260/0")? - before).abs() < 1.);
    rt.update(|s, tx| {
        s.chat = Some(saved);
        tx.scroll_to_bottom_instant(LOG);
    });
    for _ in 0..6 { step(rt); }
    Ok(())
}

pub(crate) fn live(rt: &mut rune::Runtime<State>, dir: &Path, provider: &str) -> Result<()> {
    use crate::proof::wait;
    wait(rt, |s| agent(s).is_some() && s.snapshot.frame.is_some())
        .context("Active chat fixture")?;
    // Android restores per-connection drafts before opening a task. The
    // headless desktop fixture has no saved connection by default.
    rt.update(|s, _| {
        command_ui::CommandView::restore_connection_state(s, "chat-phone".into(), false);
    });
    if provider == "claude" {
        rt.set_viewport((390., 800.), 1.);
    }
    for _ in 0..8 {
        step(rt);
    }
    tap(rt, "chat-toggle")?;
    wait(rt, |s| {
        s.chat.as_ref().is_some_and(|c| {
            c.entries
                .iter()
                .any(|e| e.text.contains("last confirmed byte"))
        })
    })
    .context("History")?;
    // Evict the prompt as if a long turn had pushed it out of the loaded
    // window. Exercise the real prompt index, page request and restoration.
    rt.update(|s, _| {
        let c = s.chat.as_mut().unwrap();
        c.start = c.entries.last().unwrap().offset;
        c.entries.retain(|e| e.offset >= c.start);
        c.jumps = Default::default();
    });
    for _ in 0..6 { step(rt); }
    tap(rt, "chat-last-prompt")?;
    // Earlier pages may load behind the prompt as it comes into view, so it
    // need not stay first in the window. It must be loaded and on screen.
    let prompt = |s: &State| s.chat.as_ref()
        .and_then(|c| c.entries.iter().find(|e| e.kind == Kind::User && e.images == 5))
        .map(|e| e.offset);
    wait(rt, |s| prompt(s).is_some()).context("Last prompt beyond the current window")?;
    for _ in 0..6 { step(rt); }
    let c = rt.state.chat.as_ref().unwrap();
    let key = format!("chat-message/{}/0", prompt(&rt.state).context("Last prompt")?);
    let top = rt.elements().into_iter().find(|e| e.key.as_deref() == Some(&key))
        .context("Off-page prompt")?.rect[1] - c.viewport_top;
    ensure!(top < c.viewport_height, "Off-page prompt below the view at {top}");
    ensure!(top >= 0., "Off-page prompt clipped at {top}");
    tap(rt, "chat-find")?;
    wait(rt, |s| {
        s.chat.as_ref().is_some_and(|c| !c.index.hits.is_empty())
    })
    .context("Prompt timeline")?;
    let prompt = &rt.state.chat.as_ref().unwrap().index.hits[0];
    let hit = format!("chat-hit/{}/{}", prompt.offset, prompt.index);
    tap(rt, &hit)?;
    ensure!(rt.find("compact-terminal-keys").is_none());
    let c = rt.state.chat.as_ref().unwrap();
    let image = c
        .entries
        .iter()
        .find(|e| e.images > 0)
        .context("Attachment")?;
    ensure!(image.images == 5);
    if provider == "codex" {
        let ops = c.entries.iter().filter(|e| e.recorded).collect::<Vec<_>>();
        ensure!(ops.iter().map(|e| e.title.as_str()).collect::<Vec<_>>() == ["Read", "Search", "List"]);
        ensure!(ops.iter().all(|e| e.call.is_empty()));
        let group = format!("chat-group/{}/0", ops[0].offset);
        ensure!(crate::proof::accessibility_node(&rt.accessibility_json(), &group)
            .is_some_and(|n| n["name"] == "Show 1 read · 1 search · 1 listing"));
    }
    ensure!(attachments::display(c, image).0 == "How does recovery work?",
        "Image controls should replace server placeholders");
    let key = format!("chat-image/{}/0", image.offset);
    let last = format!("chat-image/{}/4", image.offset);
    ensure!(rt.find(&key).context("First image")?.1 == rt.find(&last).context("Last image")?.1);
    let offset = image.offset;
    wait(rt, |s| {
        s.chat
            .as_ref()
            .is_some_and(|c| c.thumbnails.loaded((offset, 4)).is_some())
    })
    .context("Inline thumbnails")?;
    step(rt);
    screenshot(rt, &dir.join("thumbnails.png"))?;
    let strip = rt.elements().iter().find(|e| e.key.as_deref() == Some(&*format!("chat-images/{offset}/0")))
        .map(|e| e.rect).context("Thumbnail strip")?;
    for index in 0..5 {
        let key = format!("chat-image/{offset}/{index}");
        let cell = rt.elements().iter().find(|e| e.key.as_deref() == Some(&*key)).map(|e| e.rect)
            .context("Thumbnail")?;
        ensure!((cell[3] - 104.).abs() <= 1. && cell[2] >= 47. && cell[2] <= 3. * 88. + 17.,
            "Thumbnails fit their pictures with an even inset: {cell:?} in {strip:?}");
    }
    tap(rt, &key)?;
    wait(rt, |s| {
        s.chat
            .as_ref()
            .and_then(|c| c.image.as_ref())
            .is_some_and(|im| im.pixels.is_some())
    })
    .context("Decode image")?;
    tap(rt, "chat-image-next")?;
    wait(rt, |s| s.chat.as_ref().and_then(|c| c.image.as_ref()).is_some_and(|im| im.pixels.is_some()))?;
    screenshot(rt, &dir.join("image-viewer.png"))?;
    // The full-window viewer starts its toolbar after the Mac window buttons.
    let (viewport, scale) = (rt.window_viewport(), rt.window_scale());
    rt.set_viewport((1380., 820.), 1.);
    let inset = crate::APP_CHROME.titlebar_inset();
    rt.set_titlebar_inset(inset);
    for _ in 0..6 {
        step(rt);
    }
    let title = rt
        .elements()
        .iter()
        .find(|e| e.text.as_deref().is_some_and(|t| t.starts_with("Image ") && t.contains(" of ")))
        .map(|e| e.rect)
        .context("Image viewer title")?;
    ensure!(title[0] >= inset, "The viewer title should clear the window buttons: {title:?}");
    screenshot(rt, &dir.join("image-viewer-desktop.png"))?;
    rt.set_titlebar_inset(0.);
    rt.set_viewport(viewport, scale);
    for _ in 0..6 {
        step(rt);
    }
    tap(rt, "chat-image-save")?;
    let (kind, options) = rt.file_dialog().context("Image destination")?;
    ensure!(kind == rune::FileDialogKind::Save
        && options.file_name.as_deref().is_some_and(|name| name.ends_with("-2.png")));
    rt.resolve_file_dialog_handle(None)?;
    step(rt);
    ensure!(rt.find("chat-image-save").is_some());
    let destination = dir.join("original.png");
    tap(rt, "chat-image-save")?;
    rt.resolve_file_dialog_handle(Some(rune::FileHandle::from_path(&destination)))?;
    wait(rt, |s| s.chat.as_ref().and_then(|c| c.image.as_ref()).is_some_and(|im| im.saved))?;
    screenshot(rt, &dir.join("image-saved.png"))?;
    rt.key(rune::Key::Left.into());
    step(rt);
    wait(rt, |s| s.chat.as_ref().and_then(|c| c.image.as_ref())
        .is_some_and(|im| im.index == 0 && im.pixels.is_some() && !im.saved)).context("Previous image key")?;
    rt.key(rune::Key::Right.into());
    step(rt);
    wait(rt, |s| s.chat.as_ref().and_then(|c| c.image.as_ref())
        .is_some_and(|im| im.index == 1 && im.pixels.is_some())).context("Next image key")?;
    tap(rt, "chat-image-close")?;
    screenshot(rt, &dir.join("history.png"))?;
    file_download(rt, dir)?;
    wait(rt, ready)?;
    tap(rt, "composer-attach-image")?;
    ensure!(rt.file_dialog_multiple(), "Chat should accept multiple images");
    rt.resolve_file_dialog_handle(Some(rune::FileHandle::from_bytes(
        "screen.png",
        std::fs::read(dir.join("history.png"))?,
    )))?;
    wait(rt, |s| s.compact_images.values().flatten().any(|a| a.pixels.is_some()))
    .context("Chat attachment thumbnail")?;
    step(rt);
    ensure!(rt.find("chat-remove-attachment").is_some());
    let target = rt.state.snapshot.selected.clone().context("Draft target")?;
    ensure!(rt.state.compact_drafts[&target].text.is_empty());
    screenshot(rt, &dir.join("attached.png"))?;
    tap(rt, "chat-preview-attachment/0")?;
    wait(rt, crate::rex_ui::file_loaded).context("Open attached image")?;
    screenshot(rt, &dir.join("draft-full.png"))?;
    let old_path = rt.state.compact_images[&target][0].path.clone();
    tap(rt, "chat-annotate")?;
    for _ in 0..5 {
        step(rt);
    }
    let (x, y) = rt.find("markup-area").context("Editor canvas")?;
    rt.pointer_down(x - 60., y + 52.);
    rt.pointer_move(x + 42., y - 46.);
    rt.pointer_up(x + 42., y - 46.);
    step(rt);
    tap(rt, "markup-Ellipse")?;
    rt.pointer_down(x - 20., y - 40.);
    rt.pointer_move(x + 60., y + 24.);
    rt.pointer_up(x + 60., y + 24.);
    step(rt);
    screenshot(rt, &dir.join("markup.png"))?;
    ensure!(
        markup::proof_state(&rt.state).0 == 2,
        "Draw two shapes {:?}",
        markup::proof_state(&rt.state)
    );
    tap(rt, "markup-undo")?;
    tap(rt, "markup-apply")?;
    wait(rt, |s| {
        s.markup.is_none() || markup::proof_state(s).1.is_some()
    })
    .context("Apply annotation")?;
    ensure!(
        rt.state.markup.is_none(),
        "Apply {:?}",
        markup::proof_state(&rt.state)
    );
    ensure!(
        rt.state.compact_images[&target].len() == 1
            && rt.state.compact_images[&target][0].path != old_path
    );
    tap(rt, "composer-attach-image")?;
    rt.resolve_file_dialog_handle(Some(rune::FileHandle::from_bytes(
        "second.png", std::fs::read(dir.join("history.png"))?,
    )))?;
    wait(rt, |s| draft_images(s, false, &target).len() == 2)?;
    step(rt);
    screenshot(rt, &dir.join("multiple.png"))?;
    // Paste a bare image, then a copied PNG file. Plain text still pastes as text.
    tap(rt, "compact-terminal-input")?;
    let png = std::fs::read(dir.join("history.png"))?;
    let image = rune::clipboard::ClipboardImage::from_png(png.clone()).context("Clipboard PNG")?;
    rt.paste_content(rune::clipboard::ClipboardContent::new("").with_image(image));
    wait(rt, |s| draft_images(s, false, &target).len() == 3).context("Pasted image")?;
    let copied = dir.join("copied.png");
    std::fs::write(&copied, &png)?;
    rt.paste_content(rune::clipboard::ClipboardContent::new("copied.png").with_files([copied]));
    wait(rt, |s| draft_images(s, false, &target).len() == 4).context("Pasted image file")?;
    ensure!(rt.state.compact_drafts[&target].text.is_empty(), "Image pastes must not add text");
    rt.paste("Pasted words");
    step(rt);
    ensure!(rt.state.compact_drafts[&target].text == "Pasted words"
        && draft_images(&rt.state, false, &target).len() == 4, "Text pastes stay text");
    screenshot(rt, &dir.join("pasted.png"))?;
    rt.update(|s, _| {
        s.compact_drafts.insert(target.clone(), Default::default());
    });
    let second = rt.state.compact_images[&target][1].path.clone();
    tap(rt, "chat-remove-attachment")?;
    ensure!(rt.state.compact_images[&target][0].path == second);
    for _ in 0..3 {
        tap(rt, "chat-remove-attachment")?;
    }
    ensure!(rt.find("chat-remove-attachment").is_none());
    let recipient = agent(&rt.state).unwrap().id.clone();
    rt.update(|s, _| {
        let mut share = transfer::Transfer::default();
        share.body = "Review this".into();
        share.files.push(transfer::File {
            name: "notes.txt".into(),
            bytes: std::sync::Arc::from(&b"shared notes"[..]),
        });
        s.chat_transfer = Some(share);
    });
    step(rt);
    screenshot(rt, &dir.join("destination.png"))?;
    tap(rt, &format!("chat-destination/{recipient}"))?;
    wait(rt, |s| {
        s.chat_transfer.is_none() || s.chat_transfer.as_ref().unwrap().error.is_some()
    })
    .context("Shared file")?;
    ensure!(
        rt.state.chat_transfer.is_none(),
        "Share error {:?}",
        rt.state.chat_transfer.as_ref().unwrap().error
    );
    ensure!(rt.state.compact_drafts[&target].text == "Review this");
    ensure!(std::fs::read(&rt.state.compact_images[&target][0].path)? == b"shared notes");
    step(rt);
    tap(rt, "chat-remove-attachment")?;
    rt.update(|s, _| {
        s.compact_drafts.insert(target.clone(), Default::default());
    });
    wait(rt, |s| s.chat.as_ref().is_some_and(|c| c.validated))?;
    tap(rt, "chat-menu")?;
    tap(rt, "chat-agents")?;
    wait(rt, |s| {
        s.chat
            .as_ref()
            .is_some_and(|c| c.index.hits.iter().any(|e| e.call == "historic"))
    })
    .context("Historical subagent")?;
    let e = &rt.state.chat.as_ref().unwrap().index.hits[0];
    let key = format!("chat-tool/{}/{}", e.offset, e.index);
    tap(rt, &key)?;
    wait(rt, |s| {
        s.chat.as_ref().is_some_and(|c| {
            c.index
                .outputs
                .get("historic")
                .and_then(Option::as_ref)
                .is_some_and(|e| e.text == "Checked earlier work")
        })
    })
    .context("Historical subagent result")?;
    screenshot(rt, &dir.join("activity.png"))?;
    tap(rt, "chat-panel-done")?;
    tap(rt, "chat-find")?;
    wait(rt, |s| {
        s.chat.as_ref().is_some_and(|c| c.index.hits.len() == 2)
    })
    .context("Earlier prompt")?;
    let prompt = &rt.state.chat.as_ref().unwrap().index.hits[1];
    let key = format!("chat-hit/{}/{}", prompt.offset, prompt.index);
    interrupt_and_retry(rt, &key, dir, "jump")?;
    wait(rt, in_early_history).context("Retry jump to older history")?;
    for _ in 0..10 {
        step(rt);
    }
    let saved_at = rt.state.chat.as_ref().unwrap().entries[0].offset;
    message_actions(rt, &format!("chat-message/{saved_at}/0"), provider == "claude")?;
    tap(rt, "context-menu-item-chat-save")?;
    ensure!(rt.state.chat.as_ref().unwrap().visit.marks.contains(&(saved_at, 0)));
    interrupt_and_retry(rt, "chat-latest", dir, "latest")?;
    wait(rt, |s| s.chat.as_ref().is_some_and(|c| {
        !c.history && c.pending.is_none() && c.error.is_none()
            && c.entries.last().is_some_and(|e| e.text.contains("last confirmed byte"))
    })).context("Retry latest page")?;

    let start = rt.state.chat.as_ref().unwrap().start;
    ensure!(start > saved_at);
    tap(rt, "chat-menu")?;
    tap(rt, "chat-saved")?;
    wait(rt, |s| s.chat.as_ref().is_some_and(|c| {
        c.index.saved.excerpts.get(&(saved_at, 0)).is_some_and(|t| t == "Please verify recovery.")
            && c.start == start
    })).context("Off-page saved excerpt without moving the reader")?;
    screenshot(rt, &dir.join("saved-history.png"))?;
    tap(rt, &format!("chat-unsave/{saved_at}/0"))?;
    ensure!(rt.state.chat.as_ref().unwrap().visit.marks.is_empty());
    tap(rt, "chat-panel-done")?;
    // Dismissing Find should restore the *passage*, including partial lines.
    rt.update(|_, tx| tx.scroll_to_instant(LOG, 0., 633.));
    for _ in 0..8 {
        step(rt);
    }
    let anchor = rt.state.chat.as_ref().unwrap().anchor.context("Reading anchor")?;
    let row = format!("chat-row/{anchor}");
    let row_y = |rt: &rune::Runtime<State>| rt.elements().into_iter()
        .find(|e| e.key.as_deref() == Some(&row)).map(|e| e.rect[1]).context("Reading row");
    let before = row_y(rt)?;
    screenshot(rt, &dir.join("reading-before.png"))?;
    tap(rt, "chat-find")?;
    if provider == "claude" {
        rt.set_keyboard_inset(390.);
    }
    screenshot(rt, &dir.join("find-keyboard.png"))?;
    ensure!(rt.find("compact-terminal-input").is_none(), "Find should own the keyboard");
    tap(rt, "chat-search-done")?;
    rt.set_keyboard_inset(0.);
    for _ in 0..8 {
        step(rt);
    }
    screenshot(rt, &dir.join("reading-after.png"))?;
    let after = row_y(rt)?;
    ensure!((before - after).abs() <= 1., "Find moved the reading position from {before} to {after}");
    rt.update(toggle);
    step(rt);
    rt.update(toggle);
    ensure!(rt.state.chat.as_ref().is_some_and(|c| c.cached.is_some() && c.entries.is_empty()),
        "Reopening should validate the cached passage before showing it");
    wait(rt, |s| {
        s.chat
            .as_ref()
            .is_some_and(|c| c.validated && c.restore.is_none())
    })
    .context("Restore reading position")?;
    for _ in 0..8 {
        step(rt);
    }
    screenshot(rt, &dir.join("reading-restored.png"))?;
    let restored = row_y(rt)?;
    ensure!(
        (before - restored).abs() <= 1.,
        "Restoring row moved from {before} to {restored}"
    );
    // Scrolling starts the earlier read automatically. Disconnect before
    // crossing the threshold so a fast response cannot beat the interruption.
    wait(rt, |s| s.chat.as_ref().is_some_and(|c| c.request != ReadPage::Earlier || c.pending.is_none()))?;
    let start = rt.state.chat.as_ref().unwrap().start;
    let worker = rt.state.server_worker.take();
    rt.update(|_, tx| tx.scroll_to_instant(LOG, 0., 0.));
    wait(rt, |s| s.chat.as_ref().is_some_and(|c| {
        c.request == ReadPage::Earlier && c.error.is_some()
    })).context("Interrupt automatic earlier page")?;
    rt.state.server_worker = worker;
    screenshot(rt, &dir.join("interrupted-older.png"))?;
    tap(rt, "chat-retry")?;
    wait(rt, |s| s.chat.as_ref().is_some_and(|c| {
        c.start < start && c.pending.is_none() && c.error.is_none()
    })).context("Retry earlier page")?;

    tap(rt, "chat-find")?;
    wait(rt, |s| s.chat.as_ref().is_some_and(|c| c.index.hits.len() == 2))?;
    tap(rt, &key)?;
    wait(rt, in_early_history).context("Jump to older history")?;
    tap(rt, "compact-terminal-input")?;
    rt.ime(rune::Ime::Commit("Please verify recovery.".into()));
    step(rt);
    if provider == "codex" {
        ensure!(rt.find("chat-request").is_some() && ready(&rt.state));
        ensure!(rt.find("terminal-task-status").is_some());
        ensure!(rt.find("terminal-task-question").is_some());
        screenshot(rt, &dir.join("open-question.png"))?;
        tap(rt, "chat-request")?;
        ensure!(rt.find("chat-answer").is_none() && active(&rt.state));
        screenshot(rt, &dir.join("reply-question.png"))?;
    }
    // Model the Android reader parking its last screen while Chat is visible.
    let frame = rt.state.snapshot.frame.take().context("Live preview before Chat pause")?;
    rt.state.offline_screen = Some(frame);
    ensure!(ready(&rt.state), "Chat lost control when its grid was hidden");
    tap(rt, "compact-terminal-send")?;
    if rt.state.snapshot.frame.is_none() {
        rt.state.snapshot.frame = rt.state.offline_screen.take();
    }
    ensure!(rt.state.chat.as_ref().is_some_and(|c| c.panel == Panel::None && (!c.outbox.is_empty() || !c.history)),
        "Send was redirected to a question instead of submitting the draft");
    wait(rt, |s| {
        s.chat.as_ref().is_some_and(|c| {
            c.entries
                .last()
                .is_some_and(|e| e.text == "Received the follow-up.")
        })
    })
    .context("Live response")?;
    let c = rt.state.chat.as_ref().unwrap();
    ensure!(
        !c.history
            && c.outbox.is_empty()
            && c.entries
                .iter()
                .filter(
                    |e| e.text == "Please verify recovery." && c.ack == Some((e.offset, e.index))
                )
                .count()
                == 1
            && c.entries
                .iter()
                .filter(|e| e.text == "Received the follow-up.")
                .count()
                == 1,
        "Unreconciled follow-up"
    );
    ensure!(rt.state.compact_drafts.values().all(|d| d.text.is_empty()));
    if provider == "codex" {
        wait(rt, |s| blocking(s).is_none()).context("Resolve confirmed Chat reply")?;
        ensure!(rt.find("chat-request").is_none());
    }
    crate::proof::visible_controls(rt, &["terminal-task-provider", "terminal-task-status"])?;
    let icon = rt.find("terminal-task-provider").context("Provider in Chat")?;
    let title = rt.find("terminal-task-title").context("Task in Chat")?;
    ensure!(icon.0 < title.0 && (icon.1 - title.1).abs() < 3.);
    screenshot(rt, &dir.join("live.png"))?;
    tap(rt, "compact-terminal-input")?;
    let mut target = rt.state.snapshot.selected.clone().context("Completion target")?;
    let prefix = if provider == "codex" { "Use $fixture" } else { "/fixture" };
    rt.ime(rune::Ime::Commit(prefix.into()));
    wait(rt, |s| crate::terminal::composer::completion::fixture_ready(s))
        .context("Provider catalog did not reach the composer")?;
    for _ in 0..3 { step(rt); }
    screenshot(rt, &dir.join("skill-menu.png"))?;
    tap(rt, "completion-0")?;
    ensure!(rt.state.compact_drafts[&target].text == format!("{prefix}-review "));
    ensure!(rt.state.chat.as_ref().unwrap().outbox.is_empty());
    ensure!(crate::proof::focused(rt, "compact-terminal-input"));
    rt.update(|s, tx| {
        s.compact_drafts.get_mut(&target).unwrap().clear();
        terminal::composer::draft_changed(s, false, &target);
        tx.instant();
    });
    step(rt);
    wait(rt, |s| agent(s).is_some_and(|a| a.phase != AgentPhase::Working))
        .context("Idle model fixture")?;
    if provider == "codex" {
        rt.ime(rune::Ime::Commit("/model ".into()));
        step(rt);
        tap(rt, "compact-terminal-send")?;
    } else {
        rt.ime(rune::Ime::Commit("Keep this draft".into()));
        step(rt);
        tap(rt, "chat-menu")?;
        screenshot(rt, &dir.join("model-menu.png"))?;
        tap(rt, "chat-model")?;
    }
    let unavailable = std::env::var_os("COLLIE_CHAT_MODELS_UNAVAILABLE").is_some();
    model::proof(rt, dir, unavailable)?;
    if !unavailable {
        // Apply restarted the conversation in a new terminal. The draft follows.
        let moved = rt.state.snapshot.selected.clone().context("Restarted terminal")?;
        ensure!(moved != target, "Apply should restart the conversation");
        ensure!(
            rt.state.compact_drafts.get(&target).is_none_or(|d| d.text.is_empty()),
            "The draft stayed with the closed terminal"
        );
        target = moved;
    }
    ensure!(rt.state.chat.as_ref().unwrap().outbox.is_empty());
    let expected = if provider == "codex" { "" } else { "Keep this draft" };
    ensure!(
        rt.state.compact_drafts.get(&target).map_or("", |d| d.text.as_str()) == expected,
        "The draft should follow the restarted conversation"
    );
    rt.update(|s, _| {
        if let Some(draft) = s.compact_drafts.get_mut(&target) {
            draft.clear()
        }
    });
    tap(rt, "compact-terminal-input")?;
    rt.ime(rune::Ime::Commit("/collie-workflows".into()));
    for _ in 0..3 { step(rt); }
    tap(rt, "completion-0").context("Collie workflow completion")?;
    wait(rt, crate::workflows_ui::attached).context("Open the task host's workflow catalog")?;
    ensure!(rt.state.compact_drafts[&target].text.is_empty());
    ensure!(rt.state.chat.as_ref().unwrap().outbox.is_empty());
    screenshot(rt, &dir.join("workflow-catalog.png"))?;
    if std::env::var_os("COLLIE_CHAT_WORKFLOW_PROOF").is_some() {
        crate::workflows_ui::author_proof(rt,dir)?;
    }
    tap(rt, "flow-close")?;
    for (line, key, name) in [
        (
            "/trail-review demo/engine#7 --focus 'API behavior'",
            "flow-target",
            "review",
        ),
        (
            "/trail-feature 'Preserve selection' --gated",
            "flock-field-goal",
            "feature",
        ),
        ("/trail-epic DEMO-10 --dry-run", "flock-field-epic", "epic"),
        (
            "/trail-research Compare offline maps --seconds 1200 --web --lead resumed",
            "research-objective",
            "research",
        ),
    ] {
        tap(rt, "compact-terminal-input")?;
        let prefix = format!("/trail-{name}");
        rt.ime(rune::Ime::Commit(prefix.into()));
        for _ in 0..3 {
            step(rt);
        }
        tap(rt, "completion-0").with_context(|| format!("Select {name} from Chat"))?;
        wait(rt, crate::workflows_ui::attached)?;
        ensure!(
            rt.find(key).is_some(),
            "Missing {name} form after completion"
        );
        ensure!(rt.state.compact_drafts[&target].text.is_empty());
        ensure!(rt.state.chat.as_ref().unwrap().outbox.is_empty());
        tap(rt, "flow-close")?;
        tap(rt, "compact-terminal-input")?;
        ensure!(
            crate::proof::focused(rt, "compact-terminal-input"),
            "Composer lost focus before /trail-{name}"
        );
        rt.ime(rune::Ime::Commit(line.into()));
        step(rt);
        ensure!(
            rt.state.compact_drafts[&target].text == line,
            "Incomplete /trail-{name} draft"
        );
        // Completion opens the dialog directly. A typed command goes through
        // the normal Send control, which needs an available Chat connection.
        wait(rt, |s| ready(s) && !guarded(s))
            .with_context(|| format!("Chat unavailable for /trail-{name}"))?;
        tap(rt, "compact-terminal-send")?;
        ensure!(
            rt.state.workflows.is_some(),
            "Send did not open /trail-{name} (ready {}, guarded {}, draft intact {})",
            ready(&rt.state),
            guarded(&rt.state),
            rt.state
                .compact_drafts
                .get(&target)
                .is_some_and(|d| d.text == line)
        );
        wait(rt, crate::workflows_ui::attached)
            .with_context(|| format!("Load the task host catalog for /trail-{name}"))?;
        ensure!(rt.state.compact_drafts[&target].text.is_empty());
        ensure!(rt.state.chat.as_ref().unwrap().outbox.is_empty());
        ensure!(rt.find(key).is_some(), "Missing {name} form field");
        screenshot(rt, &dir.join(format!("trail-{name}.png")))?;
        tap(rt, "flow-close")?;
    }
    tap(rt, "compact-terminal-input")?;
    let invalid = "/trail-feature --story";
    rt.ime(rune::Ime::Commit(invalid.into()));
    step(rt);
    tap(rt, "compact-terminal-send")?;
    ensure!(rt.state.compact_drafts[&target].text == invalid && rt.state.workflows.is_none());
    ensure!(rt.state.chat.as_ref().unwrap().outbox.is_empty());
    rt.update(|s, _| {
        s.notice.clear();
        s.compact_drafts.get_mut(&target).unwrap().clear();
    });
    for request in ["/collie-retro decisions", "/collie-retro-consume --pending"] {
        tap(rt, "compact-terminal-input")?;
        rt.ime(rune::Ime::Commit(request.into()));
        step(rt);
        tap(rt, "compact-terminal-send")?;
        wait(rt, |s| s.chat.as_ref().is_some_and(|c| {
            c.outbox.is_empty() && c.entries.last().is_some_and(|e| e.text.ends_with(request))
        })).context("Retro request acknowledged by the originating agent")?;
        step(rt);
        ensure!(rt.state.compact_drafts[&target].text.is_empty());
    }
    tap(rt, "compact-terminal-input")?;
    rt.ime(rune::Ime::Commit("Inspect this image".into()));
    step(rt);
    tap(rt, "composer-attach-image")?;
    rt.resolve_file_dialog_handles(Some(vec![
        rune::FileHandle::from_bytes("screen.png", std::fs::read(dir.join("history.png"))?),
        rune::FileHandle::from_bytes("logo.png", std::fs::read(dir.join("original.png"))?),
    ]))?;
    wait(rt, |s| {
        let images = draft_images(s, false, &target);
        images.len() == 2 && images.iter().all(|image| image.pixels.is_some())
    })
    .context("Attach to a typed draft")?;
    ensure!(rt.state.compact_drafts[&target].text == "Inspect this image");
    step(rt);
    screenshot(rt, &dir.join("picked-together.png"))?;
    let with_files = "/trail-feature Inspect this image";
    rt.update(|s, _| *s.compact_drafts.get_mut(&target).unwrap() = rune::TextEdit::new(with_files));
    step(rt);
    tap(rt, "compact-terminal-send")?;
    step(rt);
    ensure!(rt.state.workflows.is_none() && rt.state.compact_drafts[&target].text == with_files);
    ensure!(
        draft_images(&rt.state, false, &target).len() == 2
            && rt.state.chat.as_ref().unwrap().outbox.is_empty()
    );
    rt.update(|s, _| {
        s.notice.clear();
        *s.compact_drafts.get_mut(&target).unwrap() = rune::TextEdit::new("Inspect this image");
    });
    step(rt);
    tap(rt, "compact-terminal-send")?;
    wait(rt, |s| {
        s.chat.as_ref().is_some_and(|c| {
            c.outbox.is_empty()
                && c.entries.last().is_some_and(|e| {
                    e.text.starts_with("Inspect this image ") && c.ack == Some((e.offset, e.index))
                })
        })
    })
    .context("Sent attachment acknowledged")?;
    step(rt);
    let (offset, index) = rt.state.chat.as_ref().unwrap().ack.unwrap();
    ensure!(
        rt.find(&format!("chat-attached-preview/{offset}/{index}"))
            .is_some()
    );
    ensure!(!rt.state.compact_images.contains_key(&target));
    screenshot(rt, &dir.join("sent-image.png"))?;
    tap(rt, &format!("sent-image/{offset}/{index}/0"))?;
    wait(rt, crate::rex_ui::file_loaded).context("Open sent image")?;
    tap(rt, "rex-close")?;
    tap(rt, "composer-attach-image")?;
    rt.resolve_file_dialog_handle(Some(rune::FileHandle::from_bytes(
        "again.png",
        std::fs::read(dir.join("history.png"))?,
    )))?;
    wait(rt, |s| s.compact_images.contains_key(&target))?;
    ensure!(rt.state.compact_drafts[&target].text.is_empty());
    tap(rt, "compact-terminal-send")?;
    wait(rt, |s| s.chat.as_ref().is_some_and(|c| {
        c.outbox.first().is_some_and(|m| m.delivered)
    })).context("Rex receipt for image-only message")?;
    step(rt);
    ensure!(rt.find("chat-outgoing-image/0/0").is_some());
    screenshot(rt, &dir.join("pending-image.png"))?;
    ensure!(rt.state.compact_images.contains_key(&target)
        && rt.state.command.terminal_draft_unconfirmed(false, &target),
        "Rex receipt discarded the only saved copy before the provider confirmed the message");
    std::fs::write(std::env::var("COLLIE_CHAT_ACK_FILE")?, b"")?;
    wait(rt, |s| s.chat.as_ref().is_some_and(|c| {
        c.outbox.is_empty() && c.entries.last().is_some_and(|e| e.text.starts_with("Literal reference:"))
    })).context("Provider acknowledgement for image-only message")?;
    ensure!(!rt.state.compact_images.contains_key(&target)
        && !rt.state.command.terminal_draft_unconfirmed(false, &target));
    let c = rt.state.chat.as_ref().unwrap();
    let literal = c.entries.last().unwrap();
    let (body, images) = attachments::display(c, literal);
    ensure!(body == literal.text && images.is_empty(), "A quoted path became an attachment");
    let sent = c.entries.iter().find(|e| c.ack == Some((e.offset, e.index))).unwrap();
    let (body, images) = attachments::display(c, sent);
    ensure!(body.is_empty() && images.len() + usize::from(sent.images) == 1);
    ensure!(sent.images == u8::from(provider == "codex"));
    let only = sent.offset;
    screenshot(rt, &dir.join("image-only.png"))?;
    if provider == "claude" {
        tap(rt, "compact-terminal-input")?;
        rt.key(rune::Key::Enter.into());
        step(rt);
        ensure!(rt.state.chat.as_ref().unwrap().stopped.is_none());
        rt.state.offline_screen = rt.state.snapshot.frame.take();
        ensure!(ready(&rt.state), "Stop requires a terminal renderer");
        tap(rt, "chat-stop")?;
        if rt.state.snapshot.frame.is_none() {
            rt.state.snapshot.frame = rt.state.offline_screen.take();
        }
        wait(rt, |s| s.chat.as_ref().is_some_and(|c| c.stopped.is_some()))
            .context("Stop after sending")?;
    }
    tap(rt, "chat-toggle")?;
    tap(rt, "chat-toggle")?;
    wait(rt, |s| s.chat.as_ref().is_some_and(|c| c.entries.iter().any(|e| e.offset == only)))
        .context("Reopen conversation containing path-backed uploads")?;
    for _ in 0..6 { step(rt); }
    wait(rt, |s| s.chat.as_ref().is_some_and(|c| {
        c.thumbnails.loaded((only, 0)).is_some() && c.thumbnails.loaded((offset, 0)).is_some()
    })).context("Restore both sent image thumbnails without opening them")?;
    screenshot(rt, &dir.join("restored-uploads.png"))?;
    tap(rt, &format!("sent-image/{offset}/{index}/0"))?;
    wait(rt, crate::rex_ui::file_loaded).context("Open restored image")?;
    tap(rt, "rex-close")?;
    tap(rt, "compact-terminal-input")?;
    rt.ime(rune::Ime::Commit("/trails".into()));
    for _ in 0..3 { step(rt); }
    if provider == "codex" {
        tap(rt, "completion-0")?;
    } else {
        tap(rt, "compact-terminal-send")?;
    }
    wait(rt, |s| s.trails.open).context("Open Trails from Chat")?;
    ensure!(rt.find("trails-root").is_some());
    ensure!(rt.state.compact_drafts[&target].text.is_empty());
    ensure!(rt.state.chat.as_ref().is_none_or(|c| c.outbox.is_empty()));
    rt.update(|s, tx| s.hide_trails(tx));
    wait(rt, |s| !s.trails.open && s.chat.is_some()).context("Return from Trails to Chat")?;
    ensure!(rt.state.snapshot.selected.as_ref() == Some(&target));
    ensure!(rt.state.chat.as_ref().unwrap().outbox.is_empty());
    let host = rt
        .state
        .server_worker
        .as_ref()
        .context("Chat host")?
        .reference_host(collie::server_id::server_of(&target.session))
        .context("Chat reference host")?;
    let link = format!("collie://{host}/trail/fixture-123");
    let prompt = link.clone();
    rt.update(move |s, tx| {
        let c = s.chat.as_mut().unwrap();
        let mut entry = c.entries.last().unwrap().clone();
        entry.kind = Kind::User;
        entry.offset = c.end + 1;
        entry.images = 0;
        entry.text = format!("Check this run {prompt}");
        c.entries.push(entry);
        tx.scroll_to_bottom_instant(LOG);
    });
    for _ in 0..8 {step(rt);}
    tap(rt,&link)?;
    wait(rt,|s|s.trails.open && crate::trails_ui::resume(s)["location"]["address"]["id"]=="fixture-123")?;
    crate::proof::android_back(rt);
    wait(rt, |s| !s.trails.open && visible(s))?;
    ensure!(rt.state.snapshot.selected.as_ref() == Some(&target));
    // Exercise the real composer, send receipt and authenticated lookup.
    // There is deliberately no such Feature in this disposable host.
    tap(rt, "compact-terminal-input")?;
    rt.ime(rune::Ime::Commit("Resume DEMO-999".into()));
    for _ in 0..3 { step(rt); }
    tap(rt, "compact-terminal-send")?;
    wait(rt, |s| s.notice.contains("No unique Feature for DEMO-999"))
        .context("Chat resolves a submitted Feature command on the task host")?;
    screenshot(rt, &dir.join("trail-resume.png"))?;
    // The recording terminal accepts the final paste without writing a user
    // record. Leave Chat while the provider still hasn't acknowledged it.
    ensure!(rt.state.command.terminal_draft_unconfirmed(false, &target));
    rt.update(|s, _| s.notice.clear());
    tap(rt, "chat-toggle")?;
    ensure!(rt.find("terminal").is_some());
    wait(rt, |s| terminal::composer::retry_needed(s, false, &target))?;
    ensure!(rt.state.compact_drafts[&target].text == "Resume DEMO-999");
    tap(rt, "chat-toggle")?;
    wait(rt, ready)?;
    tap(rt, "compact-terminal-send")?;
    ensure!(rt.find("retry-keep").is_some(), "An unconfirmed send must require a choice");
    screenshot(rt, &dir.join("unconfirmed-retry.png"))?;
    tap(rt, "retry-keep")?;
    ensure!(rt.state.compact_drafts[&target].text == "Resume DEMO-999");
    println!(
        "PASS {provider} history, image viewer, picker, removal, attachment send, historical agent output, send from history, acknowledgement and terminal"
    );
    Ok(())
}

fn in_early_history(s: &State) -> bool {
    s.chat.as_ref().is_some_and(|c| {
        c.history && c.error.is_none() && c.entries.first()
            .is_some_and(|e| e.text == "Please verify recovery.")
    })
}

// Drop the transport for the tap only. The real server is available again
// when Retry is pressed, so the next page verifies the requested direction.
fn interrupt_and_retry(
    rt: &mut rune::Runtime<State>, key: &str, dir: &Path, name: &str,
) -> Result<()> {
    let anchor = rt.state.chat.as_ref().unwrap().anchor;
    let worker = rt.state.server_worker.take();
    tap(rt, key)?;
    rt.state.server_worker = worker;
    step(rt);
    ensure!(rt.find("chat-retry").is_some(), "Missing retry after interrupted {name}");
    if name == "latest" {
        for _ in 0..18 {
            step(rt);
        }
        ensure!(rt.state.chat.as_ref().unwrap().anchor == anchor,
            "A failed Latest request displaced the reader");
    }
    screenshot(rt, &dir.join(format!("interrupted-{name}.png")))?;
    tap(rt, "chat-retry")
}

fn message_actions(rt: &mut rune::Runtime<State>, key: &str, touch: bool) -> Result<()> {
    let (x, y) = rt.find(key).with_context(|| format!("Message missing: {key}"))?;
    if touch {
        rt.touch(2, rune::TouchPhase::Started, x, y, 1.0);
        for _ in 0..44 {
            step(rt);
        }
        rt.touch(2, rune::TouchPhase::Ended, x, y, 1.75);
    } else {
        rt.secondary_down(x, y);
        rt.secondary_up(x, y);
    }
    for _ in 0..3 {
        step(rt);
    }
    ensure!(
        rt.find("context-menu-item-chat-copy").is_some(),
        "Missing actions for {key}"
    );
    Ok(())
}

fn file_download(rt: &mut rune::Runtime<State>, dir: &Path) -> Result<()> {
    use crate::proof::wait;
    let source = dir.join("Collie test.apk");
    let destination = dir.join("saved.apk");
    let bytes = vec![0x5a; 9 * 1024 * 1024];
    std::fs::write(&source, &bytes)?;
    let url = collie::terminal_screen::WebLink::file(&source)
        .context("APK link")?
        .url;
    // Opening a Chat link must survive a parked terminal preview.
    let frame = rt.state.snapshot.frame.take().context("Frame before download")?;
    rt.state.offline_screen = Some(frame);
    rt.update(|s, tx| terminal::links::open_chat(s, &url, tx));
    rt.state.snapshot.frame = rt.state.offline_screen.take();
    wait(rt, crate::rex_ui::download_offered).context("Large APK metadata")?;
    ensure!(rt.find("rex-save").is_some());
    screenshot(rt, &dir.join("chat-download.png"))?;
    tap(rt, "rex-save")?;
    let (kind, options) = rt.file_dialog().context("Save picker")?;
    ensure!(
        kind == rune::FileDialogKind::Save
            && options.file_name.as_deref() == Some("Collie test.apk")
    );
    rt.resolve_file_dialog_handle(None)?;
    step(rt);
    ensure!(rt.find("rex-save").is_some());
    tap(rt, "rex-save")?;
    rt.resolve_file_dialog_handle(Some(rune::FileHandle::from_path(&destination)))?;
    wait(rt, |s| s.rex_details.is_none()).context("Save large APK")?;
    ensure!(std::fs::read(&destination)? == bytes);
    std::fs::remove_file(&destination)?;
    std::fs::remove_file(source)?;
    let notes = dir.join("notes.md");
    std::fs::write(&notes, "# Release notes\n\n**File previews** open directly in Chat.\n\n- Read Markdown with formatting\n- View the entire image\n- Save a copy with `Download`\n\nA long paragraph wraps at the same reading width as Chat, so a wide window keeps each line short enough to follow from one end to the other without losing your place.")?;
    for (path, name) in [(&notes, "text"), (&dir.join("history.png"), "image")] {
        let url = path.to_str().context("Preview path")?;
        rt.update(|s, tx| terminal::links::open_chat(s, url, tx));
        wait(rt, crate::rex_ui::file_loaded).context("Direct file preview")?;
        ensure!(rt.file_dialog().is_none() && rt.find("rex-save").is_some());
        let tree = rt.elements();
        let rect = |key: &str| tree.iter().find(|e| e.key.as_deref() == Some(key)).map(|e| e.rect);
        let overlay = rect("rex-reader").context("File reader")?;
        let viewport = rect("rex-scroll").context("File contents")?;
        ensure!(viewport[2] >= overlay[2] - 2. && viewport[3] >= overlay[3] - 64.,
            "Preview should fill the viewport below one toolbar: {viewport:?} in {overlay:?}");
        if name == "text" {
            ensure!(tree.iter().any(|e| e.text.as_deref() == Some("Release notes")),
                "Markdown heading must render without source markers");
        }
        screenshot(rt, &dir.join(format!("chat-preview-{name}.png")))?;
        if name == "text" {
            desktop_preview(rt, dir, url)?;
        }
        if name == "image" {
            image_gestures(rt, dir)?;
        }
        tap(rt, "rex-save")?;
        rt.resolve_file_dialog_handle(None)?;
        step(rt);
        ensure!(crate::rex_ui::file_loaded(&rt.state));
        tap(rt, "rex-save")?;
        rt.resolve_file_dialog_handle(Some(rune::FileHandle::from_path(&destination)))?;
        wait(rt, |s| s.rex_details.is_none()).context("Save from preview")?;
        ensure!(std::fs::read(&destination)? == std::fs::read(path)?);
        std::fs::remove_file(&destination)?;
    }
    // A path an agent names but never wrote: Rex says the file is missing, and so does Chat.
    let missing = dir.join("never-written.md");
    let url = missing.to_str().context("Missing path")?.to_owned();
    rt.update(move |s, tx| terminal::links::open_chat(s, &url, tx));
    wait(rt, |s| crate::rex_ui::preview_error(s).is_some()).context("Missing file preview")?;
    let shown = crate::rex_ui::preview_error(&rt.state).unwrap_or_default().to_owned();
    ensure!(shown == "This file doesn't exist. It may have been moved or deleted.",
        "A missing file should say so: {shown}");
    screenshot(rt, &dir.join("chat-preview-missing.png"))?;
    tap(rt, "rex-close")?;
    Ok(())
}

// On a Mac-sized window a file takes the middle column, as a report does,
// with Chat's reading width, clear of the window buttons.
fn desktop_preview(rt: &mut rune::Runtime<State>, dir: &Path, url: &str) -> Result<()> {
    let (viewport, scale) = (rt.window_viewport(), rt.window_scale());
    rt.set_viewport((1380., 820.), 1.);
    let inset = crate::APP_CHROME.titlebar_inset();
    rt.set_titlebar_inset(inset);
    for _ in 0..8 {
        step(rt);
    }
    let tree = rt.elements();
    let rect = |key: &str| tree.iter().find(|e| e.key.as_deref() == Some(key)).map(|e| e.rect);
    let reader = rect("rex-reader").context("Desktop file reader")?;
    let document = rect("rex-document").context("Desktop document")?;
    ensure!(reader[0] > inset && reader[0] + reader[2] < 1380. - 100.,
        "A desktop preview should keep the sidebar and side panel in view: {reader:?}");
    ensure!(document[2] <= crate::chat::COLUMN_WIDTH + 0.5,
        "Markdown should keep Chat's reading width: {document:?}");
    ensure!(rect("terminal-input").is_none() && rect("compact-composer").is_none(),
        "The preview covers Chat, so its composer waits for it to close");
    screenshot(rt, &dir.join("chat-preview-desktop.png"))?;
    rt.key(rune::Key::Escape.into());
    step(rt);
    ensure!(rt.state.rex_details.is_none(), "Escape should close a preview in the column");
    rt.set_titlebar_inset(0.);
    rt.set_viewport(viewport, scale);
    rt.update(|s, tx| terminal::links::open_chat(s, url, tx));
    crate::proof::wait(rt, crate::rex_ui::file_loaded).context("Reopen file preview")?;
    Ok(())
}

fn image_gestures(rt: &mut rune::Runtime<State>, dir: &Path) -> Result<()> {
    use rune::TouchPhase::{Ended, Moved, Started};
    let (x, y) = rt.find("rex-scroll").context("Image viewport")?;
    let old_font = rt.state.command.terminal_font_size();
    let double_tap = |rt: &mut rune::Runtime<State>, t: f64| {
        for (id, time) in [(71, t), (72, t + 0.1)] {
            rt.touch(id, Started, x - 50., y - 60., time);
            rt.touch(id, Ended, x - 50., y - 60., time + 0.02);
            step(rt);
        }
    };
    let transform = |rt: &rune::Runtime<State>| {
        crate::rex_ui::image_transform(&rt.state).context("Image transform")
    };
    let fit = (1., [0., 0.]);
    ensure!(transform(rt)? == fit);
    double_tap(rt, 1.);
    let zoomed = transform(rt)?;
    ensure!(zoomed.0 > 1. && zoomed.1[0] > 0., "Double tap should enlarge at the finger");
    screenshot(rt, &dir.join("chat-preview-zoom.png"))?;
    rt.touch(73, Started, x, y, 2.);
    rt.touch(73, Moved, x + 30., y - 30., 2.03);
    step(rt);
    rt.touch(73, Moved, x + 120., y - 130., 2.08);
    rt.touch(73, Ended, x + 120., y - 130., 2.1);
    step(rt);
    let panned = transform(rt)?;
    ensure!(panned.0 == zoomed.0 && panned.1[0] > zoomed.1[0] && panned.1[1] < zoomed.1[1],
        "Drag should pan the image");
    screenshot(rt, &dir.join("chat-preview-pan.png"))?;
    double_tap(rt, 3.);
    ensure!(transform(rt)? == fit, "Double tap should restore fit");
    rt.touch(74, Started, x - 40., y, 4.);
    rt.touch(75, Started, x + 40., y, 4.01);
    rt.touch(74, Moved, x - 85., y, 4.05);
    rt.touch(75, Moved, x + 85., y, 4.06);
    rt.touch(74, Ended, x - 85., y, 4.08);
    rt.touch(75, Ended, x + 85., y, 4.09);
    step(rt);
    ensure!(transform(rt)?.0 > 1., "Pinch should zoom the image");
    screenshot(rt, &dir.join("chat-preview-pinch.png"))?;
    ensure!(old_font == rt.state.command.terminal_font_size());
    Ok(())
}
