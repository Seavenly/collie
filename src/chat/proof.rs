use super::*;
use crate::{
    proof::{screenshot, step, tap},
    ui,
};
use anyhow::{Context, Result, ensure};
use collie_protocol::chat::Kind;
use rune::{Env, render::cpu_boot};
use std::{path::Path, sync::Arc};

pub(crate) fn run(mut state: State, dir: &Path) -> Result<()> {
    Arc::make_mut(&mut state.snapshot.sessions)[0].blocks[0].statuses[0].state = "done".into();
    let target = state.snapshot.selected.clone().context("Demo terminal")?;
    state.attention.agents.retain(|a| a.target != target);
    state.attention.agents.push(serde_json::from_value(serde_json::json!({
        "id":"chat-demo","provider":"codex","title":"Recover interrupted uploads","session":target.session,"block":target.block,"starting":false
    }))?);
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
        .headless_runtime(size, Env::new(true, 1.));
    cpu_boot::attach_text(&mut rt.text.atlas);
    for _ in 0..10 {
        step(&mut rt);
    }
    if rt.find("chat-toggle").is_some() {
        tap(&mut rt, "chat-toggle")?;
    } else {
        tap(&mut rt, "terminal-actions")?;
        tap(&mut rt, "terminal-chat")?;
    }
    ensure!(visible(&rt.state));
    let entries = [
        (
            Kind::User,
            "",
            "Can we resume an upload after the phone switches networks?",
            "",
        ),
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
        for (index, (kind, title, body, call)) in entries.into_iter().enumerate() {
            c.entries.push(Entry {
                kind,
                title: title.into(),
                text: body.into(),
                call: call.into(),
                time: "2026-12-24T15:34:00Z".into(),
                offset: index as u64,
                index: 0,
                failed: false,
                images: 0,
            });
        }
    });
    for _ in 0..8 {
        step(&mut rt);
    }
    screenshot(&mut rt, &dir.join("chat-phone.png"))?;
    tap(&mut rt, "chat-more/7/0")?;
    tap(&mut rt, "chat-save/7/0")?;
    ensure!(
        rt.state
            .chat
            .as_ref()
            .unwrap()
            .visit
            .marks
            .contains(&(7, 0))
    );
    for name in ["saved", "changes", "agents"] {
        tap(&mut rt, "chat-menu")?;
        screenshot(&mut rt, &dir.join("chat-menu.png"))?;
        tap(&mut rt, &format!("chat-{name}"))?;
        screenshot(&mut rt, &dir.join(format!("chat-{name}.png")))?;
        tap(&mut rt, "chat-panel-done")?;
    }
    tap(&mut rt, "chat-tool/3/0")?;
    ensure!(rt.state.chat.as_ref().unwrap().expanded.contains(&(3, 0)));
    screenshot(&mut rt, &dir.join("chat-patch.png"))?;
    tap(&mut rt, "chat-find")?;
    rt.ime(rune::Ime::Commit("confirmed byte".into()));
    step(&mut rt);
    ensure!(rt.find("chat-tool/3/0").is_none());
    screenshot(&mut rt, &dir.join("chat-search.png"))?;
    tap(&mut rt, "chat-search-done")?;
    rt.update(|_, tx| tx.scroll_to_bottom_instant(LOG));
    for _ in 0..6 {
        step(&mut rt);
    }
    tap(&mut rt, "chat-quote/7/0")?;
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
    rt.update(|s, tx| {
        let c = s.chat.as_mut().unwrap();
        for i in 0..5 {
            let mut call = c.entries[5].clone();
            let mut result = c.entries[6].clone();
            call.offset = 10 + i * 2;
            result.offset = call.offset + 1;
            call.call = format!("batch-{i}");
            result.call = call.call.clone();
            result.failed = i == 4;
            c.entries.extend([call, result]);
        }
        tx.scroll_to_bottom_instant(LOG);
    });
    for _ in 0..5 {
        step(&mut rt);
    }
    ensure!(rt.find("chat-tool/10/0").is_none());
    ensure!(rt.find("chat-tool/18/0").is_some());
    tap(&mut rt, "chat-group/10/0")?;
    ensure!(rt.find("chat-tool/10/0").is_some());
    tap(&mut rt, "chat-activity")?;
    ensure!(rt.find("chat-tool/10/0").is_none() && rt.find("chat-tool/18/0").is_some());
    rt.update(|s, tx| index::jump(s, 11, tx));
    step(&mut rt);
    ensure!(
        rt.find("chat-tool/10/0").is_some()
            && rt.state.chat.as_ref().unwrap().expanded.contains(&(10, 0))
    );
    let approval = serde_json::from_value(serde_json::json!({
        "id":"test-permission","agent":"chat-demo","session":target.session,"block":target.block,
        "kind":"approval","body":"Allow this command?"
    }))?;
    rt.update(move |s, _| s.attention.questions.push(approval));
    step(&mut rt);
    ensure!(guarded(&rt.state));
    rt.set_viewport((390., 760.), 1.);
    rt.update(|s, _| {
        s.chat.as_mut().unwrap().bridge.prompt = Some(hq::chat::Permission {
            question: "test-permission".into(),
            tool: "Bash".into(),
            input: "{\n  \"command\": \"cargo test upload\"\n}".into(),
        })
    });
    for _ in 0..5 {
        step(&mut rt);
    }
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
        let mut archive = hq::archive::Archive::default();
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
        });
    });
    for _ in 0..5 {
        step(&mut rt);
    }
    ensure!(rt.find("chat-archive-close").is_some() && rt.find("chat-quote/1/0").is_none());
    screenshot(&mut rt, &dir.join("chat-archive.png"))?;
    tap(&mut rt, "chat-archive-close")?;
    println!("PASS Chat, tools, search, quote, draft and return to terminal");
    Ok(())
}

pub(crate) fn live(rt: &mut rune::Runtime<State>, dir: &Path, provider: &str) -> Result<()> {
    use crate::proof::wait;
    wait(rt, |s| agent(s).is_some() && s.snapshot.frame.is_some())
        .context("Active chat fixture")?;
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
    let key = format!("chat-image/{}/0", image.offset);
    tap(rt, &key)?;
    wait(rt, |s| {
        s.chat
            .as_ref()
            .and_then(|c| c.image.as_ref())
            .is_some_and(|im| im.pixels.is_some())
    })
    .context("Decode image")?;
    tap(rt, &key)?;
    screenshot(rt, &dir.join("history.png"))?;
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
    tap(rt, &key)?;
    wait(rt, |s| {
        s.chat.as_ref().is_some_and(|c| {
            c.history
                && c.entries
                    .first()
                    .is_some_and(|e| e.text == "Please verify recovery.")
        })
    })
    .context("Jump to older history")?;
    tap(rt, "compact-terminal-input")?;
    rt.ime(rune::Ime::Commit("Please verify recovery.".into()));
    step(rt);
    tap(rt, "compact-terminal-send")?;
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
    screenshot(rt, &dir.join("live.png"))?;
    tap(rt, "chat-toggle")?;
    ensure!(rt.find("terminal").is_some());
    println!(
        "PASS {provider} history, inline image, historical agent output, send from history, acknowledgement and terminal"
    );
    Ok(())
}
