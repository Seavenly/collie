//! Optional summaries run one at a time. Never hold a write lock across
//! a provider call. A replacement job wins even in the same second.
mod excerpt;
mod writer;
use super::{pins, reply};
use crate::{attention::Feed, database, transcript};
use anyhow::{Context, Result};
use rusqlite::{Connection, OpenFlags, OptionalExtension, TransactionBehavior, params};
use serde_json::Value;
use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

pub(crate) fn inbox_enabled(config: &Value) -> bool {
    config["decision_inbox"] != false
}

pub fn explicit_only() -> bool {
    writer::configuration().is_ok_and(|c| inbox_enabled(&c))
}

pub(super) fn agent_guidance() -> &'static str {
    let Ok(config) = writer::configuration() else {
        return "";
    };
    if inbox_enabled(&config) {
        concat!(include_str!("inbox.txt"), include_str!("handoff.txt"))
    } else if config["agent_handoffs"] == true {
        include_str!("handoff.txt")
    } else {
        ""
    }
}

pub(super) fn codex_enabled() -> bool {
    writer::settings()
        .ok()
        .flatten()
        .is_some_and(|config| config.codex)
}

pub(crate) fn start(root: Arc<PathBuf>, feed: Feed) {
    tokio::spawn(async move {
        let mut warned = false;
        loop {
            let result = tick(root.clone()).await;
            match result {
                Ok(worked) => {
                    warned = false;
                    if worked {
                        feed.wake();
                        continue;
                    }
                }
                _ if !warned => {
                    eprintln!(
                        "Collie Server could not process a turn brief. Check turn-briefs.json and provider availability."
                    );
                    warned = true;
                }
                _ => (),
            }
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
    });
}

struct Job {
    agent: String,
    provider: String,
    conversation: String,
    revision: i64,
    generation: String,
    title: String,
    transcript: PathBuf,
    source_turn: Option<String>,
    source_reply: Option<String>,
}

fn open(root: &Path) -> Result<Connection> {
    let db = database::open(root, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    database::check(&db)?;
    Ok(db)
}

struct Pending {
    job: Job,
    config: writer::Settings,
    reply: String,
    text: String,
}

fn next(root: &Path) -> Result<Option<Pending>> {
    let Some(config) = writer::settings()? else {
        return Ok(None);
    };
    if !config.codex && !config.claude {
        return Ok(None);
    }
    let db = open(root)?;
    let Some(job)=db.query_row("SELECT j.agent,j.provider,j.conversation,j.revision,j.generation,a.title,
        j.transcript,j.source_turn,j.source_reply FROM turn_brief_jobs j JOIN agent_sessions a ON a.id=j.agent
        WHERE a.archived_at IS NULL AND (j.failed IS NULL OR j.failed<=?)
        AND ((j.provider='claude' AND ?) OR (j.provider='codex' AND ?))
        ORDER BY j.requested,j.rowid LIMIT 1",params![jiff::Timestamp::now().as_second()-600,config.claude,config.codex],
        |r| Ok(Job{agent:r.get(0)?,provider:r.get(1)?,conversation:r.get(2)?,revision:r.get(3)?,generation:r.get(4)?,title:r.get(5)?,
        transcript:PathBuf::from(r.get::<_,String>(6)?),source_turn:r.get(7)?,source_reply:r.get(8)?})).optional()? else{return Ok(None)};
    let (reply, text) = match job.input() {
        Ok(Some(input)) => input,
        Ok(None) => {
            job.discard(&db)?;
            return Ok(None);
        }
        Err(e) => {
            job.fail(&db)?;
            return Err(e);
        }
    };
    if db
        .prepare("SELECT 1 FROM turn_briefs WHERE agent=? AND reply=?")?
        .exists([&job.agent, &reply])?
    {
        job.discard(&db)?;
        return Ok(None);
    }
    Ok(Some(Pending {
        job,
        config,
        reply,
        text,
    }))
}

async fn tick(root: Arc<PathBuf>) -> Result<bool> {
    let path = root.clone();
    let Some(Pending {
        job,
        config,
        reply,
        text,
    }) = tokio::task::spawn_blocking(move || next(&path)).await??
    else {
        return Ok(false);
    };
    let result = writer::write(&config, &job.title, &text).await;
    tokio::task::spawn_blocking(move || {
        let mut db = open(&root)?;
        match result {
            Ok(brief) => job.publish(&mut db, &reply, &brief)?,
            Err(error) => {
                if job.fail(&db)? {
                    return Err(error);
                }
            }
        }
        Ok(true)
    })
    .await?
}

impl Job {
    fn input(&self) -> Result<Option<(String, String)>> {
        if self.provider == "codex" {
            return Ok(self
                .source_turn
                .clone()
                .zip(self.source_reply.as_deref())
                .map(|(id, text)| (id, format!("[Agent] {text}"))));
        }
        let path = if self.transcript.is_absolute() && self.transcript.is_file() {
            self.transcript.clone()
        } else if let Some(path) = transcript::locate(&self.conversation) {
            path
        } else {
            return Ok(None);
        };
        let tail = transcript::tail(&path, 4 * 1024 * 1024).context("Unreadable transcript")?;
        Ok(excerpt::recent(&tail))
    }
    fn discard(&self, db: &Connection) -> Result<bool> {
        Ok(db.execute(
            "DELETE FROM turn_brief_jobs WHERE agent=? AND revision=? AND generation=?",
            params![self.agent, self.revision, self.generation],
        )? == 1)
    }
    fn fail(&self, db: &Connection) -> Result<bool> {
        Ok(db.execute(
            "UPDATE turn_brief_jobs SET failed=? WHERE agent=? AND revision=? AND generation=?",
            params![
                jiff::Timestamp::now().as_second(),
                self.agent,
                self.revision,
                self.generation
            ],
        )? == 1)
    }
    fn publish(&self, db: &mut Connection, reply: &str, brief: &Value) -> Result<()> {
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if !self.discard(&tx)? {
            return Ok(());
        }
        let address=tx.query_row("SELECT a.session,a.block FROM agent_sessions a LEFT JOIN agent_activity p ON p.agent=a.id
            WHERE a.id=? AND a.provider=? AND a.agent_id=? AND a.archived_at IS NULL AND coalesce(p.revision,0)=?",
            params![self.agent,self.provider,self.conversation,self.revision],|r| Ok([r.get::<_,String>(0)?,r.get::<_,String>(1)?])).optional()?;
        if let Some(address) = address {
            tx.execute("INSERT INTO turn_briefs(agent,reply,revision,standing,decisions,asks,written,cost)
                VALUES(?,?,?,?,?,?,?,?) ON CONFLICT(agent) DO UPDATE SET reply=excluded.reply,revision=excluded.revision,
                standing=excluded.standing,decisions=excluded.decisions,asks=excluded.asks,written=excluded.written,cost=excluded.cost",
                params![self.agent,reply,self.revision,brief["standing"].as_str(),brief["decisions"].to_string(),brief["asks"].to_string(),jiff::Timestamp::now().as_second(),brief["cost"].as_f64()])?;
            if crate::terminal::active_agent(&tx, &address[0], &address[1])?.as_ref()
                == Some(&self.agent)
            {
                if !explicit_only() {
                    self.enrich(&tx, address, brief)?;
                }
            }
        }
        tx.commit()?;
        Ok(())
    }

    fn enrich(&self, db: &Connection, address: [String; 2], brief: &Value) -> Result<()> {
        let owner = format!("{}:{}", self.provider, self.conversation);
        let prefix = format!("reply:{owner}:{}:", self.revision);
        let pins = pins::current(db, address)?;
        let asks = brief["asks"].as_array().context("Missing asks")?;
        let mut kept = vec![];
        for ask in asks {
            let (body, details) = writer::card(ask);
            let fingerprint = reply::Ask::new(
                ask["question"].as_str().unwrap_or_default(),
                ask["ref"].as_str().unwrap_or_default(),
            )
            .fingerprint();
            let key = format!("{prefix}brief:{fingerprint}");
            let existing:Option<String>=db.query_row("SELECT id FROM questions WHERE agent=?1 AND event_key IN (?2,?3) ORDER BY event_key=?2 DESC LIMIT 1",
                params![self.agent,format!("{prefix}{fingerprint}"),key],|r|r.get(0)).optional()?;
            if let Some(id) = existing {
                db.execute("UPDATE questions SET body=? WHERE id=?", [&body, &id])?;
                db.execute("INSERT INTO question_details(question,value) VALUES(?,?) ON CONFLICT(question) DO UPDATE SET value=excluded.value",params![id,details.to_string()])?;
                kept.push(id);
            } else {
                pins.hook(&owner, &key, &body, "reply", Some(details))?;
            }
        }
        // The reply parser's cards are a quick first pass over the same reply.
        // Once the writer has read the whole turn and found its questions, a
        // parser card it didn't match is a duplicate or a misread heading.
        // With no asks from the writer, the parser's cards stay as they are.
        if !asks.is_empty() {
            db.execute(
                "UPDATE questions SET resolved=?1 WHERE agent=?2 AND kind='reply' AND resolved IS NULL
                AND substr(event_key,1,length(?3))=?3
                AND substr(event_key,length(?3)+1,6)!='brief:'
                AND id NOT IN (SELECT value FROM json_each(?4))",
                params![
                    jiff::Timestamp::now().as_second(),
                    self.agent,
                    prefix,
                    serde_json::to_string(&kept)?
                ],
            )?;
        }
        Ok(())
    }
}
