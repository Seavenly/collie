//! Register the terminal owner in the same transaction as its attention.
//! Git discovery runs before taking the SQLite write lock.
use super::Hook;
use crate::{commands, git::Checkout, host};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::Value;
use std::{
    env, fs,
    io::{BufRead, BufReader, Read},
    os::unix::fs::OpenOptionsExt,
    path::Path,
};
use uuid::Uuid;

pub(super) struct Registration {
    cwd: String,
    checkout: Checkout,
    pub(super) viewer: bool,
    pub(super) imported: bool,
}
impl Registration {
    /// The run of the typed or interactive wrapper that started this
    /// provider. Imports can run inside an unrelated wrapper's provider.
    pub(super) fn run(&self) -> Option<String> {
        (!self.imported)
            .then(|| host::setting(crate::launch::resume::RUN))
            .flatten()
    }

    pub async fn prepare(payload: &Value) -> Result<Self> {
        let cwd = match &payload["cwd"] {
            Value::Null => env::current_dir()?.into_os_string().into_string().ok(),
            Value::String(v) if v.is_empty() => {
                env::current_dir()?.into_os_string().into_string().ok()
            }
            value => value.as_str().map(str::to_owned),
        }
        .filter(|s| Path::new(s).is_absolute())
        .context("The agent's working directory must be an absolute path.")?;
        let checkout = Checkout::inspect(Path::new(&cwd)).await;
        Ok(Self {
            cwd,
            checkout,
            viewer: false,
            imported: false,
        })
    }
}

pub(crate) fn require_idle(db: &Connection, agent: &str) -> Result<()> {
    ensure!(
        !db.prepare("SELECT 1 FROM task_cleanups WHERE agent=? AND completed IS NULL")?
            .exists([agent])?,
        "This conversation is finishing cleanup. Check Archive again shortly."
    );
    Ok(())
}

fn archived_child(parent: &str, child: &str) -> Option<bool> {
    let id = Uuid::parse_str(child).ok()?.to_string();
    let home =
        host::variable("CODEX_HOME").or_else(|| host::home().ok().map(|p| p.join(".codex")))?;
    let suffix = format!("-{id}.jsonl");
    let mut found = None;
    for entry in fs::read_dir(home.join("archived_sessions")).ok()? {
        let entry = entry.ok()?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with("rollout-") && name.ends_with(&suffix) {
            if found.is_some() {
                return None;
            }
            found = Some(entry.path());
        }
    }
    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(found?)
        .ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    let mut first = Vec::new();
    BufReader::new(file.take(1024 * 1024))
        .read_until(b'\n', &mut first)
        .ok()?;
    let meta: Value = serde_json::from_slice(&first).ok()?;
    Some(
        meta["type"] == "session_meta"
            && meta["payload"]["id"] == id
            && meta["payload"]["forked_from_id"] == parent,
    )
}

impl Hook<'_> {
    pub(super) fn returning_parent(&self) -> Result<bool> {
        let fork:Option<String>=self.db.query_row("SELECT f.agent_id FROM agent_sessions f JOIN agent_sessions p
            ON f.session=p.session AND f.block=p.block AND f.provider=p.provider
            WHERE f.session=? AND f.block=? AND f.provider='codex' AND f.archived_at IS NULL
            AND p.archived_at IS NOT NULL AND p.agent_id=? AND NOT f.background_viewer AND NOT p.background_viewer",
            params![self.address[0],self.address[1],self.conversation],|r|r.get(0)).optional()?;
        Ok(fork.is_some_and(|child| archived_child(&self.conversation, &child) == Some(true)))
    }

    pub(super) fn register(&mut self, registration: &Registration) -> Result<()> {
        let Registration {
            cwd,
            checkout,
            viewer,
            imported,
        } = registration;
        let name = if self.provider == "codex" {
            "Codex"
        } else {
            "Claude"
        };
        // Imports can run inside an unrelated agent terminal.
        let setting = |key| if *imported { None } else { host::setting(key) };
        let title = self.payload["session_title"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .or_else(|| setting("COLLIE_SERVER_TITLE"))
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| {
                Path::new(cwd)
                    .file_name()
                    .and_then(|s| s.to_str())
                    .map_or_else(|| name.to_owned(), |folder| format!("{name} · {folder}"))
            });
        let title = title.trim().chars().take(128).collect::<String>();
        let stamp = setting("COLLIE_SERVER_LAUNCH").filter(|s| {
            s.len() == 16
                && s.bytes()
                    .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        });
        let review = setting("COLLIE_SERVER_REVIEW")
            .map(|s| {
                commands::coordinate(&s)
                    .filter(|_| !s.starts_with("https://"))
                    .context("Enter a pull request as owner/repository#number.")
            })
            .transpose()?;
        let db = self.db;
        let [session, block] = &self.address;
        let can_adopt = !db
            .prepare("SELECT 1 FROM agent_sessions WHERE session=? AND block=?")?
            .exists([session, block])?;
        let former=db.query_row("SELECT id,session,block,archived_at IS NULL FROM agent_sessions WHERE provider=? AND agent_id=?",
            params![self.provider,self.conversation],|r|Ok((r.get::<_,String>(0)?,[r.get::<_,String>(1)?,r.get::<_,String>(2)?],r.get::<_,bool>(3)?))).optional()?;
        if let Some((id, _, _)) = &former {
            require_idle(db, id)?;
        }
        let outgoing = db
            .prepare(
                "SELECT id FROM agent_sessions WHERE session=? AND block=? AND archived_at IS NULL
            AND (provider!=? OR agent_id!=?)",
            )?
            .query_map(
                params![session, block, self.provider, self.conversation],
                |r| r.get::<_, String>(0),
            )?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for id in &outgoing {
            require_idle(db, id)?;
        }
        let now = jiff::Timestamp::now().as_second();
        let mut retire = vec![];
        for id in &outgoing {
            db.execute("UPDATE agent_sessions SET archived_at=max(?1,last_archived_at+1),
                last_archived_at=max(?1,last_archived_at+1),resume_ticket=NULL,ticket_at=NULL WHERE id=?2",params![now,id])?;
            retire.push((id, &self.address));
        }
        if let Some((id, prior, true)) = &former
            && prior != &self.address
        {
            retire.push((id, prior));
        }
        let agent: String = db.query_row(
            include_str!("register.sql"),
            params![
                Uuid::new_v4().simple().to_string(),
                self.provider,
                self.conversation,
                session,
                block,
                cwd,
                title,
                checkout.main,
                checkout.root,
                checkout.identity,
                checkout.stamp,
                review,
                viewer,
                stamp
            ],
            |r| r.get(0),
        )?;
        checkout.assign(db, &agent)?;
        for (old, address) in &retire {
            super::resolve_approvals(db, old, address, now)?;
        }
        self.relocate(&agent, can_adopt && former.is_none(), now)?;
        let resume = self.payload["source"] == "resume";
        db.execute("UPDATE agent_activity SET phase=CASE WHEN ?1 AND phase='done' THEN 'done' ELSE 'idle' END,
            turn=NULL,revision=revision+1,changed_at=?2 WHERE agent=?3 AND
            (phase NOT IN ('idle',CASE WHEN ?1 THEN 'done' END) OR turn IS NOT NULL)",params![resume,now,agent])?;
        if let Some(pr) = review {
            db.execute(
                "INSERT OR IGNORE INTO review_links(pr,agent) VALUES(?,?)",
                params![pr, agent],
            )?;
            db.execute("UPDATE review_tasks SET agent=? WHERE session=? AND block=? AND provider=? AND pr=? AND agent IS NULL",
                params![agent,session,block,self.provider,pr])?;
        }
        db.execute(
            "DELETE FROM review_launches WHERE session=? AND block=?",
            [session, block],
        )?;
        if resume && self.provider == "claude" {
            let revision = db
                .query_row(
                    "SELECT revision FROM agent_activity WHERE agent=?",
                    [&agent],
                    |r| r.get(0),
                )
                .optional()?
                .unwrap_or(0);
            self.brief(&agent, "", revision, now)?;
        }
        for (_, address) in retire {
            super::remove_markers(self.root, address)?;
        }
        self.agent = Some(agent);
        Ok(())
    }

    fn relocate(&self, agent: &str, adopt: bool, now: i64) -> Result<()> {
        let [session, block] = &self.address;
        super::relocate(self.db, agent, &self.address)?;
        if adopt {
            for table in ["questions", "waits", "reports", "task_notes"] {
                let manual = if table == "questions" {
                    " AND pending_owner IS NULL"
                } else {
                    ""
                };
                self.db.execute(&format!("UPDATE {table} SET agent=? WHERE session=? AND block=? AND agent IS NULL{manual}"),
                    params![agent,session,block])?;
            }
        }
        self.db
            .execute("DELETE FROM agent_archive_hidden WHERE agent=?", [agent])?;
        let owner = format!("{}:{}", self.provider, self.conversation);
        self.db.execute(
            "UPDATE questions SET resolved=? WHERE session=? AND block=?
            AND pending_owner IS NOT NULL AND pending_owner!=? AND resolved IS NULL",
            params![now, session, block, owner],
        )?;
        self.db.execute(
            "UPDATE OR IGNORE questions SET agent=?,pending_owner=NULL WHERE session=? AND block=?
            AND pending_owner=? AND resolved IS NULL",
            params![agent, session, block, owner],
        )?;
        self.db.execute(
            "UPDATE question_notices SET agent=?1 WHERE agent IS NULL AND EXISTS
            (SELECT 1 FROM questions q WHERE q.id=question_notices.question AND q.agent=?1)",
            [agent],
        )?;
        Ok(())
    }
}
