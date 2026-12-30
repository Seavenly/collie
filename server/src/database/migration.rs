//! Upgrade historical HQ state inside the same write transaction as the
//! schema version check. All DDL comes from the embedded reference schema.
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, Transaction};
use std::collections::BTreeSet;

fn columns(db: &Connection, table: &str) -> Result<BTreeSet<String>> {
    Ok(db
        .prepare("SELECT name FROM pragma_table_xinfo(?)")?
        .query_map([table], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?)
}

fn exists(db: &Connection, kind: &str, name: &str) -> Result<bool> {
    Ok(db
        .prepare("SELECT 1 FROM sqlite_schema WHERE type=? AND name=?")?
        .exists([kind, name])?)
}

// Only add columns that have a known upgrade path. A damaged base table
// must fail the transaction instead of silently filling missing user data.
fn extend(tx: &Transaction<'_>, reference: &Connection, table: &str) -> Result<()> {
    let existing = columns(tx, table)?;
    let mut query = reference.prepare(
        "SELECT name,type,\"notnull\",dflt_value FROM pragma_table_info(?) ORDER BY cid",
    )?;
    let mut rows = query.query([table])?;
    while let Some(row) = rows.next()? {
        let name: String = row.get(0)?;
        if existing.contains(&name) {
            continue;
        }
        let allowed = match table {
            "agent_sessions" => matches!(
                name.as_str(),
                "title_user_set"
                    | "main_checkout"
                    | "review_pr"
                    | "background_viewer"
                    | "checkout_root"
                    | "checkout_identity"
                    | "window_position"
                    | "worktree_stamp"
                    | "last_archived_at"
                    | "title_auto"
                    | "title_chosen"
                    | "launch_stamp"
            ),
            "agent_activity" => name == "changed_at",
            "agent_archive_cleaned" => name == "result",
            "brief_events" => name == "publication",
            "brief_runs" => name == "ingest",
            "conversation_opens" => name == "background_job",
            "questions" => matches!(name.as_str(), "pending_owner" | "kind"),
            "turn_brief_jobs" => {
                matches!(name.as_str(), "generation" | "source_turn" | "source_reply")
            }
            "waits" => matches!(
                name.as_str(),
                "pr" | "condition" | "baseline" | "result" | "watch_error" | "calendar" | "link"
            ),
            _ => false,
        };
        ensure!(allowed, "Missing required workspace column {table}.{name}");
        let mut statement = format!(
            "ALTER TABLE {table} ADD COLUMN {name} {}",
            row.get::<_, String>(1)?
        );
        if row.get::<_, bool>(2)? {
            statement.push_str(" NOT NULL");
        }
        if let Some(default) = row.get::<_, Option<String>>(3)? {
            statement.push_str(" DEFAULT ");
            statement.push_str(&default);
        }
        tx.execute(&statement, [])?;
        match (table, name.as_str()) {
            ("agent_sessions", "last_archived_at") => {
                tx.execute_batch(
                    "UPDATE agent_sessions AS a SET last_archived_at = max(
                    coalesce(a.archived_at,0),
                    coalesce((SELECT archived_at FROM agent_archive_cleaned WHERE agent=a.id),0)
                )",
                )?;
            }
            ("turn_brief_jobs", "generation") => {
                tx.execute_batch(
                    "UPDATE turn_brief_jobs SET generation=lower(hex(randomblob(16)))",
                )?;
            }
            _ => {}
        }
    }
    Ok(())
}

fn reference_schema() -> Result<Connection> {
    let reference = Connection::open_in_memory()?;
    reference.execute_batch(include_str!("../schema.sql"))?;
    super::check(&reference)?;
    Ok(reference)
}

// The application version alone cannot identify a complete workspace.
// Compare required objects and column names, allowing historical column
// order and unrelated user tables to differ.
pub(crate) fn verify(db: &Connection) -> Result<()> {
    verify_against(db, &reference_schema()?)
}

fn verify_against(db: &Connection, reference: &Connection) -> Result<()> {
    let mut objects = reference.prepare(
        "SELECT type,name FROM sqlite_schema WHERE sql IS NOT NULL AND name NOT LIKE 'sqlite_%'",
    )?;
    let mut rows = objects.query([])?;
    while let Some(row) = rows.next()? {
        let kind: String = row.get(0)?;
        let name: String = row.get(1)?;
        ensure!(exists(db, &kind, &name)?, "Missing workspace {kind} {name}");
        if kind == "table" || kind == "view" {
            ensure!(
                columns(reference, &name)?.is_subset(&columns(db, &name)?),
                "Incomplete workspace {kind} {name}"
            );
        }
    }
    ensure!(
        db.prepare("SELECT 1 FROM archive_revision WHERE id=1")?
            .exists([])?,
        "Missing archive revision"
    );
    Ok(())
}

pub(super) fn upgrade(tx: &Transaction<'_>, version: i64) -> Result<()> {
    ensure!(
        (0..super::SCHEMA).contains(&version),
        "Unsupported workspace schema {version}"
    );
    ensure!(
        exists(tx, "table", "questions")?
            || exists(tx, "table", "waits")?
            || exists(tx, "table", "agent_sessions")?,
        "Unrecognized workspace database"
    );
    if version >= 2 {
        for name in ["agent_sessions", "questions", "reports", "waits"] {
            ensure!(exists(tx, "table", name)?, "Missing workspace table {name}");
        }
    }
    // Introspect a clean, trusted schema instead of duplicating the DDL
    // or executing SQL obtained from the user's database.
    let reference = reference_schema()?;
    let mut objects = reference.prepare(
        "SELECT type,name,sql FROM sqlite_schema WHERE name NOT LIKE 'sqlite_%' AND sql IS NOT NULL
         ORDER BY CASE type WHEN 'table' THEN 0 WHEN 'index' THEN 1 WHEN 'view' THEN 2 ELSE 3 END, name",
    )?;
    let mut rows = objects.query([])?;
    let mut additions = Vec::new();
    let mut rebuilt = Vec::new();
    let mut remaining = Vec::new();
    while let Some(row) = rows.next()? {
        let kind: String = row.get(0)?;
        let name: String = row.get(1)?;
        let ddl: String = row.get(2)?;
        let present = exists(tx, &kind, &name)?;
        if kind == "table" {
            if present && version < 2 && matches!(name.as_str(), "questions" | "waits" | "reports")
            {
                ensure!(
                    !tx.prepare(
                        "SELECT 1 FROM sqlite_schema
                        WHERE tbl_name=? AND type IN ('trigger','index') AND sql IS NOT NULL"
                    )?
                    .exists([&name])?,
                    "Refusing to discard custom schema objects on {name}"
                );
                tx.execute(&format!("ALTER TABLE {name} RENAME TO {name}_v1"), [])?;
                rebuilt.push(name.clone());
            } else if present {
                extend(tx, &reference, &name)?;
                continue;
            }
            tx.execute_batch(&ddl)?;
            additions.push(name);
        } else if !present
            || (version == 2 && matches!(name.as_str(), "active_questions" | "questions_terminal"))
        {
            if present {
                tx.execute(&format!("DROP {kind} {name}"), [])?;
            }
            remaining.push(ddl);
        }
    }
    for name in rebuilt {
        transfer(tx, &name)?;
    }
    if version == 0 {
        tx.execute_batch(
            "INSERT OR IGNORE INTO review_links(pr, agent)
            SELECT waits.pr, (SELECT id FROM agent_sessions AS a
                WHERE (a.session,a.block)=(waits.session,waits.block) AND archived_at IS NULL
                ORDER BY a.rowid DESC LIMIT 1) FROM waits WHERE pr IS NOT NULL",
        )?;
    }
    if version < 2 {
        tx.execute_batch(
            "UPDATE question_notices SET agent = (
            SELECT a.id FROM questions q JOIN agent_sessions a ON a.id=q.agent
            WHERE q.id=question_notices.question) WHERE agent IS NULL",
        )?;
    }
    if version < 3 {
        recover_owners(tx)?;
    }
    for table in additions {
        match table.as_str() {
            "codex_turns" if version < 4 => tx.execute_batch(
                "INSERT INTO codex_turns(conversation,turn,retired)
                 SELECT a.agent_id,p.turn,p.phase!='working' FROM agent_activity p
                 JOIN agent_sessions a ON a.id=p.agent WHERE a.provider='codex' AND p.turn IS NOT NULL")?,
            "task_cleanup_history" => tx.execute_batch(
                "INSERT INTO task_cleanup_history
                 SELECT agent,agent,archived_at,result,EXISTS (
                   SELECT 1 FROM json_each(result,'$.progress.steps') step
                   WHERE json_type(step.value,'$.holding_folder')='text')
                 FROM agent_archive_cleaned WHERE result IS NOT NULL AND json_valid(result)")?,
            "archive_revision" => tx.execute_batch(
                "INSERT INTO archive_revision VALUES (1,lower(hex(randomblob(8))),0)")?,
            _ => {}
        }
    }
    // Install uniqueness rules and archive triggers only after backfills.
    for ddl in remaining {
        tx.execute_batch(&ddl)?;
    }
    verify_against(tx, &reference)?;
    tx.pragma_update(None, "user_version", super::SCHEMA)?;
    Ok(())
}

fn transfer(tx: &Transaction<'_>, name: &str) -> Result<()> {
    let old = format!("{name}_v1");
    let source = columns(tx, &old)?;
    let mut expected = columns(tx, name)?;
    expected.remove("agent");
    expected.remove("pending_owner");
    ensure!(
        source.is_subset(&expected),
        "Unrecognized legacy {name} columns"
    );
    let mut dest = Vec::new();
    let mut select = Vec::new();
    for field in &expected {
        let expression = if source.contains(field) {
            field.as_str()
        } else {
            match (name, field.as_str()) {
                ("waits", "id") => "lower(hex(randomblob(16)))",
                (
                    "waits",
                    "pr" | "condition" | "baseline" | "result" | "watch_error" | "link"
                    | "calendar",
                )
                | ("questions", "kind") => continue,
                _ => anyhow::bail!("Missing legacy {name}.{field}"),
            }
        };
        dest.push(field.as_str());
        select.push(expression);
    }
    // A reused physical address is not proof of conversation ownership.
    tx.execute_batch(&format!(
        "INSERT INTO {name} ({},agent)
        SELECT {}, (SELECT CASE count(*) WHEN 0 THEN NULL WHEN 1 THEN min(a.id)
            ELSE 'legacy:' || old.session || '/' || old.block END FROM agent_sessions a
            WHERE (a.session,a.block)=(old.session,old.block))
        FROM {old} old; DROP TABLE {old}",
        dest.join(","),
        select.join(",")
    ))?;
    Ok(())
}

fn owner(key: &str) -> Option<String> {
    let mut fields = key.splitn(4, ':');
    let (provider, id) = match fields.next()? {
        "reply" => (fields.next()?, fields.next()?),
        "codex" | "codex-async" | "codex-permission" => ("codex", fields.next()?),
        "claude" | "claude-permission" => ("claude", fields.next()?),
        _ => return None,
    };
    fields.next()?;
    if !matches!(provider, "claude" | "codex") {
        return None;
    }
    // Python UUID accepted braced and unhyphenated historical identifiers.
    let id = id.trim_matches(['{', '}']).replace('-', "");
    let id = uuid::Uuid::parse_str(&id).ok()?;
    Some(format!("{provider}:{id}"))
}

fn recover_owners(tx: &Transaction<'_>) -> Result<()> {
    let mut query = tx.prepare("SELECT q.id,q.event_key,a.provider||':'||a.agent_id
        FROM questions q LEFT JOIN agent_sessions a ON a.id=q.agent
        WHERE q.agent IS NULL OR (a.id IS NOT NULL AND q.kind IN ('approval','reply') AND q.resolved IS NULL)")?;
    let mut rows = query.query([])?;
    let mut updates = Vec::new();
    while let Some(row) = rows.next()? {
        let Some(scope) = owner(&row.get::<_, String>(1)?) else {
            continue;
        };
        let actual = row.get::<_, Option<String>>(2)?;
        if actual.as_ref() != Some(&scope) {
            updates.push((row.get::<_, String>(0)?, scope, actual.is_some()));
        }
    }
    let mut update = tx.prepare(
        "UPDATE questions SET pending_owner=?2,
        resolved=CASE WHEN ?3 THEN unixepoch() ELSE resolved END WHERE id=?1",
    )?;
    for change in updates {
        ensure!(
            update.execute(change).context("Restore hook ownership")? == 1,
            "Missing question"
        );
    }
    Ok(())
}

/// Exercise the real migration against a consistent SQLite snapshot, including
/// committed WAL pages. Never create the source or print records from it.
pub(crate) fn check_upgrade(path: &std::path::Path) -> Result<()> {
    use rusqlite::{
        OpenFlags,
        backup::{Backup, StepResult},
    };
    let mut copy = Connection::open_in_memory()?;
    {
        let source = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        let backup = Backup::new(&source, &mut copy)?;
        ensure!(
            matches!(backup.step(-1)?, StepResult::Done),
            "Database busy. Retry the upgrade check."
        );
    }
    let before = super::version(&copy)?;
    let tables = copy
        .prepare("SELECT name FROM sqlite_schema WHERE type='table' AND name NOT LIKE 'sqlite_%'")?
        .query_map([], |row| row.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let count = |db: &Connection, name: &str| {
        let sql = format!("SELECT count(*) FROM \"{}\"", name.replace('"', "\"\""));
        db.query_row(&sql, [], |row| row.get::<_, i64>(0))
    };
    let counts = tables
        .iter()
        .map(|name| count(&copy, name))
        .collect::<rusqlite::Result<Vec<_>>>()?;
    super::ensure_current(&mut copy)?;
    super::check(&copy)?;
    verify(&copy)?;
    crate::terminal::decisions::batch::initialize(&mut copy)?;
    ensure!(
        copy.query_row("PRAGMA integrity_check", [], |row| row.get::<_, String>(0))? == "ok"
            && !copy.prepare("PRAGMA foreign_key_check")?.exists([])?,
        "Upgraded copy failed integrity checks"
    );
    for (name, previous) in tables.iter().zip(counts) {
        ensure!(count(&copy, name)? >= previous, "Upgraded copy lost rows");
    }
    println!(
        "Checked upgrade from schema {before} to {} on an in-memory copy of {} tables",
        super::SCHEMA,
        tables.len()
    );
    Ok(())
}
