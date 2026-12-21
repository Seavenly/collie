//! Today GET can recover a pending Git write and return a one-shot receipt.
//! Observe inputs only. Never open the interactive endpoint as a probe.
use crate::database;
use anyhow::Result;
use jiff::Zoned;
use rusqlite::{Connection, params};
use sha2::{Digest, Sha256};

use super::stamp;
pub fn revision(connection: &mut Connection) -> Result<String> {
    let time = Zoned::now();
    let day = time.date().to_string();
    let now = time.timestamp().as_second();
    let mut hash = Sha256::new();
    hash.update(&day);
    if let Some(root) = crate::notes::settings()?.root {
        hash.update(root.as_os_str().as_encoded_bytes());
        hash.update((now / 60).to_le_bytes());
        for folder in ["briefs", "wiki"] {
            let path = root.join(folder);
            stamp(&mut hash, &path)?;
            if path.is_symlink() {
                continue;
            }
            if folder == "wiki" {
                stamp(&mut hash, &path.join("inbox.md"))?;
            } else {
                for ext in ["md", "json"] {
                    stamp(&mut hash, &path.join(format!("{day}.{ext}")))?;
                }
            }
        }
        let db = connection.transaction()?;
        database::check(&db)?;
        {
            let mut query = db.prepare_cached(
                "SELECT json_array(root, slots, cap) FROM today_days WHERE day=?1
                UNION ALL SELECT json_array(root,item,action,token,at,at BETWEEN ?2-600 AND ?2) FROM today_actions WHERE day=?1 OR snooze>?1
                UNION ALL SELECT json_array(root,oid) FROM today_note_intents
                UNION ALL SELECT json_array(id,ready,error,session,block,ingest) FROM brief_runs WHERE day=?1
                UNION ALL SELECT json_array(id,agent_id) FROM agent_sessions WHERE archived_at IS NULL",
            )?;
            let mut rows = query.query(params![day, now])?;
            while let Some(row) = rows.next()? {
                hash.update(row.get_ref(0)?.as_bytes()?);
            }
        }
        db.commit()?;
    }
    Ok(format!("{:x}", hash.finalize()))
}
