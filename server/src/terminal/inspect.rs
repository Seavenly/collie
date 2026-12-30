//! Resolve an exact identifier on this host. Never turn a pasted URL into a network request.
use super::{host, rex, session};
use anyhow::{Context, Result, ensure};
use collie_protocol::reference::{Entity, Reference};
use rusqlite::Connection;
use serde_json::{Value, json};
use std::path::Path;

pub(super) async fn read(root: &Path, db: &mut Connection, url: &str) -> Result<Value> {
    let Reference { host, entity } =
        Reference::parse(url).context("Expected collie://HOST/TYPE/ID")?;
    let local = host::reference_id(root)?;
    ensure!(
        host == local,
        "Run this command on Collie host {host}. This host is {local}."
    );
    let mut related = Vec::new();
    let mut add = |entity: Entity| {
        if let Some(url) = entity.url(host) {
            related.push(url)
        }
    };
    let (kind, data) = match entity {
        Entity::Agent(id) => {
            let mut data = session::inspect(root, db, id)?;
            data["reference"] = json!(url);
            for epic in data["epics"].as_array().into_iter().flatten() {
                if let Some(key) = epic["key"].as_str() {
                    add(Entity::Epic(key));
                }
            }
            for row in crate::projection::rows(
                db,
                "SELECT id FROM active_questions WHERE agent=? AND resolved IS NULL ORDER BY created",
                [id],
            )? {
                if let Some(question) = row["id"].as_str() {
                    add(Entity::Decision(question));
                }
            }
            if let (Some(session), Some(block)) = (
                data["terminal"]["session"]
                    .as_str()
                    .and_then(|s| s.strip_prefix("session:")),
                data["terminal"]["block"]
                    .as_str()
                    .and_then(|s| s.strip_prefix("block:")),
            ) {
                add(Entity::Terminal(session, block));
            }
            if let Some(id) = data["report"]["id"].as_str()
                && let Some(link) = collie_protocol::report_link::ReportLink::new(id, None)
            {
                add(Entity::Report(link));
                data["report"]["url"] = json!(related.last());
            }
            ("agent", data)
        }
        Entity::Terminal(session, block) => {
            let block = format!("block:{block}");
            let session = format!("session:{session}");
            ensure!(
                rex::session_for(&block).await?.as_ref() == Some(&session),
                "Terminal unavailable"
            );
            if let Some(id) = super::active_agent(db, &session, &block)? {
                add(Entity::Agent(&id))
            }
            ("terminal", json!({"session":session,"block":block}))
        }
        Entity::TrailReport(id)
            if let Some(snapshot) = crate::workflows::archived_report(root, id)? =>
        {
            add(Entity::Trail(snapshot["run"].as_str().unwrap(), None));
            ("report", snapshot)
        }
        Entity::TrailReport(id) => {
            let (file, path) =
                crate::workflows::trail_report(root, id).context("Trail report unavailable")?;
            add(Entity::Trail(id, None));
            (
                "report",
                json!({"run":id,"path":path,"bytes":file.metadata()?.len()}),
            )
        }
        Entity::Trail(id, step) => {
            let mut data = crate::workflows::inspect_reference(root, id, step.as_deref(), false)?;
            if let Some(source) = data["run"]["regenerate"].as_str() {
                add(Entity::Trail(source, Some("report".into())));
            }
            if data["hasReport"] == true {
                add(Entity::TrailReport(id));
                data["run"]["report"] = json!(Entity::TrailReport(id).url(&local));
            }
            if let Some(epic) = data["run"]["epic"].as_str() {
                add(Entity::Epic(epic));
            }
            if let Some(key) = step {
                add(Entity::Trail(id, None));
                let node = data["events"]
                    .as_array_mut()
                    .and_then(Vec::pop)
                    .filter(|n| n["key"] == key)
                    .context("Step unavailable")?;
                data = json!({"run":data["run"],"step":node});
                if data["step"]["evidence"] == true {
                    match crate::workflows::inspect_reference(root, id, Some(&key), true) {
                        Ok(value) => data["evidence"] = value,
                        Err(error) => data["evidence_error"] = json!(error.to_string()),
                    }
                }
                ("step", data)
            } else {
                for event in data["events"].as_array().into_iter().flatten() {
                    if let Some(key) = event["key"].as_str() {
                        add(Entity::Trail(id, Some(key.into())))
                    }
                }
                ("trail", data)
            }
        }
        Entity::Inbox(id) => {
            let data = super::decisions::batch::inspect(db, id)?;
            for entry in &data {
                if let Some(question) = entry["id"].as_str() {
                    add(Entity::Decision(question));
                }
            }
            ("inbox", Value::Array(data))
        }
        Entity::Decision(id) => {
            let mut data = crate::projection::rows(
                db,
                "SELECT q.id,q.agent,q.kind,q.body,q.created,q.resolved,d.value AS details
                 FROM questions q LEFT JOIN question_details d ON d.question=q.id WHERE q.id=?",
                [id],
            )?
            .pop()
            .context("Unknown decision")?;
            if let Some(id) = data["agent"].as_str() {
                add(Entity::Agent(id))
            }
            if let Some(text) = data["details"].as_str() {
                data["details"] = serde_json::from_str(text)?;
            }
            ("decision", data)
        }
        Entity::Epic(key) => {
            let data = crate::epics::inspect(db, key)?;
            if let Some(id) = data["trail"].as_str() {
                add(Entity::Trail(id, None))
            }
            ("epic", data)
        }
        Entity::Report(link) => {
            let mut data = crate::projection::rows(
                db,
                "SELECT id,agent FROM active_reports WHERE id=?",
                [link.id],
            )?
            .pop()
            .context("Unknown report")?;
            crate::projection::files::report(root, &mut data).context("Report unavailable")?;
            if let Some(id) = data["agent"].as_str() {
                add(Entity::Agent(id))
            }
            let directory = root.canonicalize()?.join("reports").join(link.id);
            let page = percent_encoding::percent_decode_str(link.page.unwrap_or("index.html"))
                .decode_utf8()?;
            let path = directory.join(page.as_ref()).canonicalize()?;
            ensure!(
                path.starts_with(&directory) && path.is_file(),
                "Report page unavailable"
            );
            data["path"] = json!(path);
            data["section"] = json!(link.section);
            ("report", data)
        }
    };
    Ok(json!({"reference":url,"type":kind,"data":data,"related":related}))
}
