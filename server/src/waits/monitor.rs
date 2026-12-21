use super::{
    pull::{self, Event, Pull},
    reference,
};
use crate::{attention::Feed, database, review};
use anyhow::Result;
use jiff::{Timestamp, tz::TimeZone};
use rusqlite::{Connection, OpenFlags, OptionalExtension, TransactionBehavior, params};
use serde_json::Value;
use std::{
    collections::{BTreeMap, HashMap},
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use tokio::sync::Notify;

fn complete(
    db: &Connection,
    id: &str,
    (reason, level): Event,
    title: Option<&str>,
    now: i64,
) -> Result<()> {
    if db.execute(
        "UPDATE waits SET result=?,watch_error=NULL WHERE id IN
        (SELECT id FROM active_waits WHERE id=? AND result IS NULL)",
        params![reason, id],
    )? == 0
    {
        return Ok(());
    }
    let (pr, condition, note) = db.query_row(
        "SELECT pr,condition,note FROM waits WHERE id=?",
        [id],
        |r| {
            Ok((
                r.get::<_, Option<String>>(0)?,
                r.get::<_, Option<String>>(1)?,
                r.get::<_, String>(2)?,
            ))
        },
    )?;
    let mut parts = vec![reason.as_str()];
    if let Some(title) = title.filter(|s| !s.is_empty()) {
        parts.push(title);
    }
    if let (Some(key), Some(mode)) = (pr, condition)
        && reference::default_note(&key, &mode).as_deref() != Some(&note)
    {
        parts.push(&note);
    }
    db.execute(
        "INSERT INTO wait_events(id,session,block,agent,pr,title,body,level,at)
        SELECT w.id,w.session,w.block,a.id,w.pr,coalesce(a.title,'Terminal') || ' is ready',?,?,?
        FROM waits w LEFT JOIN agent_sessions a ON a.id=w.agent WHERE w.id=?",
        params![parts.join(" · "), level, now, id],
    )?;
    Ok(())
}

fn trim(db: &Connection) -> Result<()> {
    db.execute(
        "DELETE FROM wait_events WHERE id IN
        (SELECT id FROM wait_events ORDER BY at DESC,rowid DESC LIMIT -1 OFFSET 200)",
        [],
    )?;
    Ok(())
}

fn timers(root: &Path, reader: &database::Reader) -> Result<bool> {
    let now = Timestamp::now().as_second();
    let due=reader.with(root,|db|{
        database::check(db)?;
        Ok(db.prepare_cached("SELECT 1 FROM active_waits WHERE pr IS NULL AND result IS NULL AND until>0 AND until<=?")?.exists([now])?)
    })?;
    if !due {
        return Ok(false);
    }
    let mut db = database::open(root, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    database::check(&tx)?;
    let rows = tx
        .prepare(
            "SELECT id,note,until FROM active_waits WHERE pr IS NULL AND result IS NULL
        AND until>0 AND until<=? ORDER BY until",
        )?
        .query_map([now], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, i64>(2)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for (id, note, until) in rows {
        let clock = Timestamp::from_second(until)?
            .to_zoned(TimeZone::system())
            .strftime("%H:%M")
            .to_string();
        complete(&tx, &id, (format!("{note} · {clock}"), "info"), None, now)?;
    }
    trim(&tx)?;
    tx.commit()?;
    Ok(true)
}

fn observe(db: &Connection, id: &str, pull: Option<&Pull>, now: i64) -> Result<()> {
    let Some((pr, condition, raw, fired, error)) = db
        .query_row(
            "SELECT pr,condition,baseline,result IS NOT NULL,watch_error IS NOT NULL
        FROM active_waits WHERE id=?",
            [id],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, Option<String>>(2)?,
                    r.get::<_, bool>(3)?,
                    r.get::<_, bool>(4)?,
                ))
            },
        )
        .optional()?
    else {
        return Ok(());
    };
    if fired {
        if pull.is_some_and(|p| p.state != "OPEN") {
            db.execute("DELETE FROM waits WHERE id=? AND result IS NOT NULL", [id])?;
        }
        return Ok(());
    }
    let Some(pull) = pull else {
        if !error {
            db.execute("UPDATE waits SET watch_error='GitHub status unavailable. This wait is still active.' WHERE id=?",[id])?;
        }
        return Ok(());
    };
    let baseline = raw
        .as_deref()
        .map(serde_json::from_str::<Value>)
        .transpose()?;
    if let Some(old) = &baseline
        && pull.baseline["fingerprint"][6].as_str() < old["fingerprint"][6].as_str()
    {
        return Ok(());
    }
    if let Some(event) = pull.event(&pr, &condition, baseline.as_ref()) {
        complete(db, id, event, Some(&pull.title), now)?;
        if pull.state == "OPEN" {
            db.execute("UPDATE waits SET baseline=json_set(baseline,'$.fired_open',json('true')) WHERE id=? AND baseline IS NOT NULL",[id])?;
        }
    } else if baseline.is_none() || error {
        db.execute(
            "UPDATE waits SET baseline=coalesce(baseline,?),watch_error=NULL WHERE id=?",
            params![pull.baseline.to_string(), id],
        )?;
    }
    Ok(())
}

fn pending(root: &Path) -> Result<BTreeMap<String, Vec<String>>> {
    let db = database::open(root, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    database::check(&db)?;
    let mut groups = BTreeMap::<String, Vec<String>>::new();
    let mut statement = db.prepare(
        "SELECT id,pr FROM active_waits WHERE pr IS NOT NULL AND
        (result IS NULL OR json_extract(baseline,'$.fired_open'))",
    )?;
    let mut rows = statement.query([])?;
    while let Some(row) = rows.next()? {
        groups.entry(row.get(1)?).or_default().push(row.get(0)?);
    }
    Ok(groups)
}

async fn poll(root: Arc<PathBuf>, feed: &Feed) -> Result<()> {
    let source = root.clone();
    let groups = tokio::task::spawn_blocking(move || pending(&source)).await??;
    if groups.is_empty() {
        return Ok(());
    }
    let config = tokio::task::spawn_blocking(review::config::load).await?;
    let keys = groups.keys().cloned().collect::<Vec<_>>();
    for batch in keys.chunks(8) {
        let pulls = match &config {
            Ok(conf) => pull::fetch(batch, &conf.ignored).await.unwrap_or_default(),
            Err(_) => HashMap::new(),
        };
        let targets = batch
            .iter()
            .map(|key| (key.clone(), groups[key].clone()))
            .collect::<Vec<_>>();
        let root = root.clone();
        let changed = tokio::task::spawn_blocking(move || -> Result<bool> {
            let mut db = database::open(&root, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
            let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            database::check(&tx)?;
            let now = Timestamp::now().as_second();
            for (key, ids) in targets {
                for id in ids {
                    observe(&tx, &id, pulls.get(&key), now)?;
                }
            }
            trim(&tx)?;
            tx.commit()?;
            Ok(db.total_changes() > 0)
        })
        .await??;
        if changed {
            feed.wake();
        }
    }
    Ok(())
}

pub fn start(root: Arc<PathBuf>, feed: Feed, refresh: Arc<Notify>) {
    let timer_root = root.clone();
    let timer_feed = feed.clone();
    tokio::spawn(async move {
        let reader = Arc::new(database::Reader::default());
        loop {
            let path = timer_root.clone();
            let reader = reader.clone();
            match tokio::task::spawn_blocking(move || timers(&path, &reader)).await {
                Ok(Ok(true)) => timer_feed.wake(),
                Ok(Ok(false)) => (),
                _ => eprintln!("Could not update timed waits"),
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    });
    tokio::spawn(async move {
        loop {
            if let Err(e) = poll(root.clone(), &feed).await {
                eprintln!("Could not update pull request waits: {e}");
            }
            tokio::select! {
                _=refresh.notified()=>(),
                _=tokio::time::sleep(Duration::from_secs(30))=>()
            }
        }
    });
}
