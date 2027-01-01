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
    let sessions = rt.state.snapshot.sessions.clone();
    let questions = rt.state.attention.questions.clone();
    let waits = rt.state.attention.waits.clone();
    let other = sessions[0].blocks[1].block_id.clone();
    rt.update(|s, _| {
        let blocks = &mut Arc::make_mut(&mut s.snapshot.sessions)[0].blocks;
        blocks[0].statuses = serde_json::from_value(json!([
            {"app":"claude-code","kind":"shell","state":"working","msg":"PR #42 review activity"}
        ])).unwrap();
        blocks[1].statuses.clear();
        s.attention.questions.clear();
        s.attention.agents.push(serde_json::from_value(json!({
            "id":"links","provider":"codex","title":"Attribution links",
            "session":target.session,"block":other,"starting":false
        })).unwrap());
        s.attention.waits = vec![serde_json::from_value(json!({
            "id":"deploy","session":target.session,"block":other,
            "note":"Deployment approval","ready":false,"until":0
        })).unwrap()];
    });
    step(rt);
    let eye = format!("task-watching-label/{}", target.block);
    let hourglass = format!("task-waiting-on/{other}");
    visible_controls(rt, &[&eye, &hourglass])?;
    screenshot(rt, &dir.join("wait-icons.png"))?;
    rt.update(|s, _| {
        s.attention.agents[0].deferred_restart = Some("first".into());
        s.attention.agents[1].deferred_restart = Some("second".into());
        s.attention.agents[1].review_pr = Some("example/project#42".into());
    });
    step(rt);
    let plain = format!("task-restart/{}", target.block);
    let review = format!("task-restart/{other}");
    let chip = format!("task-review/{other}");
    visible_controls(rt, &[&plain, &review, &chip])?;
    let x = |key: &str| rt.presented(key).map(|(r, _)| r[0]).context("restart row");
    ensure!((x(&plain)? - x(&review)?).abs() < 1. && x(&chip)? < x(&review)?,
            "Review badge shifted the queued restart icon");
    screenshot(rt, &dir.join("restart-alignment.png"))?;
    rt.update(|s, _| {
        s.snapshot.sessions = sessions;
        s.attention.agents.truncate(1);
        s.attention.agents[0].deferred_restart = None;
        s.attention.questions = questions;
        s.attention.waits = waits;
    });
    step(rt);
    let row_key = format!("block/{}", target.block);
    let row_height = |rt: &Runtime<State>| {
        rt.presented(&row_key).map(|(r, _)| r[3]).context("session row")
    };
    let normal_height = row_height(rt)?;
    rt.update(|s, _| s.attention.agents[0].deferred_restart=Some("token".into()));
    step(rt);
    let mark=format!("task-restart/{}",target.block);
    visible_controls(rt, &[&mark])?;
    ensure!(row_height(rt)? == normal_height, "Queued restart changed row height");
    ensure!(rt.presented(&mark).context("Restart icon")?.0[2] <= 18.0);
    screenshot(rt,&dir.join("restart.png"))?;
    tap(rt,"terminal-actions")?;
    expect_element(rt,"restart-agent")?;
    ensure!(rt.find("defer-restart").is_none());
    screenshot(rt,&dir.join("restart-menu.png"))?;
    rt.key(Key::Escape.into());
    step(rt);
    rt.update(|s, _| s.attention.agents[0].deferred_restart=None);
    step(rt);
    ensure!(rt.find(&mark).is_none());
    tap(rt,"terminal-actions")?;
    expect_element(rt,"restart-agent")?;
    ensure!(rt.find("defer-restart").is_none());
    screenshot(rt,&dir.join("restart-default.png"))?;
    rt.key(Key::Escape.into());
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
    rt.key(Key::Escape.into());
    step(rt);
    rt.update(|s,_|{
        s.attention.decision_inbox=true;
        s.attention.questions.retain(|q|q.kind!="reply");
        s.attention.agents[0].standing.as_mut().unwrap().source=collie::server_api::StandingSource::Reply;
        s.attention.agents.push(serde_json::from_value(json!({
            "id":"test","provider":"codex","title":"Monitoring rollout",
            "session":target.session,"block":"block:demo-alerts","starting":false
        })).unwrap());
        s.attention.questions[0].details=Some(serde_json::from_value(json!({
          "context":"Retries run for a full day. During an outage, customers could lose access to benefits until the next morning. Two hours gives the team time to intervene without paging on short disruptions.",
          "groups":[{"heading":"","options":[
            {"label":"A","text":"Alert after two hours of continuous failures.","recommended":true},
            {"label":"B","text":"Wait until the daily retry window closes.","recommended":false}
          ]}],
          "decision":{"state":"open","revision":1,"blocking":true,"messages":[]}
        })).unwrap());
        s.attention.questions.push(serde_json::from_value(json!({
            "id":"approval","kind":"approval","session":target.session,"block":"block:demo-alerts","agent":"test","body":"Allow the monitoring build?"
        })).unwrap());
    });
    step(rt);
    // An inbox decision can remain open across many unrelated turns.
    let ring = format!("task-working/{}", target.block);
    let diamond = format!("task-mark/{}", target.block);
    let cue = format!("task-questions/{}", target.block);
    visible_controls(rt, &[&diamond, &cue])?;
    rt.update(|s, _| {
        let mut second = s.attention.questions[0].clone();
        second.id = "another-decision".into();
        s.attention.questions.push(second);
    });
    step(rt);
    let elements = rt.elements();
    let mut bubbles = elements.iter().filter(|node| node.key.as_deref() == Some(&cue));
    let bubble = bubbles.next().context("Reply bubble for two questions")?;
    ensure!(
        bubbles.next().is_none()
            && bubble.text.is_none()
            && bubble.label.as_deref() == Some("Open 2 questions")
            && bubble.help.as_deref().is_some_and(|help| help.contains("2 questions")),
        "Multiple questions should share one bubble with the count on hover"
    );
    rt.update(|s, _| {
        s.attention.questions.pop();
    });
    step(rt);
    let decision = rt.state.attention.questions[0].clone();
    rt.update(|s, _| {
        let agent = &mut s.attention.agents[0];
        agent.provider = collie::server_api::Provider::Codex;
        agent.phase = collie::server_api::AgentPhase::Working;
        s.attention.questions[0] = serde_json::from_value(json!({
            "id":"follow-up","kind":"question","session":target.session,"block":target.block,
            "agent":"sync","body":"Which approach do you prefer?","asynchronous":true
        })).unwrap();
    });
    step(rt);
    laptop_scale(rt, false);
    rt.set_viewport((412., 800.), 1.);
    step(rt);
    tap(rt, "mobile-sessions")?;
    for _ in 0..24 {
        step(rt);
    }
    screenshot(rt, &dir.join("async-working.png"))?;
    visible_controls(rt, &[&ring, &cue])?;
    rt.update(|s, _| s.attention.agents[0].phase = collie::server_api::AgentPhase::Done);
    step(rt);
    visible_controls(rt, &[&diamond, &cue])?;
    rt.update(|s, _| {
        s.attention.agents[0].phase = collie::server_api::AgentPhase::Working;
        s.attention.questions[0].asynchronous = false;
    });
    step(rt);
    visible_controls(rt, &[&diamond, &cue])?;
    tap(rt, "close-compact-drawer")?;
    laptop_scale(rt, true);
    rt.update(|s, _| s.attention.questions[0] = decision);
    for provider in [collie::server_api::Provider::Claude, collie::server_api::Provider::Codex] {
        rt.update(|s, _| {
            let agent = &mut s.attention.agents[0];
            agent.provider = provider;
            agent.phase = collie::server_api::AgentPhase::Working;
        });
        step(rt);
        for _ in 0..18 {
            rt.frame(1. / 60.);
        }
        screenshot(rt, &dir.join(format!("decision-working-{}.png", provider.name())))?;
        visible_controls(rt, &[&ring, &cue])?;
        rt.update(|s, _| {
            let mut approval = s.attention.questions[1].clone();
            approval.target = target.clone();
            approval.agent = Some("sync".into());
            approval.id = "live-approval".into();
            s.attention.questions.push(approval);
        });
        step(rt);
        visible_controls(rt, &[&diamond])?;
        rt.update(|s, _| {
            s.attention.questions.pop();
        });
        step(rt);
        visible_controls(rt, &[&ring, &cue])?;
        rt.update(|s, _| {
            s.attention.agents[0].phase = collie::server_api::AgentPhase::Done;
        });
        step(rt);
        visible_controls(rt, &[&diamond, &cue])?;
    }
    for _ in 0..18 {
        rt.frame(1. / 60.);
    }
    screenshot(rt, &dir.join("decision-finished.png"))?;
    rt.update(|s, _| {
        s.attention.agents[0].provider = collie::server_api::Provider::Claude;
        s.attention.agents[0].phase = collie::server_api::AgentPhase::Idle;
    });
    step(rt);
    tap(rt, "terminal")?;
    let prior = rect(rt)?;
    // The older blocking request is in the same space, but on a different agent.
    let saved = rt.state.attention.questions.clone();
    rt.update(|s, _| {
        let mut remote = s.attention.questions[0].clone();
        remote.id = "rollout".into();
        remote.agent = Some("test".into());
        remote.target = s.attention.questions[1].target.clone();
        remote.body = "Should we pause the rollout until monitoring is live?".into();
        remote.details = Some(serde_json::from_value(json!({
            "context":"The first batch is live. Alerts for failed deployments are still being configured.",
            "groups":[{"heading":"","options":[
                {"label":"A","text":"Pause until alerts are active.","recommended":true},
                {"label":"B","text":"Continue with manual checks.","recommended":false}
            ]}],
            "decision":{"state":"open","revision":1,"blocking":true,"messages":[]}
        })).unwrap());
        let mut local = s.attention.questions[0].clone();
        local.created = 10;
        local.details.as_mut().unwrap().decision.as_mut().unwrap().batching = true;
        local.details.as_mut().unwrap().decision.as_mut().unwrap().blocking = false;
        let mut next = local.clone();
        next.id = "retry".into();
        next.created = 20;
        next.body = "Should we keep retrying after the first alert?".into();
        next.details.as_mut().unwrap().groups.clear();
        s.attention.questions = vec![remote, next, local];
    });
    let check_scope = |rt: &Runtime<State>, id: &str, scope: &str| -> Result<()> {
        let key = format!("decision-scope-{id}");
        ensure!(rt.elements().iter().any(|e| e.key.as_deref() == Some(&key)
            && e.text.as_deref() == Some(scope) && e.visible[2] > 0.),
            "Expected {scope} on {id}");
        Ok(())
    };
    rt.key(terminal_prefix_chord());
    rt.key(Key::Text("i".into()).into());
    step(rt);
    check_scope(rt, "question", "This session")?;
    let elements = rt.elements();
    for (key, name) in [
        ("decision-list", "All decisions"),
        ("decision-prev", "Previous decision"),
        ("decision-next", "Next decision"),
    ] {
        ensure!(elements.iter().any(|node| node.key.as_deref() == Some(key)
            && node.label.as_deref() == Some(name) && node.help.as_deref() == Some(name)),
            "Missing accessible navigation control {name}");
    }
    ensure!(
        elements.iter().filter(|node| node.label.as_deref() == Some("Recommended")
            && node.help.as_deref() == Some("Recommended") && node.visible[2] > 0.).count() == 1
            && !elements.iter().any(|node| node.text.as_deref() == Some("Recommended")),
        "Only the recommended choice should have a labeled star"
    );
    screenshot(rt, &dir.join("inbox-current.png"))?;
    expect_element(rt,"decision-now")?;
    ensure!(rt.elements().iter().any(|n| n.text.as_deref()==Some("Save & next")));
    let before = rt.state.attention.questions.clone();
    rt.update(|s,tx| {
        let local = s.attention.questions.iter_mut().find(|q| q.id=="question").unwrap();
        local.details.as_mut().unwrap().decision.as_mut().unwrap().draft = Some(collie::server_api::SavedAnswer {
            token:"saved".into(), answer:"A - Early\n\nOnly alert on a sustained outage.".into(), choice:Some("A - Early".into())
        });
        crate::decisions::open(s,tx);
    });
    step(rt);
    check_scope(rt,"retry","This session")?;
    visible_controls(rt,&["decision-now","decision-send"])?;
    tap(rt, "decision-field")?;
    rt.paste("Yes, keep retrying until the service recovers.");
    step(rt);
    ensure!(rt.elements().iter().any(|n| n.text.as_deref()==Some("Send 2 answers")));
    screenshot(rt, &dir.join("batch-final.png"))?;
    rt.set_viewport((390., 480.), 1.);
    step(rt);
    visible_controls(rt,&["decision-ask","decision-send","decision-dismiss"])?;
    screenshot(rt, &dir.join("batch-small.png"))?;
    rt.set_viewport((1040.,640.),1.);
    rt.update(|s,tx| {
        crate::decisions::close(s, tx);
        s.decision_drafts.clear();
        s.attention.questions=before;
        crate::decisions::open(s,tx);
    });
    step(rt);
    for key in ["decision-prev", "decision-next", "decision-close"] {
        let (x, y) = rt.find(key).context("Decision header button")?;
        rt.pointer_move(x, y);
        for _ in 0..10 {
            rt.frame(1. / 60.);
        }
        let nodes = rt.elements();
        let button = nodes.iter().find(|n| n.key.as_deref() == Some(key)).context("Button")?;
        let prefix = format!("{}/", button.path);
        let glyph = nodes.iter().find(|n| n.path.starts_with(&prefix)
            && n.rect[2..] == [16., 16.]).context("Header glyph")?;
        let [left, top, width, height] = button.rect;
        let [gx, gy, gw, gh] = glyph.rect;
        ensure!(
            (gx + gw / 2. - left - width / 2.).abs() < 0.1
                && (gy + gh / 2. - top - height / 2.).abs() < 0.1,
            "{key} glyph {:?} is off center in {:?}", glyph.rect, button.rect
        );
        screenshot(rt, &dir.join(format!("{key}-hover.png")))?;
    }
    // The dark margin on the counter side still belongs to the button.
    let ([left, top, _, height], _) = rt.presented("decision-next").context("Next target")?;
    let (x, y) = (left + 1., top + height / 2.);
    rt.pointer_move(x, y);
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    step(rt);
    check_scope(rt, "retry", "This session")?;
    tap(rt, "decision-next")?;
    check_scope(rt, "rollout", "Other session")?;
    visible_controls(rt, &["decision-field", "decision-send"])?;
    screenshot(rt, &dir.join("inbox-other.png"))?;
    tap(rt, "decision-list")?;
    let y = |id: &str| {
        rt.find(&format!("choose-{id}")).map(|point| point.1).context("Missing inbox row")
    };
    ensure!(y("question")? < y("retry")? && y("retry")? < y("rollout")?);
    screenshot(rt, &dir.join("inbox-all.png"))?;
    tap(rt, "choose-retry")?;
    tap(rt, "decision-prev")?;
    check_scope(rt, "question", "This session")?;
    tap(rt, "decision-close")?;
    rt.update(|s, tx| {
        s.attention.questions.retain(|q| q.id != "retry");
        let local = &mut s.attention.questions[1];
        local.details.as_mut().unwrap().decision.as_mut().unwrap().state = "follow_up".into();
        crate::decisions::open(s, tx);
    });
    step(rt);
    check_scope(rt, "rollout", "Other session")?;
    tap(rt, "decision-close")?;
    rt.update(|s, _| s.attention.questions = saved);
    step(rt);
    tap(rt, "terminal")?;
    rt.key(terminal_prefix_chord());
    rt.key(Key::Text("i".into()).into());
    step(rt);
    expect_element(rt, "decision-field")?;
    ensure!(rect(rt)? == prior);
    // Dense legacy context should not push the choices out of view.
    let initial = rt.state.attention.questions[0].clone();
    rt.update(|s, _| {
        let q = &mut s.attention.questions[0];
        q.body = "Apply all seven changes to the retry policy?".into();
        q.details.as_mut().unwrap().context = concat!(
            "Plan: Q1 keep the first attempt; Q2 cap retries; Q3 log failures; ",
            "Q4 notify the owner; Q5 update tests; Q6 check metrics; Q7 enable alerts.\n",
            "Affected jobs: 2 production (#101 #102) and 1 staging (#103).\n",
            "- Verify the next scheduled run."
        ).into();
    });
    step(rt);
    visible_controls(rt, &["decision-option-0-0", "decision-option-0-1"])?;
    let elements = rt.elements();
    for expected in ["Q1", "Q7", "#101 #102", "#103", "Verify the next scheduled run."] {
        ensure!(elements.iter().any(|el| el.text.as_deref() == Some(expected)),
            "Missing decision detail {expected}");
    }
    screenshot(rt, &dir.join("decision-dense.png"))?;
    rt.set_viewport((510., 430.), 1.);
    step(rt);
    visible_controls(rt, &[
        "decision-prev", "decision-next", "decision-field", "decision-jump",
        "decision-dismiss", "decision-ask", "decision-send",
    ])?;
    screenshot(rt, &dir.join("decision-dense-small.png"))?;
    visible_controls(rt, &["decision-option-0-0", "decision-option-0-1"])?;
    rt.set_viewport((1040., 640.), 1.);
    rt.update(|s, _| s.attention.questions[0] = initial);
    step(rt);
    tap(rt, "decision-option-0-0")?;
    screenshot(rt, &dir.join("decisions.png"))?;
    tap(rt, "decision-list")?;
    screenshot(rt, &dir.join("decision-list.png"))?;
    tap(rt, "choose-question")?;
    // A native prompt can include several questions, repeated in its plain-text body.
    let original = rt.state.attention.questions[1].clone();
    let groups = json!([
        {"heading":"Where should the permanent checkout live on this Mac? The build cache will move with it so the next build can reuse the existing artifacts.","options":[
            {"label":"~/dev/project","text":"Keep it alongside the other development checkouts.","recommended":true},
            {"label":"~/project","text":"Use a separate folder in the home directory.","recommended":false},
            {"label":"~/src/project","text":"Start a new folder for personal projects.","recommended":false}]},
        {"heading":"After the migration, what should happen to the branches? There are unrelated changes on the current branch that still need review.","options":[
            {"label":"Merge into main","text":"Fast-forward the main branch after verifying the migration and switch the checkout back to main.","recommended":true},
            {"label":"Stay on the current branch","text":"Leave the checkout where it is for now.","recommended":false}]},
        {"heading":"Should the new repository run the offline checks on every pull request?","options":[
            {"label":"Linux checks","text":"Run the existing test suite on a Linux worker for each push and pull request.","recommended":true},
            {"label":"Local checks","text":"Keep the current release workflow.","recommended":false}]},
        {"heading":"When the work is verified locally, should I push?","options":[
            {"label":"Push both","text":"Publish both branches together.","recommended":true},
            {"label":"Push one","text":"Keep the original repository changes local.","recommended":false},
            {"label":"Wait for approval","text":"Commit locally and wait.","recommended":false}]}
    ]);
    let body = groups.as_array().unwrap().iter()
        .map(|g| g["heading"].as_str().unwrap())
        .collect::<Vec<_>>().join("\n");
    rt.update(|s, _| {
        let q = &mut s.attention.questions[1];
        q.kind = "question".into();
        q.target = target.clone();
        q.agent = Some("sync".into());
        q.body = body.clone();
        q.details = Some(serde_json::from_value(json!({"context":"","groups":groups})).unwrap());
    });
    step(rt);
    tap(rt, "decision-next")?;
    ensure!(rt.find("decision-field").is_none());
    ensure!(!rt.elements().iter().any(|e| e.text.as_deref() == Some(body.as_str())),
        "Grouped questions repeated as a single heading");
    visible_controls(rt, &["decision-jump", "decision-close"])?;
    screenshot(rt, &dir.join("decision-groups.png"))?;
    rt.set_viewport((510., 430.), 1.);
    step(rt);
    rt.key(Key::End.into());
    step(rt);
    visible_controls(rt, &["decision-jump", "decision-close"])?;
    ensure!(rt.elements().iter().any(|e| e.text.as_deref() == Some("Wait for approval") && e.visible[3] > 10.),
        "Cannot scroll to the last option");
    screenshot(rt, &dir.join("decision-groups-small.png"))?;
    rt.set_viewport((1040., 640.), 1.);
    step(rt);
    tap(rt, "decision-prev")?;
    rt.update(|s, _| s.attention.questions[1] = original);
    rt.key(Key::Escape.into());
    step(rt);
    rt.update(|s, _| {
        s.visits.left.insert("sync".into(), now - 180);
        s.attention.dependencies.push(collie::server_api::Dependency {
            owner: "sync".into(),
            prerequisite: "test".into(),
            title: "Monitoring rollout".into(),
            reason: "The alert needs an on-call route.".into(),
        });
    });
    let mut recap = app_chord('u');
    recap.mods.shift = true;
    rt.key(recap);
    step(rt);
    expect_element(rt, "catch-up-changes")?;
    screenshot(rt, &dir.join("return.png"))?;
    tap(rt, "catch-discuss-question")?;
    expect_element(rt, "decision-field")?;
    rt.key(Key::Escape.into());
    step(rt);
    let mut hotkey = app_chord('i');
    hotkey.mods.shift = true;
    rt.key(hotkey);
    step(rt);
    tap(rt, "decision-field")?;
    let editor_height = |rt: &Runtime<State>| rt.presented("decision-editor").map(|(rect, _)| rect[3]).context("Missing decision editor");
    let empty = editor_height(rt)?;
    rt.paste("Can we retry automatically?\nHow long do we wait?\nWhat if it fails again?");
    step(rt);
    let grown = editor_height(rt)?;
    ensure!(grown > empty + 10., "Decision editor stayed at {empty} or shrank to {grown}");
    screenshot(rt, &dir.join("decision-grown.png"))?;
    rt.paste(&"\nHow often do we retry? Can you explain what happens if the connection drops during a retry and how we recover? ".repeat(14));
    step(rt);
    let capped = editor_height(rt)?;
    ensure!(capped > grown && capped <= 116., "Unexpected decision editor cap {capped}");
    screenshot(rt, &dir.join("decision-long.png"))?;
    visible_controls(rt, &["decision-ask", "decision-send"])?;
    let (x, y) = rt.find("decision-editor").context("Decision editor")?;
    let top = |rt: &Runtime<State>| rt.presented("decision-field").unwrap().0[1];
    let end = top(rt);
    for delta in [4096., -4096.] {
        rt.wheel_event(rune::WheelEvent::new(0., delta).at(x, y).notch(true));
        step(rt);
        let offset = top(rt) - end;
        ensure!(
            if delta > 0. { offset > 50. } else { offset <= 1. },
            "Decision draft scroll {delta} left offset {offset}"
        );
    }
    tap(rt, "decision-next")?;
    ensure!(rt.state.decision_drafts.iter().any(|((id, _, _), draft)| {
        id == "question" && draft.parts().1.starts_with("Can we retry automatically?")
    }), "Draft was not saved for the original decision");
    tap(rt, "decision-prev")?;
    ensure!(editor_height(rt)? == capped, "Long draft lost on return");
    step(rt);
    rt.update(|s, _| {
        s.attention.questions[0]
            .details
            .as_mut()
            .unwrap()
            .decision
            .as_mut()
            .unwrap()
            .revision += 1
    });
    step(rt);
    expect_element(rt, "decision-refresh")?;
    tap(rt, "decision-refresh")?;
    // Exercise real Markdown inside the inbox, independent of the selected Chat.
    rt.update(|s, _| {
        let thread = s.attention.questions[0].details.as_mut().unwrap().decision.as_mut().unwrap();
        thread.messages = serde_json::from_value(json!([
            {"role":"user","text":"What happens if we wait until tomorrow?","at":now},
            {"role":"agent","text":"**I’d alert after two hours.** The worker can keep retrying while someone investigates.\n\n1. **Short outage**\n   - Retry every `15 minutes`.\n   - Stay quiet if the queue recovers.\n2. **Long outage**\n   - Notify the team after eight failed checks.\n   - Keep retrying until the queue clears.","at":now,"changes":["Recommendation"]}
        ])).unwrap();
        thread.revision += 1;
    });
    step(rt);
    expect_element(rt, "decision-message-1")?;
    let (x, y) = rt.find("decision-message-1").context("Markdown reply")?;
    let initial_y = rt.presented("decision-message-0").context("Prompt")?.0[1];
    rt.wheel_event(rune::WheelEvent::new(0., 4096.).at(x, y).notch(true));
    step(rt);
    ensure!(rt.presented("decision-message-0").context("Prompt")?.0[1] > initial_y,
        "Long discussions should scroll back to the user prompt");
    visible_controls(rt, &["decision-message-0", "decision-field", "decision-send"])?;
    screenshot(rt, &dir.join("discussion-list.png"))?;
    rt.wheel_event(rune::WheelEvent::new(0., -4096.).at(x, y).notch(true));
    step(rt);
    rt.update(|s, _| {
        let thread = s.attention.questions[0].details.as_mut().unwrap().decision.as_mut().unwrap();
        thread.messages[1].text = "The alert policy is separate from retries.\n\n```toml\nretry_minutes = 15\nalert_after_failures = 8\n```".into();
        thread.revision += 1;
    });
    step(rt);
    expect_element(rt, "decision-code/question/1/0")?;
    screenshot(rt, &dir.join("discussion-code.png"))?;
    rt.update(|s,_|{
        let thread=s.attention.questions[0].details.as_mut().unwrap().decision.as_mut().unwrap();
        thread.messages=serde_json::from_value(json!([
           {"role":"user","text":"Can we wait until the next day?","at":now},
           {"role":"agent","text":"A full day could leave the queue unprocessed overnight.","at":now},
           {"role":"user","text":"How often do we retry?","at":now},
           {"role":"agent","text":"Every 15 minutes. The alert fires after eight failed attempts.","at":now,"changes":["Context","Recommendation"]}
        ])).unwrap();
        thread.revision+=1;
    });
    step(rt);
    screenshot(rt, &dir.join("discussion.png"))?;
    ensure!(rt.find("decision-option-0-0").is_none());
    tap(rt, "decision-choices")?;
    expect_element(rt, "decision-option-0-0")?;
    screenshot(rt, &dir.join("decision-choices.png"))?;
    tap(rt, "decision-thread")?;
    expect_element(rt, "decision-message-3")?;
    rt.set_viewport((510., 430.), 1.);
    step(rt);
    visible_controls(
        rt,
        &[
            "decision-field",
            "decision-ask",
            "decision-send",
            "decision-close",
        ],
    )?;
    visible_controls(rt, &["decision-current-question","decision-thread","decision-choices"])?;
    screenshot(rt, &dir.join("decisions-small.png"))?;
    rt.update(|s, _| {
        let thread = s.attention.questions[0].details.as_mut().unwrap().decision.as_mut().unwrap();
        thread.state = "follow_up".into();
        thread.delivery = Some("queued".into());
        thread.delivery_wait = Some("prompt".into());
        thread.messages.pop();
        thread.revision += 1;
    });
    step(rt);
    expect_element(rt, "decision-thread")?;
    visible_controls(rt, &["decision-close", "decision-jump"])?;
    visible_controls(rt, &["decision-delivery"])?;
    screenshot(rt, &dir.join("decision-waiting.png"))?;
    rt.update(|s, _| {
        let thread = s.attention.questions[0].details.as_mut().unwrap().decision.as_mut().unwrap();
        thread.delivery = Some("notified".into());
        thread.delivery_wait = None;
    });
    step(rt);
    visible_controls(rt, &["decision-delivery", "decision-close"])?;
    screenshot(rt, &dir.join("decision-delivered.png"))?;
    rt.update(|s, _| {
        s.attention.questions[0].details.as_mut().unwrap().decision.as_mut().unwrap().delivery = None;
    });
    step(rt);
    visible_controls(rt, &["decision-notify", "decision-close"])?;
    screenshot(rt, &dir.join("decision-notify.png"))?;
    rt.update(|s, _| {
        s.attention.questions.remove(0);
    });
    step(rt);
    ensure!(rt.find("decision-field").is_none());
    tap(rt, "decision-close")?;
    rt.update(|s, tx| {
        s.visits.left.clear();
        s.attention.dependencies.clear();
        s.attention.questions.clear();
        crate::catch_up::open(s, tx);
    });
    step(rt);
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
    if std::env::var_os("COLLIE_INBOX_KEY_PROOF").is_some() {
        // A disconnected Collie Server worker enables local notification controls without
        // connecting the demo to a real workspace.
        let socket = std::net::TcpListener::bind("127.0.0.1:0")?;
        let token = dir.join("fixture-token");
        std::fs::write(&token, "a".repeat(64))?;
        let worker = collie::server_api::Worker::start(&format!("http://{}", socket.local_addr()?), &token, || {})?;
        std::fs::remove_file(token)?;
        rt.update(move |s, _| s.server_worker = Some(worker));
        rt.set_viewport((1040., 640.), 1.);
        step(rt);
        tap(rt, "terminal")?;
        rt.key(terminal_prefix_chord());
        let mut shifted = rune::KeyEvent::from(Key::Text("I".into()));
        shifted.mods.shift = true;
        rt.key(shifted);
        step(rt);
        ensure!(rt.state.show_notifications && rt.state.decisions.is_none(), "Shift-I should open notifications");
        screenshot(rt, &dir.join("prefix-notifications.png"))?;
        println!("PASS Ctrl-A i for decisions and Ctrl-A Shift-I for notifications");
    }
    println!("PASS catch-up prefix, palette, focus, terminal geometry and ownership");
    Ok(())
}
