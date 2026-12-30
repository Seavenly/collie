//! Match a saved checkout by identity and assignment, then prefer the old
//! space or a live shell in the same folder. Never reuse a recycled path.
use super::{Agent, wait};
use crate::{
    git::{self, Checkout},
    host, rex,
};
use anyhow::{Context, Result};
use rusqlite::{Connection, OptionalExtension};
use serde_json::json;
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
    time::Duration,
};
use tokio::task::JoinSet;

pub(super) fn select(db: &Connection, agent: &Agent) -> Result<(PathBuf, Option<String>)> {
    let cwd = Path::new(&agent.cwd);
    let matches = |saved: &Option<String>, actual: &Option<String>| {
        saved.as_deref().is_none_or(str::is_empty) || saved == actual
    };
    let same = |saved: &Option<String>, actual: &Option<String>| match (saved, actual) {
        (Some(saved), Some(actual)) if !saved.is_empty() => git::same_files(saved, actual),
        _ => matches(saved, actual),
    };
    if cwd.is_absolute() && cwd.is_dir() {
        if [&agent.root, &agent.main, &agent.identity, &agent.stamp]
            .iter()
            .all(|s| s.as_deref().is_none_or(str::is_empty))
        {
            return Ok((cwd.canonicalize()?, None));
        }
        let checkout = wait(Checkout::inspect(cwd));
        let assigned = db
            .query_row(
                "SELECT agent,branch FROM task_worktree_assignments WHERE stamp=?",
                [&agent.stamp],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?)),
            )
            .optional()?;
        if checkout.root.as_ref().is_some_and(|v| !v.is_empty())
            && matches(&agent.root, &checkout.root)
            && matches(&agent.main, &checkout.main)
            && same(&agent.identity, &checkout.identity)
            && same(&agent.stamp, &checkout.stamp)
            && assigned.is_none_or(|(owner, branch)| owner == agent.id && branch == checkout.branch)
        {
            return Ok((cwd.canonicalize()?, checkout.main));
        }
    }
    if let Some(path) = agent
        .main
        .as_deref()
        .map(Path::new)
        .filter(|p| p.is_absolute() && p.is_dir())
    {
        let checkout = wait(Checkout::inspect(path));
        if checkout.root == agent.main
            && checkout.main == agent.main
            && same(&agent.identity, &checkout.identity)
        {
            return Ok((path.to_owned(), checkout.main));
        }
    }
    Ok((host::home()?.canonicalize()?, None))
}

async fn rank(session: &str, folders: &[PathBuf]) -> Option<usize> {
    let blocks = rex::call("session.list_blocks", json!({"session_id":session}))
        .await
        .ok()?;
    let mut best = None;
    for block in blocks["blocks"].as_array()? {
        if block["creator_name"] != "com.superlogical.terminal" {
            continue;
        }
        let Ok(process) = rex::call(
            "com.superlogical.terminal.process",
            json!({"session_id":session,"block_id":block["block_id"],"args":{}}),
        )
        .await
        else {
            continue;
        };
        if !process["last_exit"].is_null() {
            continue;
        }
        let cwd = ["foreground", "child"]
            .iter()
            .filter_map(|key| process[*key]["cwd"].as_str().map(Path::new))
            .find(|p| p.is_absolute() && p.is_dir())
            .and_then(|p| p.canonicalize().ok());
        if let Some(i) = folders.iter().position(|f| Some(f) == cwd.as_ref()) {
            if i == 0 {
                return Some(0);
            }
            best = Some(i);
        }
    }
    best
}

async fn search(candidates: Vec<String>, folders: Vec<PathBuf>) -> Option<String> {
    let mut tasks = JoinSet::new();
    let mut pending = candidates.iter().cloned().enumerate();
    let mut best = None;
    let deadline = tokio::time::Instant::now() + Duration::from_millis(1500);
    loop {
        while tasks.len() < 6
            && let Some((index, session)) = pending.next()
        {
            let folders = folders.clone();
            tasks.spawn(async move { rank(&session, &folders).await.map(|r| (r, index)) });
        }
        let Ok(Some(result)) = tokio::time::timeout_at(deadline, tasks.join_next()).await else {
            break;
        };
        if let Ok(Some(found)) = result
            && best.is_none_or(|b| found < b)
        {
            best = Some(found);
            if found == (0, 0) {
                break;
            }
        }
    }
    best.map(|(_, index)| candidates[index].clone())
}

pub(super) fn space(
    db: &Connection,
    original: &str,
    fallback: Option<&str>,
    cwd: &Path,
    main: Option<&str>,
) -> Result<Option<String>> {
    let reply = wait(rex::call("session.list", json!({})))?;
    let sessions = reply["sessions"]
        .as_array()
        .context("Missing Rex sessions")?
        .iter()
        .map(|s| rex::target("session", s["session_id"].as_str()))
        .collect::<Result<BTreeSet<_>>>()?;
    if sessions.contains(original) {
        return Ok(Some(original.into()));
    }
    if let Some(default) = fallback.filter(|id| sessions.contains(*id)) {
        return Ok(Some(default.to_owned()));
    }
    let home = host::home()?.canonicalize()?;
    let mut folders = Vec::new();
    for path in std::iter::once(cwd).chain(main.map(Path::new)) {
        if let Ok(path) = path.canonicalize()
            && path != home
            && !folders.contains(&path)
        {
            folders.push(path);
        }
    }
    let Some(first) = folders.first() else {
        return Ok(None);
    };
    let last = folders.last().unwrap();
    let mut statement=db.prepare("SELECT session FROM agent_sessions WHERE cwd IN (?,?) AND archived_at IS NULL ORDER BY rowid DESC")?;
    let recorded = statement
        .query_map([first.to_str(), last.to_str()], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut candidates = Vec::new();
    for id in recorded.into_iter().chain(sessions.iter().rev().cloned()) {
        if sessions.contains(&id) && !candidates.contains(&id) {
            candidates.push(id);
        }
        if candidates.len() == 48 {
            break;
        }
    }
    Ok(wait(search(candidates, folders)))
}

pub(in crate::launch) async fn restore(session: &str, window: &str, position: usize) {
    let Ok(reply) = rex::call("session.view", json!({"session_id":session})).await else {
        return;
    };
    let Some(windows) = reply["windows"].as_array() else {
        return;
    };
    let mut order: Vec<_> = windows
        .iter()
        .filter_map(|w| w["window_id"].as_str())
        .collect();
    let Some(index) = order.iter().position(|w| *w == window) else {
        return;
    };
    if index == position {
        return;
    }
    order.remove(index);
    if let Some(before) = order.get(position) {
        let _ = rex::call(
            "session.move_window",
            json!({"session_id":session,"window_id":window,"before_window_id":before}),
        )
        .await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    fn git(dir: &Path, args: &[&str]) {
        let status = Command::new("git")
            .current_dir(dir)
            .args(args)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .status()
            .unwrap();
        assert!(status.success(), "git {args:?}");
    }

    fn agent(cwd: &Path, checkout: &Checkout) -> Agent {
        let text = |v: &str| v.to_owned();
        Agent {
            id: text("agent"),
            provider: text("claude"),
            thread: text("thread"),
            title: text("title"),
            address: [text("session:a"), text("block:a")],
            archived: None,
            last: 0,
            ticket: None,
            issued: None,
            viewer: false,
            position: None,
            cwd: cwd.to_str().unwrap().into(),
            root: checkout.root.clone(),
            main: checkout.main.clone(),
            identity: checkout.identity.clone(),
            stamp: checkout.stamp.clone(),
        }
    }

    fn db() -> Connection {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch("CREATE TABLE task_worktree_assignments(stamp TEXT PRIMARY KEY, agent TEXT, branch TEXT)")
            .unwrap();
        db
    }

    /// What macOS does across a reboot: every device number moves while the
    /// inode numbers stay.
    fn renumber(saved: &str, by: u64) -> String {
        let fields: Vec<&str> = saved.split(':').collect();
        let device = |i: usize| fields[i].parse::<u64>().unwrap() + by;
        match fields.len() {
            2 => format!("{}:{}", device(0), fields[1]),
            5 => format!(
                "{}:{}:{}:{}:{}",
                device(0),
                fields[1],
                device(2),
                fields[3],
                fields[4]
            ),
            _ => panic!("unknown key {saved}"),
        }
    }

    fn repository() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let main = dir.path().canonicalize().unwrap().join("main");
        std::fs::create_dir(&main).unwrap();
        git(&main, &["init", "-q"]);
        git(
            &main,
            &[
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@example.com",
                "commit",
                "-q",
                "--allow-empty",
                "-m",
                "first",
            ],
        );
        (dir, main)
    }

    /// Selection runs on a blocking thread of the server's runtime.
    fn run(test: impl FnOnce() + Send + 'static) {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let task = runtime.spawn_blocking(test);
        runtime.block_on(task).unwrap();
    }

    #[test]
    fn a_checkout_keeps_its_folder_when_the_disk_is_renumbered() {
        run(|| {
            let (_dir, main) = repository();
            let mut saved = agent(&main, &wait(Checkout::inspect(&main)));
            saved.identity = saved.identity.as_deref().map(|s| renumber(s, 2));
            assert_eq!(select(&db(), &saved).unwrap().0, main);
        });
    }

    #[test]
    fn a_worktree_keeps_its_folder_when_the_disk_is_renumbered() {
        run(|| {
            let (dir, main) = repository();
            let tree = dir.path().canonicalize().unwrap().join("tree");
            git(
                &main,
                &[
                    "worktree",
                    "add",
                    "-q",
                    "-b",
                    "topic",
                    tree.to_str().unwrap(),
                ],
            );
            let checkout = wait(Checkout::inspect(&tree));
            assert!(checkout.stamp.is_some());
            let mut saved = agent(&tree, &checkout);
            saved.identity = saved.identity.as_deref().map(|s| renumber(s, 2));
            saved.stamp = saved.stamp.as_deref().map(|s| renumber(s, 2));
            assert_eq!(select(&db(), &saved).unwrap().0, tree);
        });
    }

    #[test]
    fn a_recreated_repository_at_the_same_path_is_still_refused() {
        run(|| {
            let (_dir, main) = repository();
            let saved = agent(&main, &wait(Checkout::inspect(&main)));
            std::fs::remove_dir_all(&main).unwrap();
            std::fs::create_dir(&main).unwrap();
            git(&main, &["init", "-q"]);
            assert_ne!(select(&db(), &saved).unwrap().0, main);
        });
    }
}
