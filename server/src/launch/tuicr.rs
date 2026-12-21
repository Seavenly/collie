//! Serialize the Rex lookup, launch and registration so that two clients
//! opening the same review get a single terminal.
use super::{Destination, session_exists, worktree};
use crate::review::registry;
use crate::{
    Service, commands, database::with_connection as query, git, host, projects::checkout, rex,
};
use anyhow::{Context, Result, bail, ensure};
use rusqlite::{OptionalExtension, params};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    time::Duration,
};

fn address(data: &Value) -> Result<(String, String)> {
    Ok((
        rex::target("session", data["session"].as_str())?,
        rex::target("block", data["block"].as_str())?,
    ))
}

async fn live(root: &Path, key: &str) -> Result<Option<Value>> {
    let key = key.to_owned();
    let previous: Option<(String, String)> = query(root, move |db| {
        let sql = "SELECT session, block FROM review_terminals WHERE slug=?";
        Ok(db
            .query_row(sql, [key], |row| Ok((row.get(0)?, row.get(1)?)))
            .optional()?)
    })
    .await?;
    let Some((session, block)) = previous else {
        return Ok(None);
    };
    if !session_exists(&session).await? {
        return Ok(None);
    }
    let result = rex::call("session.list_blocks", json!({"session_id":session})).await?;
    if !result["blocks"]
        .as_array()
        .is_some_and(|blocks| blocks.iter().any(|b| b["block_id"] == block))
    {
        return Ok(None);
    }
    let process = rex::call(
        "com.superlogical.terminal.process",
        json!({"session_id":session,"block_id":block,"args":{}}),
    )
    .await?;
    Ok(process["last_exit"]
        .is_null()
        .then(|| json!({"session":session,"block":block})))
}

enum Review {
    Pull(String),
    Range { branch: String, revisions: String },
}

async fn launch(
    root: &Path,
    key: String,
    review: Review,
    cwd: &Path,
    session: Option<String>,
) -> Result<Value> {
    let program = host::executable("tuicr").context("tuicr is unavailable on the Rex host.")?;
    let mut args = vec![program.to_str().context("Invalid tuicr path")?.to_owned()];
    let title = match review {
        Review::Pull(pr) => {
            let title = format!("Review · {pr}");
            args.extend(["pr".into(), pr, "--no-update-check".into()]);
            title
        }
        Review::Range { branch, revisions } => {
            args.extend([
                "--no-update-check".into(),
                format!("--revisions={revisions}"),
            ]);
            format!("Review · {branch}").chars().take(128).collect()
        }
    };
    let destination = session
        .map(Destination::Window)
        .unwrap_or_else(|| Destination::Space(title.clone()));
    let target = destination.program(&title, cwd, args).await?;
    let (session, block) = address(&target)?;
    let saved = query(root, move |db| {
        let sql = "INSERT INTO review_terminals(slug,session,block) VALUES(?,?,?)
                 ON CONFLICT(slug) DO UPDATE SET session=excluded.session,block=excluded.block";
        db.execute(sql, params![key, session, block])?;
        Ok(())
    })
    .await;
    if saved.is_err() {
        // Only compensate the block this request created, never its siblings.
        rex::call("block.close",json!({"session_id":target["session"],"block_id":target["block"]})).await
            .context("Rex opened a review terminal, but Collie could not save its link. Find that terminal in Command before retrying.")?;
        bail!(
            "Collie could not save the new review terminal. Try again when the Rex host can write to its database."
        );
    }
    Ok(target)
}

async fn branch(root: &Path, data: &Value) -> Result<Value> {
    let anchor = address(data)?;
    let expected = data["root"]
        .as_str()
        .filter(|s| Path::new(s).is_absolute() && s.chars().count() <= 4096 && !s.contains('\0'))
        .context("Choose the checkout you want to compare.")?;
    let moved = "The terminal moved to a different checkout. Open Git again to read its changes.";
    let directory = worktree::directory(root, &anchor).await?.context(moved)?;
    let [cwd, _, _] = git::paths(&directory).await?.context(moved)?;
    ensure!(
        Path::new(expected)
            .canonicalize()
            .is_ok_and(|p| cwd.canonicalize().is_ok_and(|dir| p == dir)),
        "{moved}"
    );
    let base = data["base"]
        .as_str()
        .context("Choose a local or remote-tracking base branch.")?;
    let topic = data["topic"]
        .as_str()
        .context("Choose a local or remote-tracking topic branch.")?;
    let revisions = git::pair(&cwd, base, topic).await?;
    let hash = host::legacy_digest(&json!([anchor.0, cwd, base, topic, revisions]))?;
    let key = format!("branch-review:{hash}");
    if let Some(target) = live(root, &key).await? {
        return Ok(target);
    }
    let branch = topic
        .strip_prefix("refs/heads/")
        .or_else(|| topic.strip_prefix("refs/remotes/"))
        .unwrap_or(topic)
        .into();
    launch(
        root,
        key,
        Review::Range { branch, revisions },
        &cwd,
        Some(anchor.0),
    )
    .await
}

fn pull_key(pr: &str) -> Result<String> {
    let (repo, number) = pr.split_once('#').context("Invalid pull request")?;
    Ok(format!("gh:{repo}/pr/{number}"))
}

async fn saved(root: &Path, path: &str, data: &Value) -> Result<Value> {
    let restore = path.ends_with("-restore");
    let pinned = restore || path.ends_with("-pinned");
    let slug = data["slug"].as_str().unwrap_or_default();
    if !pinned && !slug.starts_with("local:") {
        let pr = registry::saved_pull(slug).await?;
        let key = pull_key(&pr)?;
        if slug != key
            && let Some(target) = live(root, slug).await?
        {
            return Ok(target);
        }
        if let Some(target) = live(root, &key).await? {
            return Ok(target);
        }
        return launch(root, key, Review::Pull(pr), &host::home()?, None).await;
    }
    let expected = if restore {
        ensure!(
            data["expected"].is_object(),
            "A saved Review terminal is required."
        );
        Some(address(&data["expected"])?)
    } else {
        None
    };
    let entry = registry::local(slug, data, pinned, restore).await?;
    let key = format!("{slug}:{}", entry.revisions);
    let previous = live(root, &key).await?;
    if let Some((session, block)) = expected {
        ensure!(
            previous.as_ref() == Some(&json!({"session":session,"block":block})),
            "The saved tuicr terminal has closed or changed."
        );
    }
    let mut target = match previous {
        Some(target) => target,
        None => {
            launch(
                root,
                key,
                Review::Range {
                    branch: entry.branch,
                    revisions: entry.revisions,
                },
                &entry.cwd,
                None,
            )
            .await?
        }
    };
    if let Some(range) = entry.range {
        target["range"] = range
    }
    Ok(target)
}

async fn verify_pull(service: &Service, pr: &str) -> Result<()> {
    // The feed provider owns the full inventory, including rows beyond the
    // visible feed limit. Direct links share the native overview cache.
    let encoded = pr.replace('#', "%23");
    if !service.github.snapshot().0.known(pr) {
        service.overviews.read(&encoded, false).await.context(
            "Choose a pull request from the Review feed or open a valid GitHub PR link.",
        )?;
    }
    Ok(())
}

async fn pull(service: &Service, data: &Value) -> Result<Value> {
    ensure!(
        data.get("slug").is_none(),
        "Choose one pull request or saved review."
    );
    let pr = data["pr"]
        .as_str()
        .filter(|p| !p.contains("://"))
        .and_then(commands::coordinate)
        .context("Enter a pull request as owner/repository#number.")?;
    let repo = pr.split_once('#').context("Missing repository")?.0;
    let root = &service.root;
    let linked = if data["agent"].is_null() {
        tokio::time::timeout(Duration::from_secs(40), verify_pull(service, &pr)).await??;
        None
    } else {
        ensure!(data["agent"].is_object(), "Select the PR's linked agent.");
        Some(address(&data["agent"])?)
    };
    let _lock = service.review_terminals.lock().await;
    if let Some((session, block)) = linked.clone() {
        let key = pr.clone();
        let valid: bool = query(root, move |db| {
            let sql = "SELECT EXISTS(
                SELECT 1 FROM agent_sessions a JOIN review_links l ON l.agent=a.id
                WHERE l.pr=?1 AND a.session=?2 AND a.block=?3 AND a.archived_at IS NULL
                UNION ALL SELECT 1 FROM review_launches WHERE pr=?1 AND session=?2 AND block=?3)";
            Ok(db.query_row(sql, params![key, session, block], |row| row.get(0))?)
        })
        .await?;
        ensure!(
            valid,
            "The selected agent is no longer linked to this pull request."
        );
    }
    let key = pull_key(&pr)?;
    if let Some(target) = live(root, &key).await? {
        return Ok(target);
    }
    let mut selected: Option<PathBuf> = None;
    if let Some(anchor) = linked
        && let Ok(Some(dir)) = worktree::directory(root, &anchor).await
        && checkout::validate(&dir, repo).await.is_ok()
    {
        selected = Some(dir);
    }
    let cwd = match selected {
        Some(dir) => dir,
        None => checkout::find(&service.projects, repo).await?,
    };
    launch(root, key, Review::Pull(pr), &cwd, None).await
}

pub(super) async fn open(service: &Service, path: &str, data: &Value) -> Result<Value> {
    if path == "/v1/review/tuicr" && data.get("pr").is_some() {
        return pull(service, data).await;
    }
    let _lock = service.review_terminals.lock().await;
    if path == "/v1/worktree/tuicr" {
        branch(&service.root, data).await
    } else {
        saved(&service.root, path, data).await
    }
}
