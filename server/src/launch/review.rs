//! The signature, advisory lock and routing table are shared with older
//! releases. A pending review can outlive a server upgrade or rollback.
use super::{Destination, Launch};
use crate::{database::with_connection as query, git, host, rex};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use std::{
    fs::{File, TryLockError},
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

pub(super) struct Review {
    pub key: String,
    pub depth: String,
    pub reuse: bool,
    pub project: PathBuf,
    pub admin: PathBuf,
}

async fn acquire(root: &Path) -> Result<File> {
    let lock = File::options()
        .append(true)
        .create(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(root.join("review-launch.lock"))?;
    ensure!(lock.metadata()?.is_file(), "Invalid review lock.");
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        match lock.try_lock() {
            Ok(()) => return Ok(lock),
            Err(TryLockError::Error(e)) => return Err(e.into()),
            Err(TryLockError::WouldBlock) => {
                ensure!(
                    Instant::now() < deadline,
                    "A review is still opening. Try again shortly."
                );
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        }
    }
}

type Address = (String, String);

// Once an agent owns the block, require the matching live link. Before
// hook trust, the original unclaimed block is the only valid destination.
fn target(db: &Connection, signature: &str) -> Result<Option<Address>> {
    const ROUTE: &str = "
        SELECT a.session, a.block FROM review_tasks t
        JOIN agent_sessions a ON a.id = t.agent
        JOIN review_links l ON l.agent = a.id AND l.pr = t.pr
        WHERE t.signature = ?1 AND a.provider = t.provider AND a.archived_at IS NULL
        UNION ALL
        SELECT t.session, t.block FROM review_tasks t
        WHERE t.signature = ?1 AND t.agent IS NULL AND NOT EXISTS (
            SELECT 1 FROM agent_sessions a WHERE a.session = t.session
            AND a.block = t.block AND a.archived_at IS NULL
        )";
    Ok(db
        .query_row(ROUTE, [signature], |row| Ok((row.get(0)?, row.get(1)?)))
        .optional()?)
}

async fn matches_checkout(root: &Path, address: &Address, admin: &Path) -> Result<bool> {
    let (session, block) = address;
    let list = rex::call("session.list_blocks", json!({"session_id":session})).await?;
    if !list["blocks"]
        .as_array()
        .context("Missing Rex blocks")?
        .iter()
        .any(|b| b["block_id"] == *block)
    {
        return Ok(false);
    }
    let Some(cwd) = super::worktree::directory(root, address).await? else {
        return Ok(false);
    };
    let Some([_, current, _]) = git::paths(&cwd).await? else {
        return Ok(false);
    };
    Ok(current.canonicalize()? == admin)
}

pub(super) async fn open(root: &Path, mut launch: Launch) -> Result<Value> {
    let review = launch.review.as_ref().context("Missing review")?;
    let session = match &launch.destination {
        Destination::Window(s) | Destination::Restore(s, _) => Some(s.clone()),
        Destination::Space(_) => None,
        Destination::Split { .. } => anyhow::bail!("Review cannot use a split."),
    };
    let automatic = session.is_none();
    let project = review
        .project
        .to_str()
        .context("Invalid project path")?
        .to_owned();
    let provider = launch.provider.clone();
    let key = review.key.clone();
    let identity = json!([
        key,
        provider,
        review.depth,
        launch.cwd.canonicalize()?,
        session,
        launch.prompt
    ]);
    let signature = host::legacy_digest(&identity)?;
    let _guard = acquire(root).await?;
    let sig = signature.clone();
    let checkout = project.clone();
    let (previous, spaces) = query(root, move |db| {
        let mut spaces = Vec::<String>::new();
        if automatic {
            let sql = "SELECT session FROM review_tasks WHERE checkout=? AND repo_space=1
                       GROUP BY session ORDER BY max(opened) DESC, session";
            spaces = db
                .prepare(sql)?
                .query_map([checkout], |row| row.get(0))?
                .collect::<rusqlite::Result<_>>()?;
        }
        Ok((target(db, &sig)?, spaces))
    })
    .await?;
    if previous.is_some() || !spaces.is_empty() {
        let reply = rex::call("session.list", json!({})).await?;
        let sessions = reply["sessions"]
            .as_array()
            .context("Missing Rex sessions")?;
        let live = |s: &str| sessions.iter().any(|item| item["session_id"] == s);
        if let Some(address) = previous
            && live(&address.0)
            && session.as_ref().is_none_or(|s| s == &address.0)
            && matches_checkout(root, &address, &review.admin).await?
        {
            let sig = signature.clone();
            if query(root, move |db| target(db, &sig)).await?.as_ref() == Some(&address) {
                return Ok(json!({"session":address.0,"block":address.1,"reused":true}));
            }
        }
        if let Some(space) = spaces.into_iter().find(|s| live(s)) {
            launch.destination = Destination::Window(space);
        }
    }
    let result = launch.start(root).await?;
    query(root, move |db| {
        let opened = i64::try_from(SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos())?;
        let sql = "INSERT OR REPLACE INTO review_tasks (
                signature, pr, provider, checkout, session, block, agent, repo_space, opened
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, (
                SELECT a.id FROM agent_sessions a JOIN review_links l ON l.agent = a.id
                WHERE a.session = ?5 AND a.block = ?6 AND a.provider = ?3
                AND l.pr = ?2 AND a.archived_at IS NULL
            ), ?7, ?8)";
        let session = result["session"].as_str();
        let block = result["block"].as_str();
        db.execute(
            sql,
            params![
                signature, key, provider, project, session, block, automatic, opened
            ],
        )?;
        Ok(result)
    })
    .await
}
