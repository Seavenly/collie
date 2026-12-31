use super::*;

fn fixture() -> Result<(tempfile::TempDir, Connection)> {
    let dir = tempfile::tempdir()?;
    super::super::initialize(dir.path())?;
    feature::recover(dir.path())?;
    epic::recover(dir.path())?;
    let c = db(dir.path())?;
    Ok((dir, c))
}

fn persist(c: &mut Connection, r: &mut V, change: Change) -> Result<()> {
    let tx = c.transaction()?;
    r["revision"] = json!(r["revision"].as_i64().unwrap_or_default() + 1);
    tx.execute(
        "INSERT OR REPLACE INTO feature_runs VALUES(?1,?1,?1,?2,?3,?4,?5)",
        params![
            label(&r["id"]),
            label(&r["state"]),
            r["revision"].as_i64(),
            now(),
            r.to_string()
        ],
    )?;
    record(&tx, r, change)?;
    tx.commit()?;
    Ok(())
}

#[test]
fn attempts_checkpoints_and_decisions_survive_restart() -> Result<()> {
    let (dir, mut c) = fixture()?;
    let mut r = json!({"id":"feature-test","goal":"Selection","state":"running","stage":"plan",
        "plannedSlices":[{"id":"S1","title":"Restore selection"}],"ledger":[],"journal":[]});
    persist(&mut c, &mut r, Change::Start)?;
    r["state"] = "waiting".into();
    r["question"] = "Approve the plan?".into();
    persist(&mut c, &mut r, Change::Save)?;
    r["state"] = "queued".into();
    r["stage"] = "build".into();
    r["question"] = V::Null;
    persist(&mut c, &mut r, Change::Save)?;
    for i in 1..=2 {
        r["state"] = "running".into();
        r["step"] = "builder".into();
        r["slice"] = "S1".into();
        r["attempts"]["S1"]["number"] = json!(i);
        persist(&mut c, &mut r, Change::Checkpoint)?;
        let tx = c.transaction()?;
        tx.execute("INSERT INTO flock_calls(run,role,provider,model,effort,started,state) VALUES('feature-test','builder','codex','model','high',1,'running')",[])?;
        let seq = tx.last_insert_rowid();
        reserve(&tx, &r, "builder", None, seq)?;
        tx.commit()?;
        r["step"] = "Check suite".into();
        persist(&mut c, &mut r, Change::Checkpoint)?;
        r["ledger"]
            .as_array_mut()
            .unwrap()
            .push(json!({"command":"make test","exit":2-i,"tail":"revealed only on demand"}));
        persist(&mut c, &mut r, Change::Save)?;
        let mut item = json!({"slice":"S1","attempt":i});
        if i == 1 {
            item["error"] = "first failure".into()
        }
        r["journal"].as_array_mut().unwrap().push(item);
        persist(&mut c, &mut r, Change::Save)?;
    }
    drop(c);
    let mut c = db(dir.path())?;
    seed(&c)?;
    let mut q = json!({"action":"trails_inspect","id":"feature-test"});
    let view = query(&mut c, &q)?;
    assert_eq!(view["legacy"], false);
    assert!(!view.to_string().contains("revealed only"));
    let nodes = array(&view["events"]);
    let checks = nodes
        .iter()
        .filter(|n| n["kind"] == "check")
        .collect::<Vec<_>>();
    assert_eq!(checks.len(), 2);
    assert_eq!(checks[0]["state"], "failed");
    assert_eq!(checks[1]["state"], "complete");
    assert_ne!(checks[0]["parent"], checks[1]["parent"]);
    assert!(
        nodes
            .iter()
            .any(|n| n["kind"] == "decision" && n["summary"] == "Approved")
    );
    let evidence = query(
        &mut c,
        &json!({"action":"trails_evidence","id":"feature-test","key":checks[0]["key"]}),
    )?;
    assert!(label(&evidence["text"]).contains("revealed only"));
    q["since"] = view["cursor"].clone();
    assert_eq!(query(&mut c, &q)?["unchanged"], true);
    c.execute(
        "UPDATE flock_calls SET usage=?,state='complete',finished=2 WHERE seq=2",
        [json!({"input_tokens":13,"output_tokens":7}).to_string()],
    )?;
    let newer = query(&mut c, &q)?;
    assert_eq!(newer["run"]["revision"], r["revision"]);
    assert_ne!(newer["cursor"], q["since"]);
    let call = array(&newer["events"])
        .iter()
        .find(|n| n["kind"] == "call" && n["attempt"] == 2)
        .unwrap();
    assert_eq!(call["input"], 13);
    assert_eq!(call["output"], 7);
    assert_eq!(call["provider"], "codex");
    assert!(
        nodes
            .iter()
            .any(|n| n["key"] == call["parent"] && n["attempt"] == 2)
    );
    Ok(())
}

#[test]
fn pages_and_filters_precede_client_merging() -> Result<()> {
    let (_dir, mut c) = fixture()?;
    let tx = c.transaction()?;
    for i in 0..140 {
        let r = json!({"id":format!("feature-{i}"),"state":if i<72{"waiting"}else{"complete"},
            "repo":"org/repo","profile":"work","goal":format!("task {i}"),"stage":"plan","revision":1});
        record(&tx, &r, Change::Start)?;
    }
    tx.commit()?;
    let mut q = json!({"action":"trails_list","kind":"feature","profile":"work","repo":"org/repo"});
    let first = query(&mut c, &q)?;
    assert_eq!(first["waiting"], 72);
    let notices = library::browse(&c, &json!({"action":"events"}))?;
    assert_eq!(notices["waiting"], 72);
    assert_eq!(notices["cursor"], 0);
    assert_eq!(array(&first["runs"]).len(), 64);
    assert!(
        array(&first["runs"])
            .iter()
            .all(|r| r["state"] == "waiting")
    );
    q["before"] = first["next"].clone();
    let second = query(&mut c, &q)?;
    assert_eq!(second["waiting"], 72);
    assert_eq!(
        array(&second["runs"])
            .iter()
            .filter(|r| r["state"] == "waiting")
            .count(),
        8
    );
    q["query"] = "TASK 139".into();
    assert_eq!(query(&mut c, &q)?["runs"][0]["id"], "feature-139");
    q["kind"] = "epic".into();
    assert_eq!(query(&mut c, &q)?["runs"], json!([]));
    Ok(())
}

#[test]
fn partial_legacy_review_is_paged_without_new_timings_or_inputs() -> Result<()> {
    let (_dir, mut c) = fixture()?;
    let steps = (0..100)
        .map(|i| {
            json!({"batch":i/4+1,"role":"reviewer","state":"complete","lens":"長".repeat(512),
        "data":"private input","task":"private prompt","output":"evidence".repeat(2000)})
        })
        .collect::<Vec<_>>();
    let run = json!({"id":"review-test","program":"full","state":"incomplete","target":"owner/name#42",
        "pin":{"head":"abc","base":"def"},"phase":"Audit","steps":steps});
    c.execute(
        "INSERT INTO runs VALUES('review-test','r','f','incomplete',1,?)",
        [run.to_string()],
    )?;
    seed(&c)?;
    let mut q = json!({"action":"trails_inspect","id":"review-test"});
    let view = query(&mut c, &q)?;
    assert_eq!(view["legacy"], true);
    assert!(view["run"]["callsUsed"].is_null());
    assert_eq!(view["run"]["head"], "abc");
    assert_eq!(view["run"]["repo"], "owner/name");
    assert!(view.to_string().len() < 100_000);
    assert!(!view.to_string().contains("private"));
    let latest = array(&view["events"]);
    assert_eq!(latest.len(), 64);
    assert!(latest.iter().all(|n| n["started"].is_null()));
    q["before"] = view["next"].clone();
    q["since"] = view["cursor"].clone();
    let older = query(&mut c, &q)?;
    assert_eq!(array(&older["events"]).len(), 37);
    assert_eq!(older["next"], V::Null);
    assert!(older["events"][36]["seq"].as_i64() < latest[0]["seq"].as_i64());
    let tx = c.transaction()?;
    tx.execute("DELETE FROM runs", [])?;
    tx.rollback()?;
    seed(&c)?;
    assert_eq!(query(&mut c, &q)?, older);
    c.execute("DELETE FROM runs", [])?;
    assert!(query(&mut c, &q).is_err());
    assert_eq!(
        c.query_row("SELECT count(*) FROM trail_nodes", [], |r| r
            .get::<_, i64>(0))?,
        0
    );
    Ok(())
}

#[test]
fn epic_wave_links_children_and_counts_each_reservation_once() -> Result<()> {
    let (_dir, mut c) = fixture()?;
    let mut epic = json!({"id":"epic-run","epic":"ENG-1","revision":1,"stage":"wave","state":"waiting",
        "stories":{"ENG-2":{"state":"ready","summary":"Build editor","blockedBy":["ENG-0"]}},
        "wave":["ENG-2"],"decisions":[]});
    record(&c, &epic, Change::Start)?;
    let q = json!({"action":"trails_inspect","id":"epic-run"});
    let wave = query(&mut c, &q)?;
    let proposed = array(&wave["events"])
        .iter()
        .find(|n| n["kind"] == "story")
        .unwrap();
    assert_eq!(proposed["state"], "proposed");
    assert_eq!(proposed["blockedBy"], json!(["ENG-0"]));
    epic["decisions"] = json!([{"at":1,"wave":["ENG-2"],"approved":["ENG-2"]}]);
    epic["wave"] = json!([]);
    epic["stage"] = "dispatch".into();
    epic["state"] = "running".into();
    epic["revision"] = 2.into();
    epic["stories"]["ENG-2"]["state"] = "running".into();
    epic["stories"]["ENG-2"]["child"] = "feature-child".into();
    record(&c, &epic, Change::Save)?;
    let child = json!({"id":"feature-child","parent":"epic-run","stage":"plan","revision":1,"state":"running"});
    record(&c, &child, Change::Start)?;
    let baseline = query(&mut c, &q)?;
    let tx = c.transaction()?;
    tx.execute(
        "INSERT INTO flock_calls(run,parent,role,provider,model,effort,started,state)
        VALUES('feature-child','epic-run','planner','claude','model','high',10,'running')",
        [],
    )?;
    reserve(&tx, &child, "planner", None, tx.last_insert_rowid())?;
    tx.commit()?;
    let current = query(&mut c, &q)?;
    assert_ne!(current["cursor"], baseline["cursor"]);
    assert_eq!(current["run"]["callsUsed"], 1);
    let events = array(&current["events"]);
    let story = events.iter().find(|n| n["key"] == proposed["key"]).unwrap();
    assert_eq!(story["child"], "feature-child");
    assert_eq!(story["parent"], proposed["parent"]);
    assert_eq!(story["batch"], proposed["batch"]);
    assert!(events.iter().all(|n| n["kind"] != "call"));
    assert!(
        events
            .iter()
            .any(|n| n["title"] == "Wave decision" && n["evidence"] == true)
    );
    let child_view = query(
        &mut c,
        &json!({"action":"trails_inspect","id":"feature-child"}),
    )?;
    assert_eq!(child_view["run"]["parent"], "epic-run");
    assert_eq!(child_view["run"]["callsUsed"], 1);
    assert_eq!(child_view["events"][1]["provider"], "claude");
    Ok(())
}

#[test]
fn live_batches_are_parallel_and_do_not_advance_mutation_revisions() -> Result<()> {
    let (_dir, mut c) = fixture()?;
    let mut r = json!({"id":"custom","revision":1,"state":"running","phase":"Compare","stage":"Compare","program":"adhoc",
        "steps":[{"batch":1,"role":"reviewer","state":"queued"},{"batch":1,"role":"critic","state":"queued"}]});
    c.execute(
        "INSERT INTO runs VALUES('custom','r','f','running',1,?)",
        [r.to_string()],
    )?;
    record(&c, &r, Change::Start)?;
    let mut q = json!({"action":"trails_inspect","id":"custom"});
    let initial = query(&mut c, &q)?;
    q["since"] = initial["cursor"].clone();
    for i in 0..2 {
        r["phase"] = r["steps"][i]["role"].clone();
        r["steps"][i]["state"] = "running".into();
        r["steps"][i]["started"] = 1.into();
        write(&c, &mut r)?;
    }
    let live = query(&mut c, &q)?;
    assert_eq!(live["run"]["revision"], 3);
    assert_eq!(array(&live["events"]).len(), 3);
    for i in 1..=2 {
        assert_eq!(live["events"][i]["key"], initial["events"][i]["key"]);
        assert_eq!(live["events"][i]["state"], "running");
        assert_eq!(live["events"][i]["parent"], initial["events"][0]["key"]);
    }
    r["phase"] = "Waiting for verification choice".into();
    assert_eq!(summary(&r)["state"], "running");
    r["pendingVerification"] = true.into();
    write(&c, &mut r)?;
    assert_eq!(query(&mut c, &q)?["run"]["state"], "waiting");
    r["verification"] = false.into();
    r["pendingVerification"] = false.into();
    write(&c, &mut r)?;
    let resolved = query(&mut c, &q)?;
    assert_eq!(resolved["run"]["state"], "running");
    assert!(
        array(&resolved["events"])
            .iter()
            .any(|n| n["kind"] == "decision" && n["summary"] == "Verification skipped")
    );
    assert_eq!(super::super::read(&c, "custom")?["revision"], 5);
    q["since"] = resolved["cursor"].clone();
    c.execute(
        "UPDATE settings SET body='replacement' WHERE id='event_stream'",
        [],
    )?;
    assert_ne!(query(&mut c, &q)?["cursor"], q["since"]);
    Ok(())
}

#[test]
fn historic_feature_failure_renders_partial_evidence_without_rewriting_the_run() -> Result<()> {
    let (_dir, mut c) = fixture()?;
    let mut r = json!({"id":"feature-old", "goal":"Restore selection", "stage":"report",
        "baseline":true,"state":"failed","error":"Check failed: test timed out",
        "commits":[{"sha":"abc","title":"First change","verified":true}],
        "plannedSlices":[{"id":"s2","title":"Keep scroll position"}]});
    persist(&mut c, &mut r, Change::Start)?;
    let evidence = query(
        &mut c,
        &json!({"action":"trails_evidence","id":"feature-old","key":"report"}),
    )?;
    let report = label(&evidence["text"]);
    for expected in [
        "Partial feature report",
        "test timed out",
        "Verified - abc",
        "Keep scroll position",
    ] {
        assert!(report.contains(expected), "{report}");
    }
    let raw: String = c.query_row(
        "SELECT body FROM feature_runs WHERE id='feature-old'",
        [],
        |r| r.get(0),
    )?;
    assert_eq!(serde_json::from_str::<V>(&raw)?, r);
    Ok(())
}

#[test]
fn terminal_result_survives_restart_until_seen_independently_of_delivery() -> Result<()> {
    let (dir, mut c) = fixture()?;
    let mut run = json!({"id":"feature-test","owner":"a","state":"running","stage":"build"});
    persist(&mut c, &mut run, Change::Start)?;
    run["state"] = json!("complete");
    run["agentApproved"] = json!(false);
    run["outcome"] = json!({"stuck":["untrusted text"]});
    persist(&mut c, &mut run, Change::Save)?;
    flock::activity::install(&c)?;
    drop(c);
    let mut snapshot = json!({"agents":[{"id":"a"},{"id":"b"}]});
    super::super::progress(dir.path(), &mut snapshot)?;
    assert_eq!(
        snapshot["agents"][0]["trail_result"]["needs_attention"],
        true
    );
    assert!(snapshot["agents"][1]["trail_result"].is_null());
    use crate::terminal::decisions::Delivery;
    let root = dir.path();
    let token = snapshot["agents"][0]["trail_result"]["token"]
        .as_str()
        .unwrap();
    let notice = handoffs::queued(root)?.pop().unwrap();
    assert!(notice.message.contains("/trail/feature-test"));
    assert!(!notice.message.contains("untrusted text"));
    assert!(notice.message.contains("1 stuck"));
    let inspect = json!({"action":"trails_inspect","id":"feature-test"});
    assert_eq!(query(&mut db(root)?, &inspect)?["resultToken"], token);
    notice.delivery(root, Delivery::Reserve)?;
    assert!(notice.delivery(root, Delivery::Reserve).is_err());
    assert!(handoffs::queued(root)?.is_empty());
    notice.delivery(root, Delivery::CancelBeforeSend)?;
    assert_eq!(handoffs::queued(root)?, [notice.clone()]);
    notice.delivery(root, Delivery::Reserve)?;
    notice.delivery(root, Delivery::Notified)?;
    let mut c = db(root)?;
    persist(&mut c, &mut run, Change::Save)?;
    assert!(handoffs::queued(root)?.is_empty());
    handoffs::seen(root, "b", token)?;
    let mut after = json!({"agents":[{"id":"a"}]});
    super::super::progress(root, &mut after)?;
    assert_eq!(after["agents"][0]["trail_result"]["token"], token);
    handoffs::seen(root, "a", token)?;
    let mut read = json!({"agents":[{"id":"a"}]});
    super::super::progress(root, &mut read)?;
    assert!(read["agents"][0]["trail_result"].is_null());
    Ok(())
}

#[test]
fn only_current_top_level_transitions_wake_the_owner() -> Result<()> {
    let (dir, mut c) = fixture()?;
    let root = dir.path();
    let mut r = json!({"id":"feature-retry","owner":"a","state":"running"});
    persist(&mut c, &mut r, Change::Start)?;
    for state in ["waiting", "failed", "interrupted", "incomplete", "complete"] {
        r["state"] = json!(state);
        persist(&mut c, &mut r, Change::Save)?;
        let notice = handoffs::queued(root)?.pop().unwrap();
        let mut v = json!({"agents":[{"id":"a"}]});
        handoffs::progress(&c, &mut v)?;
        let result = &v["agents"][0]["trail_result"];
        if state == "waiting" {
            assert!(result.is_null())
        } else {
            assert_eq!(result["needs_attention"], state != "complete");
            handoffs::seen(root, "a", result["token"].as_str().unwrap())?;
            assert_eq!(handoffs::queued(root)?.len(), 1);
        }
        r["state"] = json!("running");
        persist(&mut c, &mut r, Change::Save)?;
        assert!(
            notice
                .delivery(root, crate::terminal::decisions::Delivery::Reserve)
                .is_err()
        );
    }
    r["state"] = json!("cancelled");
    persist(&mut c, &mut r, Change::Save)?;
    r["state"] = json!("failed");
    persist(&mut c, &mut r, Change::Legacy)?;
    r["parent"] = json!("epic-parent");
    r["state"] = json!("complete");
    persist(&mut c, &mut r, Change::Save)?;
    assert!(handoffs::queued(root)?.is_empty());
    Ok(())
}

#[test]
fn junction_keeps_replaced_attempt_and_filters_before_paging() -> Result<()> {
    let (_dir, mut c) = fixture()?;
    let mut epic = json!({"id":"epic-old","epic":"DEV-1","revision":1,"stage":"dispatch","state":"running",
        "stories":{"DEV-2":{"child":"feature-first","runs":["feature-first"],"state":"running"}}});
    for i in 100..180 {
        epic["stories"][format!("DEV-{i}")] = json!({"state":"ready"});
    }
    let mut child = json!({"id":"feature-first","story":"DEV-2","parent":"epic-old","state":"failed","stage":"build"});
    persist(&mut c, &mut child, Change::Start)?;
    record(&c, &epic, Change::Start)?;
    let q = json!({"action":"trails_inspect","id":"epic-old","junction":true});
    let first = query(&mut c, &q)?;
    assert_eq!(first["next"], V::Null);
    let node = array(&first["events"])
        .iter()
        .find(|n| n["child"] == "feature-first")
        .unwrap();
    epic["revision"] = json!(2);
    epic["stories"]["DEV-2"] = json!({"child":"feature-second","runs":["feature-first","feature-second"],"state":"running"});
    c.execute(
        "INSERT INTO flock_epics VALUES('epic-old','DEV-1','running',1,'receipt',2,?)",
        [epic.to_string()],
    )?;
    record(&c, &epic, Change::Save)?;
    let evidence = json!({"action":"trails_evidence","id":"epic-old","key":node["key"]});
    let text = query(&mut c, &evidence)?["text"].clone();
    assert!(label(&text).contains("feature-first") && !label(&text).contains("feature-second"));
    c.execute(
        "UPDATE feature_runs SET body=json_set(body,'$.parent','epic-other')",
        [],
    )?;
    assert!(query(&mut c, &evidence).is_err());
    Ok(())
}

#[test]
fn junction_scope_history_ignores_unapproved_drift() -> Result<()> {
    let (_dir, mut c) = fixture()?;
    let mut epic = json!({"id":"epic-scope","epic":"DEV-1","revision":1,"stage":"dispatch","state":"running",
        "stories":{"DEV-2":{"state":"ready"}}});
    record(&c, &epic, Change::Start)?;
    epic["revision"] = json!(2);
    epic["newStories"] = json!(["DEV-3"]);
    record(&c, &epic, Change::Save)?;
    let q = json!({"action":"trails_inspect","id":"epic-scope","junction":true,"history":true});
    assert_eq!(array(&query(&mut c, &q)?["events"]).len(), 1);
    epic["revision"] = json!(3);
    epic["stories"]["DEV-3"] = json!({"state":"ready"});
    record(&c, &epic, Change::Save)?;
    record(&c, &epic, Change::Save)?;
    let events = query(&mut c, &q)?;
    assert_eq!(array(&events["events"]).len(), 2);
    assert_eq!(events["events"][1]["title"], "Scope expanded");
    Ok(())
}

#[test]
fn junction_history_is_immutable_across_poll_and_recovery() -> Result<()> {
    let (dir, mut c) = fixture()?;
    let mut r = json!({"id":"feature-time","state":"running","stage":"plan"});
    persist(&mut c, &mut r, Change::Start)?;
    r["question"] = json!("Proceed?");
    r["state"] = json!("waiting");
    persist(&mut c, &mut r, Change::Save)?;
    persist(&mut c, &mut r, Change::Save)?;
    r["state"] = json!("queued");
    r["stage"] = json!("build");
    persist(&mut c, &mut r, Change::Save)?;
    let q = json!({"action":"trails_inspect","id":"feature-time","junction":true,"history":true});
    let history = query(&mut c, &q)?;
    assert_eq!(array(&history["events"]).len(), 3);
    assert_eq!(history["events"][1]["summary"], "Proceed?");
    assert_eq!(history["events"][2]["title"], "Resumed · build");
    drop(c);
    let mut c = db(dir.path())?;
    seed(&c)?;
    assert_eq!(query(&mut c, &q)?["events"], history["events"]);
    Ok(())
}

#[test]
fn junction_child_has_one_owner_and_one_charge() -> Result<()> {
    let (_dir, mut c) = fixture()?;
    let mut run = json!({"id":"feature-owner","state":"running","stage":"review","composition":1});
    persist(&mut c, &mut run, Change::Start)?;
    run["assessment"] = json!({"id":"assessment-test","owner":"feature-owner","title":"Implementation review","state":"running","created":1});
    run["step"] = json!("Implementation review");
    persist(&mut c, &mut run, Change::Checkpoint)?;
    let mut q = json!({"action":"trails_inspect","id":"feature-owner","junction":true});
    let parent = query(&mut c, &q)?;
    q["expand"] = array(&parent["events"])
        .iter()
        .find(|n| n["child"] == "assessment-test")
        .unwrap()["key"]
        .clone();
    c.execute("INSERT INTO flock_calls(run,role,provider,model,effort,started,state) VALUES('feature-owner','critic','codex','model','high',1,'running')",[])?;
    let seq = c.last_insert_rowid();
    reserve(&c, &run, "critic", None, seq)?;
    let preview = query(&mut c, &q)?;
    assert!(
        array(&preview["events"])
            .iter()
            .any(|n| array(&n["preview"]).iter().any(|s| s["title"] == "critic"))
    );
    let detail = json!({"action":"trails_inspect","id":"assessment-test","junction":true});
    let child = query(&mut c, &detail)?;
    assert_eq!(child["run"]["parent"], "feature-owner");
    assert_eq!(child["run"]["callsUsed"], 1);
    assert_eq!(preview["run"]["callsUsed"], 1);
    c.execute("UPDATE flock_calls SET state='complete' WHERE seq=?", [seq])?;
    let updated = query(&mut c, &detail)?;
    assert_ne!(updated["cursor"], child["cursor"]);
    assert!(
        array(&updated["events"])
            .iter()
            .any(|n| n["role"] == "critic" && n["state"] == "complete")
    );
    run["state"] = json!("cancelled");
    persist(&mut c, &mut run, Change::Save)?;
    assert_eq!(query(&mut c, &detail)?["run"]["state"], "cancelled");
    run["state"] = json!("running");
    run["assessment"]["state"] = json!("failed");
    persist(&mut c, &mut run, Change::Save)?;
    run["assessment"] = V::Null;
    run["step"] = json!("Repair");
    persist(&mut c, &mut run, Change::Checkpoint)?;
    let repaired = query(&mut c, &q)?;
    assert!(
        array(&repaired["events"])
            .iter()
            .any(|node| { node["child"] == "assessment-test" && node["state"] == "failed" })
    );
    Ok(())
}

#[test]
fn junction_completed_children_fold_before_paging_and_unfold_by_identity() -> Result<()> {
    let (_dir, mut c) = fixture()?;
    for count in [3, 36, 50] {
        let id = format!("epic-size-{count}");
        let mut parent = json!({"id":id,"state":"running","revision":1,"stage":"dispatch"});
        for i in 0..count {
            let child = format!("feature-{count}-{i}");
            let story = format!("T-{}", i + 1);
            let state = if i == 0 { "waiting" } else { "complete" };
            record(
                &c,
                &json!({"id":child,"story":story,"parent":id,"state":state,"revision":1}),
                Change::Start,
            )?;
            parent["stories"][story] =
                json!({"child":child,"state":if i==0{"running"}else{"built"}});
        }
        record(&c, &parent, Change::Start)?;
        let mut q = json!({"action":"trails_inspect","id":id,"junction":true});
        let t = std::time::Instant::now();
        let view = query(&mut c, &q)?;
        let visible = array(&view["events"])
            .iter()
            .filter(|n| n["kind"] == "story")
            .count();
        eprintln!(
            "Junction {count} children, {visible} slots, {} bytes, {:?}",
            view.to_string().len(),
            t.elapsed()
        );
        assert_eq!(visible, if count == 3 { 3 } else { 1 });
        assert!(array(&view["events"]).iter().any(|n| n["story"] == "T-1"));
        q["completed"] = json!(true);
        q["since"] = view["cursor"].clone();
        let expanded = query(&mut c, &q)?;
        assert_eq!(
            array(&expanded["events"])
                .iter()
                .filter(|n| n["kind"] == "story")
                .count(),
            count
        );
        if count > 3 {
            assert_eq!(view["run"]["completedChildren"], count - 1);
        }
    }
    Ok(())
}

#[test]
fn junction_cross_page_decisions_and_history_references() -> Result<()> {
    let (_dir, mut c) = fixture()?;
    let mut child =
        json!({"id":"feature-gate","parent":"epic-large","state":"waiting","revision":1});
    record(&c, &child, Change::Start)?;
    for i in 0..75 {
        record(
            &c,
            &json!({"id":format!("feature-{i}"),"state":"waiting","revision":1}),
            Change::Start,
        )?;
    }
    let mut root = json!({"id":"epic-large","state":"running","stage":"dispatch","revision":1});
    record(&c, &root, Change::Start)?;
    let list = query(
        &mut c,
        &json!({"action":"trails_list","junction":true,"kind":"epic"}),
    )?;
    assert_eq!(list["runs"][0]["waitingChildren"], json!(["feature-gate"]));
    let mut q = json!({"action":"trails_inspect","id":"epic-large","junction":true});
    let prior = query(&mut c, &q)?;
    q["since"] = prior["cursor"].clone();
    child["state"] = json!("complete");
    child["revision"] = json!(2);
    record(&c, &child, Change::Save)?;
    let changed = query(&mut c, &q)?;
    assert_eq!(changed["run"]["id"], "epic-large");
    assert!(changed["run"]["waitingChildren"].is_null());
    for i in 2..80 {
        root["stage"] = json!(format!("stage-{i}"));
        root["revision"] = json!(i);
        record(&c, &root, Change::Save)?;
    }
    q["history"] = json!(true);
    let recent = query(&mut c, &q)?;
    assert!(recent["next"].is_number());
    q["step"] = json!("history-checkpoint-1-state");
    let anchored = query(&mut c, &q)?;
    assert_eq!(array(&anchored["events"]).last().unwrap()["key"], q["step"]);
    assert!(anchored["anchor"].is_number());
    q["history"] = json!(false);
    assert!(query(&mut c, &q).is_err());
    Ok(())
}

#[test]
fn junction_cursor_tracks_late_epic_admission() -> Result<()> {
    let (_dir, mut c) = fixture()?;
    let mut child =
        json!({"id":"feature-late","parent":"epic-late","story":"T-1","state":"complete"});
    persist(&mut c, &mut child, Change::Start)?;
    let mut q = json!({"action":"trails_inspect","id":"feature-late","junction":true});
    let first = query(&mut c, &q)?;
    assert!(first["run"]["epicSource"].is_null());
    q["since"] = first["cursor"].clone();
    let epic = json!({"stories":{"T-1":{"runs":["feature-late"]}}});
    c.execute(
        "INSERT INTO flock_epics VALUES('epic-late','T-0','running',1,'receipt',2,?)",
        [epic.to_string()],
    )?;
    let admitted = query(&mut c, &q)?;
    assert_eq!(admitted["run"]["epicSource"], "epic-late");
    Ok(())
}

#[test]
fn live_slots_follow_child_versions_across_pages_without_mutating_approval() -> Result<()> {
    let (_dir, mut c) = fixture()?;
    let mut parent = json!({"id":"epic-long","revision":1,"stage":"dispatch","state":"running",
        "stories":{"DEV-1":{"child":"feature-a","state":"running","runs":["feature-a"]},
            "DEV-2":{"state":"ready"},"DEV-3":{"state":"running","child":"feature-foreign"}}});
    let mut child = json!({"id":"feature-a","story":"DEV-1","parent":"epic-long","state":"running","stage":"build"});
    persist(&mut c, &mut child, Change::Start)?;
    record(
        &c,
        &json!({"id":"feature-foreign","parent":"epic-other","state":"complete","story":"DEV-3"}),
        Change::Start,
    )?;
    record(&c, &parent, Change::Start)?;
    parent["wave"] = json!(["DEV-2"]);
    parent["state"] = json!("waiting");
    parent["stage"] = json!("wave");
    parent["revision"] = json!(2);
    record(&c, &parent, Change::Save)?;
    for n in 0..80 {
        c.execute(
            "INSERT INTO trail_nodes(run,key,body) VALUES('epic-long',?,?)",
            params![
                format!("call-{n}"),
                json!({"kind":"call","state":"complete"}).to_string()
            ],
        )?;
    }
    let mut q = json!({"action":"trails_inspect","id":"epic-long","junction":true});
    let first = query(&mut c, &q)?;
    assert!(array(&first["events"]).iter().all(|n| n["kind"] == "call"));
    let live = array(&first["run"]["live"]);
    assert_eq!(live.len(), 3);
    assert_eq!(live[0]["state"], "proposed");
    assert!(
        live.iter()
            .any(|n| n["story"] == "DEV-3" && n["child"].is_null())
    );
    let slot = live.iter().find(|n| n["story"] == "DEV-1").unwrap();
    assert_eq!(slot["childState"], "running");
    q["since"] = first["cursor"].clone();
    assert_eq!(query(&mut c, &q)?["unchanged"], true);
    child["state"] = json!("complete");
    persist(&mut c, &mut child, Change::Save)?;
    let updated = query(&mut c, &q)?;
    assert_ne!(updated["cursor"], first["cursor"]);
    assert_eq!(updated["run"]["revision"], 2);
    assert_eq!(updated["run"]["state"], "waiting");
    assert!(
        array(&updated["run"]["live"])
            .iter()
            .any(|n| n["key"] == slot["key"]
                && n["state"] == "running"
                && n["childState"] == "complete")
    );
    q["visited"] = first["run"]["position"].clone();
    q["step"] = slot["key"].clone();
    let anchor = query(&mut c, &q)?;
    let event = array(&anchor["events"]).last().unwrap();
    assert_eq!(event["childState"], "complete");
    assert_eq!(event["state"], "running");
    assert_eq!(anchor["run"]["changes"][0]["child"], "feature-a");
    q["visited"] = anchor["run"]["position"].clone();
    assert_eq!(query(&mut c, &q)?["run"]["changes"], json!([]));
    Ok(())
}

#[test]
fn outcomes_survive_reading_and_change_on_resolution() -> Result<()> {
    let (_dir, mut c) = fixture()?;
    let mut review = json!({"id":"review-dispute","program":"full","revision":1,"state":"complete",
        "report":{"audited":{"contested":[{"id":"one"}]},"page_check":{"findings":[{}]}}});
    record(&c, &review, Change::Start)?;
    let q = json!({"action":"trails_inspect","id":"review-dispute","junction":true});
    let before = query(&mut c, &q)?;
    assert_eq!(before["run"]["outcome"]["disputes"], 1);
    assert_eq!(before["run"]["outcome"]["observations"], 1);
    assert_eq!(
        query(&mut c, &q)?["run"]["outcome"],
        before["run"]["outcome"]
    );
    review["revision"] = json!(2);
    review["report"]["audited"]["contested"][0]["resolution"] = json!("strike");
    record(&c, &review, Change::Save)?;
    let resolved = query(&mut c, &json!({"action":"trails_list","junction":true}))?;
    assert_eq!(resolved["runs"][0]["outcome"]["disputes"], 0);
    let feature = json!({"id":"feature-gap","revision":1,"state":"complete","outcome":{"uncoveredAcceptance":[{}],"deferredProof":[{},{}]}});
    let r = summary(&feature);
    assert_eq!(r["outcome"]["gaps"], 1);
    assert_eq!(r["outcome"]["deferred"], 2);
    Ok(())
}
