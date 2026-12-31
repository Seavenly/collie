//! A new Drizzle snapshot repeats its predecessor. Supply every JSON change
//! against that pinned predecessor without inventing GitHub line anchors.
use super::*;

pub(super) fn previous(path: &str) -> Option<String> {
    let (dir, file) = path.rsplit_once('/')?;
    let number = file.strip_suffix("_snapshot.json")?;
    if !dir.ends_with("/meta") || number.len() != 4 || !number.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let prior = number.parse::<u32>().ok()?.checked_sub(1)?;
    Some(format!("{dir}/{prior:04}_snapshot.json"))
}

pub(super) fn compare(previous: &str, old: &[u8], new: &[u8], limit: usize) -> Option<V> {
    let before: V = serde_json::from_slice(old).ok()?;
    let after: V = serde_json::from_slice(new).ok()?;
    if !before["tables"].is_object()
        || !after["tables"].is_object()
        || before["id"].as_str()?.is_empty()
        || before["id"] != after["prevId"]
        || after["id"].as_str()?.is_empty()
        || before["id"] == after["id"]
        || before["dialect"].as_str()? != after["dialect"].as_str()?
    {
        return None;
    }
    let mut changes = vec![];
    let mut remaining = limit;
    diff(
        Some(&before),
        Some(&after),
        &mut vec![],
        &mut changes,
        &mut remaining,
    )?;
    let delta = json!({"previous_path":previous,"changes":changes});
    (delta.to_string().len() <= limit).then_some(delta)
}

// Object keys are literal path components. Arrays retain order, and an
// absent side of an edit is distinct from an explicit JSON null.
fn diff<'a>(
    old: Option<&'a V>,
    new: Option<&'a V>,
    path: &mut Vec<&'a str>,
    changes: &mut Vec<V>,
    remaining: &mut usize,
) -> Option<()> {
    if old == new {
        return Some(());
    }
    if let (Some(V::Object(a)), Some(V::Object(b))) = (old, new) {
        for key in a.keys().chain(b.keys().filter(|k| !a.contains_key(*k))) {
            path.push(key);
            diff(a.get(key), b.get(key), path, changes, remaining)?;
            path.pop();
        }
    } else {
        let mut change = json!({"path":path});
        if let Some(v) = old {
            change["before"] = v.clone();
        }
        if let Some(v) = new {
            change["after"] = v.clone();
        }
        *remaining = remaining.checked_sub(change.to_string().len())?;
        changes.push(change);
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn linked_snapshot_tracks_all_changes_or_falls_back() {
        let path = previous("db/meta/0110_snapshot.json").unwrap();
        assert_eq!(path, "db/meta/0109_snapshot.json");
        let old = br#"{"id":"a","dialect":"pg","tables":{"public.t":{"old":null,"same":1}}}"#;
        let new = br#"{"id":"b","prevId":"a","dialect":"pg","tables":{"public.t":{"new":true,"same":1}},"extra":[1]}"#;
        let delta = compare(&path, old, new, 4096).unwrap();
        let edits = delta["changes"].as_array().unwrap();
        assert_eq!(edits.len(), 5);
        assert!(edits.contains(&json!({"path":["tables","public.t","old"],"before":null})));
        assert!(edits.contains(&json!({"path":["tables","public.t","new"],"after":true})));
        assert!(compare(&path, new, old, 4096).is_none());
        assert!(compare(&path, old, new, 20).is_none());
        assert!(compare(&path, old, b"invalid", 4096).is_none());
    }
}
