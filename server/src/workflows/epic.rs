//! An Epic owns scheduling and recovery. Feature owns each writable worktree.
//! The read-only Epic workspace consumes a projection, never an execution plan.
mod allowance;
mod children;
mod delivery;
mod git;
mod planning;
mod research;
mod scheduler;
pub(super) mod store;
mod tracker;

use super::{db, feature, flock, hash, host, now, owner_current, owner_live, writable};
use crate::epics;
use anyhow::{Context, Result, bail, ensure};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value as V, json};
use std::{
    fs,
    path::{Path, PathBuf},
    time::Duration,
};

fn text<'a>(v: &'a V, key: &str) -> Result<&'a str> {
    v[key]
        .as_str()
        .filter(|s| !s.is_empty())
        .with_context(|| format!("Missing {key}"))
}

fn strings(v: &V) -> impl Iterator<Item = &str> {
    v.as_array().into_iter().flatten().filter_map(V::as_str)
}

fn names(v: &V) -> Vec<String> {
    v.as_object()
        .into_iter()
        .flat_map(|m| m.keys().cloned())
        .collect()
}

fn service<T>(future: impl std::future::Future<Output = Result<T>>) -> Result<T> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(future)
}

fn check_context(root: &Path, run: &V) -> Result<()> {
    ensure!(
        !root.join("workflows.disabled").exists(),
        "Trails is disabled"
    );
    if let Some(owner) = run["owner"].as_str() {
        owner_live(root, owner)?;
    }
    git::check_repo(run)
}

fn check(root: &Path, run: &V) -> Result<()> {
    check_context(root, run)?;
    ensure!(
        flock::profile(root, run)? == run["execution"],
        "Execution profile changed. Review the epic again."
    );
    Ok(())
}

pub(super) fn recover(root: &Path) -> Result<()> {
    store::initialize(root)?;
    for entry in store::list(&db(root)?, true)? {
        let id = text(&entry, "id")?;
        let Ok(_lease) = store::lease(root, id) else {
            continue;
        };
        let mut run = store::load(root, id)?;
        if run["state"] == "running" {
            run["state"] = "interrupted".into();
            run["summary"] =
                "Service restarted. Resume to reconcile existing children and pending actions."
                    .into();
            store::save(root, &mut run)?;
        }
    }
    Ok(())
}

// A waiting controller's revision only advances on a decision, but
// sibling consumption, account readings and project policy remain live.
fn inspect_budget(root: &Path, run: &mut V) -> Result<bool> {
    let expired = run["owner"]
        .as_str()
        .map(|owner| owner_current(root, owner))
        .transpose()?
        == Some(false);
    run["ownerExpired"] = expired.into();
    if !expired && run["state"] != "complete" && run["state"] != "running" {
        allowance::inspect(root, run)?;
        return Ok(true);
    }
    Ok(false)
}

pub(super) fn handle(root: &Path, q: &V) -> Result<V> {
    let action = text(q, "action")?;
    let dry = action == "epic_preview" && q["dry_run"] == true;
    if !dry {
        store::initialize(root)?;
    }
    match action {
        "epic_list" => return Ok(json!({"runs":store::list(&db(root)?,false)?})),
        "epic_preview" => {
            let epic = epics::issue(text(q, "epic")?).context("Invalid Jira epic key")?;
            if let Some(mut run) = store::existing(root, &epic)? {
                ensure!(
                    q["program"].is_null() || q["program"] == run["program"],
                    "A different Trail owns this Epic. Reopen the approved run."
                );
                if let Some(repo) = q["repo"].as_str() {
                    ensure!(
                        run["repo"] == json!(git::repository(repo)?),
                        "Epic already exists in another repository"
                    );
                }
                run["existing"] = true.into();
                if dry {
                    return planning::snapshot(root, run, q);
                }
                inspect_budget(root, &mut run)?;
                return Ok(run);
            }
            let preview = planning::preview(root, q)?;
            if dry {
                return Ok(preview);
            }
            return store::seal(root, action, preview);
        }
        "epic_start" => {
            let receipt = text(q, "receipt")?;
            if let Some(mut previous) = store::started(root, receipt)? {
                inspect_budget(root, &mut previous)?;
                return Ok(previous);
            }
            let mut run = store::plan(root, receipt, "epic_preview")?;
            check(root, &run)?;
            planning::confirm(root, &run)?;
            let lease = store::lease(root, text(&run, "id")?)?;
            run["state"] = "running".into();
            run["stage"] = "prepare".into();
            run["created"] = now().into();
            store::insert(root, receipt, &mut run)?;
            return scheduler::spawn(root, run, lease);
        }
        _ => {}
    }
    if action == "epic_inspect" {
        let mut run = if let Some(key) = q["epic"].as_str() {
            let epic = epics::issue(key).context("Invalid Jira epic key")?;
            store::existing(root, &epic)?
                .context("No active Trails run for this epic. Check the key and host.")?
        } else {
            store::load(root, text(q, "id")?)?
        };
        if let Some(repo) = q["repo"].as_str() {
            ensure!(
                run["repo"] == json!(git::repository(repo)?),
                "Epic belongs to another repository"
            );
        }
        if !inspect_budget(root, &mut run)?
            && run["ownerExpired"] != true
            && run["revision"] == q["since"]
        {
            return Ok(json!({"id":run["id"],"unchanged":true}));
        }
        return Ok(run);
    }
    let id = text(q, "id")?;
    if action == "epic_cancel" {
        return scheduler::cancel(root, id, &q["revision"]);
    }
    let lease = store::lease(root, id)?;
    let mut run = store::load(root, id)?;
    if !q["revision"].is_null() || action == "epic_decide" {
        ensure!(
            q["revision"] == run["revision"],
            "Epic changed. Reopen it before deciding."
        );
    }
    ensure!(run["state"] != "complete", "Epic is closed");
    if action == "epic_allowance" {
        return allowance::approve(root, run, q);
    }
    if action == "epic_resume" {
        let targeted = !q["story"].is_null();
        let delivery = q["retry_delivery"] == true || q["abandon_delivery"] == true;
        ensure!(
            run["delivery"].is_object() == delivery,
            "Resolve the outstanding delivery explicitly before resuming"
        );
        ensure!(
            !(targeted && delivery || q["retry_delivery"] == true && q["abandon_delivery"] == true)
                && (!(targeted || delivery) || q["unattended"].is_null()),
            "Choose one action. Resolve the outstanding delivery separately."
        );
        if targeted || delivery {
            ensure!(
                q["revision"] == run["revision"],
                "Reopen the epic before retrying"
            );
        }
        if targeted {
            let key = text(q, "story")?;
            ensure!(
                run["outbox"].as_array().is_none_or(Vec::is_empty),
                "Jira updates are queued. Resolve them with Resume Epic before retrying a story."
            );
            ensure!(
                scheduler::retryable(&run["stories"][key]),
                "Only a blocked build can be reopened"
            );
            ensure!(
                !scheduler::has_children(&run)
                    && strings(&run["admitted"]).next().is_none()
                    && strings(&run["wave"]).next().is_none(),
                "Resolve the active wave before retrying a story"
            );
        }
    }
    if q["reauthorize"] == true {
        ensure!(
            action == "epic_resume" && q["revision"] == run["revision"],
            "Reopen this epic before resuming as owner"
        );
        ensure!(
            !owner_current(root, text(&run, "owner")?)?,
            "The original owner is still active"
        );
        let previous = json!({"owner":run["owner"],"holder":run["holder"],"at":now(),"revision":run["revision"]});
        if !run["priorOwners"].is_array() {
            run["priorOwners"] = json!([]);
        }
        run["priorOwners"].as_array_mut().unwrap().push(previous);
        run["holder"] = V::Null;
        run["owner"] = V::Null;
        check(root, &run)?;
        for key in names(&run["stories"]) {
            if let Some(reservation) = run["stories"][key]["reservation"].as_str()
                && let Some(child) = feature::by_key(root, reservation)?
            {
                feature::reauthorize(root, text(&child, "id")?, id)?;
            }
        }
        store::decision(&mut run, json!({"reauthorized":true}));
    }
    // No provider or external write is permitted by either close-out.
    if action == "epic_finish" || q["abandon_delivery"] == true {
        check_context(root, &run)?;
    } else {
        check(root, &run)?;
    }
    if q["abandon_delivery"] == true {
        ensure!(
            action == "epic_resume" && q["revision"] == run["revision"],
            "Reopen this epic before stopping delivery"
        );
        delivery::abandon(&mut run)?;
        store::save(root, &mut run)?;
        return Ok(run);
    }
    ensure!(
        run["delivery"].is_null() || action == "epic_resume",
        "Resolve the outstanding delivery first"
    );
    match action {
        "epic_decide" => scheduler::decide(root, &mut run, q)?,
        "epic_resume" => {
            if let Some(flag) = q["unattended"].as_bool() {
                ensure!(
                    !flag || writable::step(&run, "delegate")["approval"] != true,
                    "Strategy requires wave approval"
                );
                run["unattended"] = flag.into()
            }
            scheduler::resume(root, &mut run, q)?;
        }
        "epic_amend" => return tracker::amend(root, run, q),
        "epic_done" => {
            let key = text(q, "story")?;
            let story = &run["stories"][key];
            ensure!(
                story["state"] != "done"
                    && (story["label"] == "human-only"
                        || (story["label"] == "human-gate"
                            && (story["landed"] == true || story["jiraDone"] == true))),
                "Only a human-only story or landed human gate can be confirmed"
            );
            run["stories"][key]["state"] = "done".into();
            run["stories"][key]["humanDone"] = true.into();
            run["stories"][key]["needsHuman"] = V::Null;
            tracker::transition(&mut run, key, "Done");
            store::decision(&mut run, json!({"done":key}));
        }
        "epic_finish" => {
            ensure!(
                run["state"] != "running" && !scheduler::has_children(&run),
                "Wait for active children before closing the epic"
            );
            ensure!(
                run["outbox"].as_array().is_none_or(Vec::is_empty),
                "Jira updates are queued. Resume to send them before closing."
            );
            git::observe(&mut run, true)?;
            delivery::finish(&mut run)?;
            run["state"] = "complete".into();
            run["stage"] = "finished".into();
            store::save(root, &mut run)?;
            return Ok(run);
        }
        "epic_integrate" | "epic_refresh" | "epic_pr" | "epic_cleanup" => {
            ensure!(
                writable::includes(&run, "delivery"),
                "This strategy has no delivery operation"
            );
            ensure!(
                run["state"] != "running" && !scheduler::has_children(&run),
                "Wait for active children before delivery"
            );
            if let Some(receipt) = q["receipt"].as_str() {
                let approved = store::plan(root, receipt, action)?;
                ensure!(
                    approved["id"] == id && approved["revision"] == run["revision"],
                    "Delivery approval is out of date"
                );
                delivery::confirm(root, &mut run, approved, q)?;
            } else {
                let preview = delivery::preview(&run, q)?;
                return store::seal(root, action, preview);
            }
        }
        _ => bail!("Unknown epic operation"),
    }
    run["state"] = "running".into();
    run["error"] = V::Null;
    store::save(root, &mut run)?;
    scheduler::spawn(root, run, lease)
}

pub(super) fn story(root: &Path, key: &str) -> Result<V> {
    ensure!(
        epics::issue(key).as_deref() == Some(key),
        "Invalid Jira story"
    );
    service(async {
        let client = epics::jira::Jira::configured(root)
            .await?
            .context("Configure Jira in Epic settings")?;
        let row = client.work_item(key, "key,summary,description").await?;
        ensure!(row["key"] == key, "Jira returned a different story");
        Ok(
            json!({"summary":row["fields"]["summary"],"description":tracker::description(&row["fields"]["description"]),"origin":client.origin}),
        )
    })
}

pub(super) fn update_story(
    root: &Path,
    key: &str,
    origin: &str,
    comment: &str,
    token: &str,
) -> Result<()> {
    ensure!(!token.is_empty(), "Missing Jira receipt");
    service(async {
        let client = epics::jira::Jira::configured(root)
            .await?
            .context("Configure Jira in Epic settings")?;
        ensure!(client.origin == origin, "Jira site changed");
        let marker = format!("Flock {}", &hash(&json!([key, token]))[..20]);
        client
            .reconcile(key, Some("In Progress"), Some((&marker, comment)))
            .await
    })
}
