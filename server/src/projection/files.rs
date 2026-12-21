use blake2::{Blake2s, Digest, digest::consts::U12};
use serde_json::Value;
use std::{fs, os::unix::fs::MetadataExt, path::Path};

fn nanos(sec: i64, ns: i64) -> i128 {
    i128::from(sec) * 1_000_000_000 + i128::from(ns)
}

fn modified(item: &mut Value, meta: &fs::Metadata) -> i128 {
    let stamp = nanos(meta.mtime(), meta.mtime_nsec());
    item["modified"] = ((stamp.max(0) / 1_000_000) as u64).into();
    stamp
}

pub fn page(item: &mut Value) -> Option<()> {
    let meta = fs::metadata(item["path"].as_str()?).ok()?;
    modified(item, &meta);
    Some(())
}

pub fn report(root: &Path, item: &mut Value) -> Option<()> {
    let id = item["id"].as_str()?;
    if id.is_empty() || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let dir = root.join("reports").join(id);
    let file = dir.join("index.html").canonicalize().ok()?;
    if !file.starts_with(dir) {
        return None;
    }
    let meta = file.metadata().ok()?;
    if !meta.is_file() {
        return None;
    }
    modified(item, &meta);
    item["revision"] = revision(&meta).into();
    Some(())
}

pub fn revision(meta: &fs::Metadata) -> String {
    let mtime = nanos(meta.mtime(), meta.mtime_nsec());
    let ctime = nanos(meta.ctime(), meta.ctime_nsec());
    let stamp = format!(
        "{}:{}:{}:{mtime}:{ctime}",
        meta.dev(),
        meta.ino(),
        meta.size()
    );
    format!("{:x}", Blake2s::<U12>::digest(stamp))
}
