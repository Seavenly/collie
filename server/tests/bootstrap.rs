//! Commands from running terminals must work before the service has started.
mod support;
use anyhow::{Result, ensure};
use rusqlite::Connection;
use std::{
    collections::HashSet,
    fs,
    os::unix::fs::PermissionsExt,
    path::Path,
    process::{Command, Stdio},
};

fn publisher(root: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_collie-server"));
    cmd.env_clear()
        .env("PATH", root.join("empty"))
        .env("HOME", root)
        .env(
            "REX_SESSION",
            "session:00000000-0000-0000-0000-000000000001",
        )
        .env("REX_BLOCK", "block:00000000-0000-0000-0000-000000000002")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    cmd
}

#[test]
fn simultaneous_first_publish_without_python() -> Result<()> {
    let home = support::tempdir()?;
    let root = home.path();
    let mut children = Vec::new();
    let mut pages = HashSet::new();
    for i in 0..12 {
        let page = root.join(format!("file {i}.html"));
        let data = format!("<p>page {i}</p>").repeat(5000);
        fs::write(&page, &data)?;
        pages.insert(data);
        children.push(
            publisher(root)
                .arg("publish-report")
                .arg(page)
                .arg("--url")
                .spawn()?,
        );
    }
    let mut links = HashSet::new();
    for child in children {
        let output = child.wait_with_output()?;
        ensure!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        links.insert(String::from_utf8(output.stdout)?);
    }
    let folder = publisher(root).arg("report-dir").output()?;
    ensure!(folder.status.success());
    let folder = String::from_utf8(folder.stdout)?;
    let folder = Path::new(folder.trim());
    let id = folder.file_name().unwrap().to_str().unwrap();
    assert_eq!(id.len(), 48);
    let host = fs::read_to_string(root.join(".local/state/collie/server/reference-host"))?;
    assert!(collie_protocol::reference::valid_host(&host));
    let url = format!("collie://{host}/report/{id}");
    assert_eq!(links, HashSet::from([format!("{url}\n")]));
    let result = publisher(root).args(["inspect", &url]).output()?;
    ensure!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let report: serde_json::Value = serde_json::from_slice(&result.stdout)?;
    assert_eq!(report["data"]["id"], id);
    assert_eq!(report["reference"], url);
    assert!(pages.contains(&fs::read_to_string(folder.join("index.html"))?));
    let state = root.join(".local/state/collie/server");
    let path = state.join("attention.sqlite3");
    assert_eq!(fs::metadata(&path)?.permissions().mode() & 0o777, 0o600);
    assert_eq!(
        fs::metadata(folder.join("index.html"))?
            .permissions()
            .mode()
            & 0o777,
        0o600
    );
    let db = Connection::open(&path)?;
    assert_eq!(
        db.query_row("PRAGMA integrity_check", [], |r| r.get::<_, String>(0))?,
        "ok"
    );
    assert_eq!(
        db.query_row("SELECT count(*) FROM reports", [], |r| r.get::<_, i64>(0))?,
        1
    );
    assert_eq!(
        db.query_row("SELECT length(epoch) FROM archive_revision", [], |r| r
            .get::<_, i64>(0))?,
        16
    );
    Ok(())
}

#[test]
fn no_bootstrap_over_unknown_data() -> Result<()> {
    for version in [0, 1, 10, 99] {
        let home = support::tempdir()?;
        let path = home.path().join("attention.sqlite3");
        let db = Connection::open(&path)?;
        db.execute_batch(
            "CREATE TABLE inventory (value TEXT); INSERT INTO inventory VALUES('retained');",
        )?;
        db.pragma_update(None, "user_version", version)?;
        let result = publisher(home.path())
            .env("COLLIE_SERVER_STATE", home.path())
            .arg("report-dir")
            .output()?;
        assert!(!result.status.success());
        assert_eq!(
            db.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))?,
            version
        );
        assert_eq!(
            db.query_row("SELECT count(*) FROM sqlite_schema", [], |r| r
                .get::<_, i64>(0))?,
            1
        );
        assert_eq!(
            db.query_row("SELECT value FROM inventory", [], |r| r.get::<_, String>(0))?,
            "retained"
        );
    }
    Ok(())
}

#[test]
fn bootstrap_matches_current_migrations() -> Result<()> {
    let result = Command::new("python3")
        .env("PYTHONDONTWRITEBYTECODE", "1")
        .args(["../scripts/export-server-schema.py", "--check"])
        .status()?;
    ensure!(result.success());
    Ok(())
}

#[test]
fn offline_pins_and_notification_batches_without_python() -> Result<()> {
    let home = support::tempdir()?;
    let root = home.path();
    let cli = |args: &[&str]| -> Result<String> {
        let output = publisher(root).args(args).output()?;
        ensure!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        Ok(String::from_utf8(output.stdout)?.trim().to_owned())
    };
    let id = cli(&[
        "ask",
        "--notify",
        "--key",
        "review",
        "--option",
        "A=Rollback",
        "--option",
        "B=Retry",
        "--recommend",
        "B",
        "--context",
        "  Compare  ",
        "--review",
        "Example/Repo#3",
        "--file",
        "file.txt",
        "--find",
        "sample",
        "Next?",
    ])?;
    assert_eq!(cli(&["ask", "--key", "review", "retry"])?, id);
    let db = Connection::open(root.join(".local/state/collie/server/attention.sqlite3"))?;
    let details: String = db.query_row(
        "SELECT value FROM question_details WHERE question=?",
        [&id],
        |r| r.get(0),
    )?;
    let data: serde_json::Value = serde_json::from_str(&details)?;
    assert_eq!(data["context"], "Compare");
    assert_eq!(data["groups"][0]["options"][1]["recommended"], true);
    assert_eq!(
        db.query_row("SELECT * FROM question_review", [], |r| r
            .get::<_, String>(1))?,
        "example/repo#3"
    );
    assert_eq!(cli(&["answer", "last", "--answer", "  Retry\n now "])?, id);
    assert_eq!(cli(&["answer", &id, "--answer", "Retry now"])?, id);
    assert!(cli(&["answer", &id, "--answer", "Replace"]).is_err());
    assert!(cli(&["ask", "bad", "--recommend", "missing"]).is_err());
    assert!(cli(&["ask", "bad", "--option", "A=first", "--option", "A=second"]).is_err());
    let note = cli(&["decided", "Ship"])?;
    assert_eq!(cli(&["decided", "Ship"])?, note);
    let rows: serde_json::Value = serde_json::from_str(&cli(&["pins", "--all", "--json"])?)?;
    assert_eq!(rows.as_array().unwrap().len(), 2);
    assert!(
        rows.as_array()
            .unwrap()
            .iter()
            .any(|r| r["answer"] == "Retry now")
    );
    // With 198 newer single questions, both cards in the oldest retained
    // batch still fit. The next notification retires the entire batch.
    db.execute_batch(
        "DELETE FROM question_notices;
        INSERT INTO questions (id,session,block,kind,event_key,body,created)
            VALUES ('card1','s','b','reply','reply:codex:thread:1:1','First',1),
                   ('card2','s','b','reply','reply:codex:thread:1:2','Second',1);
        WITH RECURSIVE nums(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM nums WHERE i<198)
        INSERT INTO questions (id,session,block,kind,event_key,body,created)
            SELECT 'q'||i,'s','b','question','key'||i,'Ask',2 FROM nums;
        INSERT INTO question_notices(question) SELECT id FROM questions WHERE session='s';",
    )?;
    cli(&["ask", "--notify", "one"])?;
    let count = || {
        db.query_row(
            "SELECT count(*) FROM question_notices WHERE question LIKE 'card%'",
            [],
            |r| r.get::<_, i64>(0),
        )
    };
    assert_eq!(count()?, 2);
    cli(&["ask", "--notify", "two"])?;
    assert_eq!(count()?, 0);
    Ok(())
}

#[test]
fn task_handoff_tracks_current_terminal_owner_without_python() -> Result<()> {
    let home = support::tempdir()?;
    let update = |args: &[&str]| {
        publisher(home.path())
            .arg("update-task")
            .args(args)
            .output()
    };
    assert!(!update(&["No owner"])?.status.success());
    let db = Connection::open(home.path().join(".local/state/collie/server/attention.sqlite3"))?;
    for (id, archived) in [("previous", None), ("current", None), ("archived", Some(1))] {
        db.execute("INSERT INTO agent_sessions(id,provider,agent_id,session,block,cwd,title,archived_at)
        VALUES(?1,'codex',?1,'session:00000000-0000-0000-0000-000000000001','block:00000000-0000-0000-0000-000000000002','/repo','Task',?2)",rusqlite::params![id,archived])?;
        db.execute("INSERT INTO agent_last_reply VALUES(?,'last',1)", [id])?;
    }
    let out = update(&["  Handoff  ", "--decision", " One ", "--decision", "二"])?;
    assert!(out.status.success() && out.stdout.is_empty());
    for args in [
        &["--clear", "bad"][..],
        &["bad", "--decision", " "],
        &["  "],
        &["bad", "--decision", &"é".repeat(321)],
    ] {
        assert!(!update(args)?.status.success());
    }
    let (owner, summary, decisions): (String, String, String) = db.query_row(
        "SELECT agent,summary,decisions FROM agent_standing",
        [],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    assert_eq!(owner, "current");
    assert_eq!(summary, "Handoff");
    assert_eq!(
        serde_json::from_str::<Vec<String>>(&decisions)?,
        ["One", "二"]
    );
    assert!(update(&["--clear"])?.status.success());
    assert_eq!(
        db.query_row("SELECT count(*) FROM agent_standing", [], |r| r
            .get::<_, i64>(0))?,
        0
    );
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM agent_last_reply WHERE agent<>'current'",
            [],
            |r| r.get::<_, i64>(0)
        )?,
        2
    );
    assert_eq!(
        db.query_row("SELECT count(*) FROM agent_last_reply", [], |r| r
            .get::<_, i64>(0))?,
        2
    );
    Ok(())
}

#[test]
fn command_help_needs_neither_python_nor_host_state() -> Result<()> {
    let home = support::tempdir()?;
    let root = home.path();
    let output = publisher(root).arg("--help").output()?;
    ensure!(output.status.success());
    let usage = String::from_utf8(output.stdout)?;
    for internal in [
        "record-claude",
        "resume-ticket",
        "conversation-ticket",
        "launch-interactive",
    ] {
        assert!(!usage.contains(internal));
    }
    // Claude itself handles "claude --help" and all following arguments.
    assert!(usage.contains("Launch Claude Code"));
    for (command, expected) in [
        ("serve", "8765"),
        ("check-upgrade", "in-memory copy"),
        ("ask", "KEY=TEXT"),
        ("pins", "--all"),
        ("report-patch-link", "<FILE> <LINE> <SIDE> <TEXT>"),
        ("wait-pr", "approval, merge, change"),
        ("claude-hook", "standard input"),
        ("codex-hook", "standard input"),
        ("setup-claude-usage", "Claude Code"),
    ] {
        assert!(
            usage
                .lines()
                .any(|line| line.split_whitespace().next() == Some(command))
        );
        let output = publisher(root).args([command, "--help"]).output()?;
        ensure!(output.status.success(), "{command}: {:?}", output.stderr);
        assert!(
            String::from_utf8(output.stdout)?.contains(expected),
            "{command}"
        );
    }
    let invalid = publisher(root)
        .args(["serve", "--port", "70000"])
        .output()?;
    assert_eq!(invalid.status.code(), Some(2));
    assert!(String::from_utf8(invalid.stderr)?.contains("70000"));
    assert!(fs::read_dir(root)?.next().is_none());
    Ok(())
}

#[test]
fn historical_upgrades_match_legacy_without_python_in_the_client_path() -> Result<()> {
    let home = support::tempdir()?;
    let status = Command::new(support::python())
        .env_clear()
        .env("HOME", home.path())
        .env("PATH", "/usr/bin:/bin")
        .env("PYTHONDONTWRITEBYTECODE", "1")
        .args(["tests/migrations.py", env!("CARGO_BIN_EXE_collie-server")])
        .status()?;
    ensure!(status.success());
    Ok(())
}
