//! Authenticated incremental reads from a verified conversation. Clients can
//! request a position, never a path. Only complete JSONL records advance it.
mod images;
mod parse;
use crate::{Service, database, snapshot};
use anyhow::{Context, Result, ensure};
use axum::{
    Json,
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
};
use collie_protocol::chat::{PENDING_GENERATION, Page};
use sha2::{Digest, Sha256};
use std::{
    fs::{File, OpenOptions},
    io::{Read, Seek, SeekFrom},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::Path,
};
use tokio::sync::Semaphore;

static READS: Semaphore = Semaphore::const_new(3);
const WINDOW: u64 = 4 * 1024 * 1024;
const PAGE_BYTES: usize = 192 * 1024;

#[derive(Default)]
struct Cursor {
    before: Option<u64>,
    after: Option<u64>,
    generation: String,
    scan: Option<Scan>,
    compact: bool,
}

enum Scan {
    Prompts,
    Changes,
    Agents,
    Output(String),
    Text(String),
}

impl Scan {
    fn matches(&self, e: &collie_protocol::chat::Entry) -> bool {
        use collie_protocol::chat::Kind;
        match self {
            Self::Prompts => e.kind == Kind::User,
            Self::Changes => e.kind == Kind::Patch,
            Self::Agents => e.kind == Kind::Agent,
            Self::Output(call) => e.kind == Kind::Result && &e.call == call,
            Self::Text(q) => {
                e.title.to_lowercase().contains(q) || e.text.to_lowercase().contains(q)
            }
        }
    }
}

fn record(file: &mut File, offset: u64) -> Result<serde_json::Value> {
    use std::io::{BufRead, BufReader};
    ensure!(offset < file.metadata()?.len(), "Invalid attachment");
    file.seek(SeekFrom::Start(offset.saturating_sub(1)))?;
    if offset > 0 {
        let mut boundary = [0];
        file.read_exact(&mut boundary)?;
        ensure!(boundary == [b'\n'], "Invalid record");
    }
    let mut line = Vec::new();
    BufReader::new(file.take(WINDOW)).read_until(b'\n', &mut line)?;
    ensure!(line.ends_with(b"\n"), "Incomplete record");
    Ok(serde_json::from_slice(&line)?)
}

enum ChatRead {
    Response(Response),
    Watch(std::os::fd::OwnedFd),
}

// Watch the verified open inode, never a client-provided path. Arming before
// the second size check closes the append race. No database handle, worker
// thread or page-read permit is held while waiting for the provider.
#[cfg(target_os = "linux")]
fn watch(file: &File) -> Option<std::os::fd::OwnedFd> {
    use rustix::fs::inotify::{self, CreateFlags, WatchFlags};
    use std::os::fd::AsRawFd;
    let fd = inotify::init(CreateFlags::CLOEXEC | CreateFlags::NONBLOCK).ok()?;
    inotify::add_watch(&fd, format!("/proc/self/fd/{}", file.as_raw_fd()),
        WatchFlags::MODIFY | WatchFlags::MOVE_SELF | WatchFlags::DELETE_SELF | WatchFlags::ATTRIB).ok()?;
    Some(fd)
}

#[cfg(not(target_os = "linux"))]
fn watch(_: &File) -> Option<std::os::fd::OwnedFd> { None }

pub(super) struct Verified {
    file: File,
    id: String,
    pub(super) codex: bool,
    pub(super) cwd: String,
}

pub(super) fn verified(
    db: &rusqlite::Connection,
    agent: &str,
    live: bool,
) -> Result<Verified> {
    source(db, agent, live, false)?.context("No transcript")
}

fn source(
    db: &rusqlite::Connection,
    agent: &str,
    live: bool,
    allow_pending: bool,
) -> Result<Option<Verified>> {
    // The first UserPromptSubmit hook can precede the first transcript write.
    let (provider, id, cwd, fresh): (String, String, String, bool) = db.query_row(
        "SELECT provider,agent_id,cwd,archived_at IS NULL AND provider='claude'
             AND NOT EXISTS (SELECT 1 FROM agent_activity WHERE agent=?1
                             AND (revision != 1 OR phase != 'working'))
         FROM agent_sessions
         WHERE id=?1 AND (?2=0 OR archived_at IS NULL) AND background_viewer=0 AND provider IN ('claude','codex')",
        (agent, live),
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
    )?;
    let pending = allow_pending && fresh;
    let Some(source) = super::lookup::discover_source(&id, Some(&provider), None, pending)? else {
        ensure!(pending, "No transcript");
        return Ok(None);
    };
    ensure!(
        source.files.len() == 1 && source.cwd == Path::new(&cwd),
        "Unverified source"
    );
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(&source.files[0])?;
    ensure!(file.metadata()?.is_file(), "Invalid source");
    let codex = provider == "codex";
    let original = super::lookup::opened_directory(file.try_clone()?, &id, codex, false)?;
    ensure!(original.as_ref() == Some(&source.cwd), "Source changed");
    Ok(Some(Verified { file, id, codex, cwd }))
}

pub(crate) async fn get(
    service: &Service,
    headers: &HeaderMap,
    agent: &str,
    query: &str,
) -> Result<Response, StatusCode> {
    if !snapshot::authorized(headers, &service.authorization) {
        return Err(StatusCode::NOT_FOUND);
    }
    static WATCHES: Semaphore = Semaphore::const_new(32);
    let permit = headers.get("collie-chat-wait").filter(|v| *v == "1")
        .and_then(|_| WATCHES.try_acquire().ok());
    let mut waited = false;
    let mut armed = permit.is_some();
    loop {
        match read(service, headers, agent, query, armed).await? {
            ChatRead::Response(mut response) => {
                if cfg!(target_os = "linux") && !waited && permit.is_none() {
                    response.headers_mut().insert("collie-chat-watch", header::HeaderValue::from_static("1"));
                }
                if waited {
                    response.headers_mut().insert("collie-chat-wait", header::HeaderValue::from_static("1"));
                }
                response.headers_mut().insert(header::CACHE_CONTROL, header::HeaderValue::from_static("no-store"));
                return Ok(response);
            }
            ChatRead::Watch(fd) => {
                armed = false;
                use std::time::Duration;
                // SAFETY: The owned inotify descriptor moves into AsyncFd and
                // cannot be replaced or closed until the registration drops.
                if let Ok(watcher) = unsafe { tokio::io::unix::AsyncFd::register(fd) } {
                    match tokio::time::timeout(Duration::from_secs(20), watcher.readable()).await {
                        Ok(Ok(_)) => tokio::time::sleep(Duration::from_millis(250)).await,
                        Err(_) => (),
                        Ok(Err(_)) => return Err(StatusCode::SERVICE_UNAVAILABLE),
                    }
                    waited = true;
                }
            }
        }
    }
}

async fn read(service: &Service, headers: &HeaderMap, agent: &str, query: &str, wait: bool)
    -> Result<ChatRead, StatusCode>
{
    let mut cursor = Cursor {
        compact: headers.get("collie-chat-compact").is_some_and(|v| v == "1"),
        ..Default::default()
    };
    let mut image: Option<u64> = None;
    let mut part: usize = 0;
    let mut thumbnail = false;
    let mut detail: Option<u64> = None;
    for (k, v) in url::form_urlencoded::parse(query.as_bytes()) {
        match k.as_ref() {
            "index" => {
                cursor.scan = Some(match v.as_ref() {
                    "prompts" => Scan::Prompts,
                    "changes" => Scan::Changes,
                    "agents" => Scan::Agents,
                    "find" | "output" => {
                        let value = headers
                            .get("collie-chat-find")
                            .filter(|v| v.len() <= 3072)
                            .ok_or(StatusCode::BAD_REQUEST)?;
                        let query = percent_encoding::percent_decode(value.as_bytes())
                            .decode_utf8()
                            .map_err(|_| StatusCode::BAD_REQUEST)?
                            .into_owned();
                        if query.is_empty() || query.len() > 1024 {
                            return Err(StatusCode::BAD_REQUEST);
                        }
                        if v == "output" {
                            Scan::Output(query)
                        } else {
                            let text = query.trim().to_lowercase();
                            if text.is_empty() {
                                return Err(StatusCode::BAD_REQUEST);
                            }
                            Scan::Text(text)
                        }
                    }
                    _ => return Err(StatusCode::BAD_REQUEST),
                })
            }
            "thumbnail" if v == "1" => thumbnail = true,
            "detail" => detail = Some(v.parse().map_err(|_| StatusCode::BAD_REQUEST)?),
            "image" => image = Some(v.parse().map_err(|_| StatusCode::BAD_REQUEST)?),
            "part" => part = v.parse().map_err(|_| StatusCode::BAD_REQUEST)?,
            "before" => cursor.before = Some(v.parse().map_err(|_| StatusCode::BAD_REQUEST)?),
            "after" => cursor.after = Some(v.parse().map_err(|_| StatusCode::BAD_REQUEST)?),
            "generation" => cursor.generation = v.into_owned(),
            _ => return Err(StatusCode::BAD_REQUEST),
        }
    }
    if (thumbnail && image.is_none())
        || (detail.is_some() && image.is_some())
        || ((detail.is_some() || image.is_some())
            && (cursor.scan.is_some() || cursor.before.is_some() || cursor.after.is_some()))
        || (cursor.before.is_some() && cursor.after.is_some())
        || (cursor.scan.is_some() && (cursor.after.is_some() || image.is_some()))
    {
        return Err(StatusCode::BAD_REQUEST);
    }
    let allow_pending = query.is_empty()
        || (cursor.generation == PENDING_GENERATION && cursor.after == Some(0)
            && cursor.scan.is_none() && image.is_none() && detail.is_none());
    let permit = READS
        .try_acquire()
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    let agent = agent.to_owned();
    let root = service.root.clone();
    database::with_connection(&service.root, move |db| {
        let _permit = permit;
        let Some(Verified { mut file, id, codex, .. }) = source(db, &agent, false, allow_pending)? else {
            return Ok(ChatRead::Response(Json(Page {
                generation: PENDING_GENERATION.into(),
                start: 0,
                end: 0,
                source_end: 0,
                newer: false,
                entries: Vec::new(),
                usage: Default::default(),
            }).into_response()));
        };
        let meta = file.metadata()?;
        let version = Sha256::digest(format!("{id}:{}:{}", meta.dev(), meta.ino()));
        let generation = format!("{version:x}")[..24].to_string();
        if let Some(offset) = detail {
            ensure!(generation == cursor.generation, "Conversation changed");
            let r = record(&mut file, offset)?;
            let text = parse::project(&r, codex, &id, offset, Some(part))
                .into_iter()
                .nth(part)
                .context("Missing detail")?;
            use collie_protocol::chat::Kind;
            ensure!(
                matches!(
                    text.kind,
                    Kind::Tool | Kind::Patch | Kind::Result | Kind::Agent | Kind::Plan
                ),
                "Expected tool activity"
            );
            return Ok(ChatRead::Response(text.text.into_response()));
        }
        if let Some(offset) = image {
            ensure!(generation == cursor.generation, "Attachment changed");
            let bytes = images::read(
                &mut file,
                &id,
                codex,
                offset,
                part,
                thumbnail.then_some(root.as_path()),
            )?;
            return Ok(ChatRead::Response(if thumbnail {
                images::thumbnail(&bytes)?
            } else {
                bytes
            }
            .into_response()));
        }
        if wait && cursor.scan.is_none() && generation == cursor.generation
            && cursor.after == Some(meta.len()) && let Some(fd) = watch(&file)
            && file.metadata()?.len() == meta.len()
        {
            return Ok(ChatRead::Watch(fd));
        }
        Ok(ChatRead::Response(Json(page(&mut file, &id, codex, generation, cursor)?).into_response()))
    })
    .await
    .map_err(|_| StatusCode::NOT_FOUND)
}

fn page(
    file: &mut File,
    id: &str,
    codex: bool,
    generation: String,
    mut cursor: Cursor,
) -> Result<Page> {
    let size = file.metadata()?.len();
    if generation != cursor.generation || cursor.before.or(cursor.after).is_some_and(|p| p > size) {
        cursor.before = None;
        cursor.after = None;
    }
    let forward = cursor.after.is_some();
    let high = cursor.before.unwrap_or(size);
    let low = cursor.after.unwrap_or_else(|| high.saturating_sub(WINDOW));
    let high = high.min(low.saturating_add(WINDOW));
    let start = low.saturating_sub(1);
    file.seek(SeekFrom::Start(start))?;
    let mut buf = Vec::new();
    file.take(high - start).read_to_end(&mut buf)?;
    let mut pos = if low == 0 {
        0
    } else {
        buf.iter()
            .position(|&b| b == b'\n')
            .map_or(buf.len(), |i| i + 1)
    };
    let mut ranges = Vec::new();
    for line in buf[pos..].split_inclusive(|&b| b == b'\n') {
        if !line.ends_with(b"\n") {
            break;
        }
        ranges.push(pos..pos + line.len());
        pos += line.len();
    }
    let mut result = Page {
        generation,
        start: start + pos as u64,
        end: start + pos as u64,
        newer: false,
        source_end: size,
        entries: Vec::new(),
        usage: Default::default(),
    };
    if forward {
        ranges.reverse();
        result.start = low;
        result.end = low;
    }
    let mut used = 0;
    for range in ranges.into_iter().rev() {
        let offset = start + range.start as u64;
        if forward {
            result.end = start + range.end as u64;
        } else {
            result.start = offset;
        }
        let Ok(record) = serde_json::from_slice(&buf[range]) else {
            continue;
        };
        parse::usage(&record, codex, id, &mut result.usage, forward);
        let mut entries = parse::parse(&record, codex, id, offset);
        if let Some(scan) = &cursor.scan {
            entries.retain(|e| scan.matches(e));
            for e in &mut entries {
                if !matches!(scan, Scan::Changes | Scan::Agents | Scan::Output(_)) {
                    // Return a short excerpt even when the hit is deep in a long answer.
                    let at = match scan {
                        Scan::Text(q) => {
                            e.text.to_lowercase().find(q).unwrap_or(0).min(e.text.len())
                        }
                        _ => 0,
                    };
                    let start = e.text.floor_char_boundary(at.saturating_sub(64));
                    let end = e.text.floor_char_boundary((start + 380).min(e.text.len()));
                    e.text = format!(
                        "{}{}{}",
                        if start > 0 { "…" } else { "" },
                        &e.text[start..end],
                        if end < e.text.len() { "…" } else { "" }
                    );
                }
            }
        }
        if cursor.compact && cursor.scan.is_none() {
            for e in &mut entries {
                if e.kind == collie_protocol::chat::Kind::Result && !e.failed && e.text.len() > 768 {
                    e.preview = !e.text.ends_with("\n… [truncated]");
                    e.text.truncate(e.text.floor_char_boundary(512));
                    e.text.push_str("\n… [truncated]");
                }
            }
        }
        if !forward {
            entries.reverse()
        }
        for e in entries {
            used += e.text.len() + e.title.len() + e.call.len() + 128;
            result.entries.push(e);
        }
        if used >= PAGE_BYTES || result.entries.len() >= 100 {
            break;
        }
    }
    if !forward {
        result.entries.reverse();
    }
    // Cross an oversized line without interpreting the fragment as a record.
    if result.start == result.end && high > low {
        if forward && high < size {
            result.end = high
        }
        if !forward && low > 0 {
            result.start = low
        }
    }
    // An earlier cursor can lie inside an oversized record. Preserve its
    // boundary even if the last complete line ended well before it.
    if cursor.before.is_some() {
        result.end = high;
    }
    result.newer =
        forward && (high < size || (result.end < start + pos as u64 && buf.contains(&b'\n')));
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use collie_protocol::chat::Kind;
    use serde_json::json;
    use std::io::Write;

    fn next(after: u64) -> Cursor {
        Cursor {
            after: Some(after),
            generation: "fixture".into(),
            ..Default::default()
        }
    }

    #[test]
    fn oversized_records_do_not_strand_the_reader() -> Result<()> {
        let mut file = tempfile::tempfile()?;
        let message = json!({"type":"response_item","payload":{"type":"message","role":"assistant","content":"visible"}});
        writeln!(file, "{message}")?;
        let first = file.stream_position()?;
        file.write_all(&vec![b'x'; WINDOW as usize + 64])?;
        let advance = page(&mut file, "a", true, "fixture".into(), next(first))?;
        assert!(advance.newer && advance.end > first);
        let wait = page(&mut file, "a", true, "fixture".into(), next(advance.end))?;
        assert!(!wait.newer);
        file.seek(SeekFrom::End(0))?;
        writeln!(file, "\n{message}")?;
        let tail = page(&mut file, "a", true, "fixture".into(), next(wait.end))?;
        assert_eq!(tail.entries.len(), 1);
        let mut before = tail.entries[0].offset;
        for _ in 0..2 {
            let prior = page(
                &mut file,
                "a",
                true,
                "fixture".into(),
                Cursor {
                    before: Some(before),
                    generation: "fixture".into(),
                    ..Default::default()
                },
            )?;
            assert_eq!(prior.end, before);
            assert!(prior.start < before);
            before = prior.start;
            if before == 0 {
                assert_eq!(prior.entries.len(), 1);
            }
        }
        assert_eq!(before, 0);
        Ok(())
    }

    #[test]
    fn nested_operations_keep_provider_order_and_do_not_expose_wrapper_internals() -> Result<()> {
        let record = json!({"type":"event_msg","payload":{"type":"item_completed","thread_id":"one",
        "item":{"type":"CommandExecution","source":"unified_exec_startup","id":"exec-123",
            "status":"completed","exit_code":0,"aggregated_output":"secret",
            "parsed_cmd":[
                {"type":"read","path":"src/main.rs","cmd":"secret"},
                {"type":"unknown","cmd":"cat secret"},
                {"type":"search","query":"upload","path":"src"},
                {"type":"list_files","path":"tests"},
                {"type":"search","query":"recovery"},
                {"type":"read","cmd":"secret"},
                {"type":"edit","path":"secret"}
            ]}}});
        let mut file = tempfile::tempfile()?;
        writeln!(file, "{record}")?;
        let generation = "fixture".to_owned();
        let back = page(
            &mut file,
            "one",
            true,
            generation.clone(),
            Cursor::default(),
        )?;
        let forward = page(&mut file, "one", true, generation, next(0))?;
        assert_eq!(back.entries, forward.entries);
        let entries = &back.entries;
        assert_eq!(
            entries
                .iter()
                .map(|e| (e.title.as_str(), e.text.as_str()))
                .collect::<Vec<_>>(),
            [
                ("Read", "src/main.rs"),
                ("Search", "upload\nsrc"),
                ("List", "tests"),
                ("Search", "recovery")
            ]
        );
        assert!(entries.iter().enumerate().all(|(i, e)| e.recorded
            && e.call.is_empty()
            && e.index as usize == i
            && e.offset == 0
            && e.kind == Kind::Tool));
        assert!(!serde_json::to_string(&back)?.contains("secret"));
        assert!(parse::parse(&record, true, "other", 0).is_empty());
        assert!(parse::parse(&record, false, "one", 0).is_empty());
        for (key, value) in [
            ("status", json!("failed")),
            ("exit_code", json!(1)),
            ("id", json!("call_direct")),
            ("source", json!("agent")),
            ("type", json!("Reasoning")),
        ] {
            let mut other = record.clone();
            other["payload"]["item"][key] = value;
            assert!(parse::parse(&other, true, "one", 0).is_empty());
        }
        Ok(())
    }

    #[test]
    fn codex_never_exposes_internal_records_or_duplicates_events() -> Result<()> {
        let mut file = tempfile::tempfile()?;
        for payload in [
            json!({"type":"message","role":"developer","content":"secret"}),
            json!({"type":"reasoning","content":"secret"}),
            json!({"type":"message","role":"user","content":[{"type":"input_text","text":"do this"},{"type":"input_image","image_url":"secret"}]}),
            json!({"type":"function_call","name":"exec_command","arguments":"{\"cmd\":\"ls\"}","call_id":"a"}),
            json!({"type":"function_call_output","output":"Process exited with code 1\nerror","call_id":"a"}),
            json!({"type":"message","role":"assistant","content":[{"type":"output_text","text":"done"}]}),
        ] {
            writeln!(
                file,
                "{}",
                json!({"type":"response_item","payload":payload})
            )?;
        }
        writeln!(
            file,
            "{}",
            json!({"type":"event_msg","payload":{"type":"agent_message","message":"done"}})
        )?;
        let result = page(&mut file, "a", true, "fixture".into(), Cursor::default())?;
        assert_eq!(
            result.entries.iter().map(|e| e.kind).collect::<Vec<_>>(),
            [Kind::User, Kind::Tool, Kind::Result, Kind::Assistant]
        );
        assert_eq!(result.entries[1].text, "ls");
        assert!(result.entries[2].failed);
        assert!(!serde_json::to_string(&result)?.contains("secret"));
        let line = serde_json::to_vec(
            &json!({"type":"response_item","payload":{"type":"message","role":"assistant","content":"after"}}),
        )?;
        file.seek(SeekFrom::End(0))?;
        file.write_all(&line)?;
        let partial = page(&mut file, "a", true, "fixture".into(), next(result.end))?;
        assert!(partial.entries.is_empty());
        assert_eq!(partial.end, result.end);
        writeln!(file)?;
        let complete = page(&mut file, "a", true, "fixture".into(), next(partial.end))?;
        assert_eq!(complete.entries[0].text, "after");
        assert!(
            page(&mut file, "a", true, "fixture".into(), next(complete.end))?
                .entries
                .is_empty()
        );
        Ok(())
    }

    #[test]
    fn claude_history_is_disjoint_and_scoped() -> Result<()> {
        let mut file = tempfile::tempfile()?;
        for i in 0..120 {
            writeln!(
                file,
                "{}",
                json!({"sessionId":"abc","type":"user","message":{"content":format!("question {i}")}})
            )?;
        }
        for record in [
            json!({"sessionId":"other","type":"user","message":{"content":"secret"}}),
            json!({"sessionId":"abc","isSidechain":true,"type":"user","message":{"content":"secret"}}),
            json!({"sessionId":"abc","type":"assistant","message":{"content":[{"type":"thinking","thinking":"secret"},{"type":"text","text":"hello"},{"type":"tool_use","id":"edit","name":"Edit","input":{"file_path":"x","old_string":"a","new_string":"b"}}]}}),
            json!({"sessionId":"abc","type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"edit","content":"ok"}]}}),
        ] {
            writeln!(file, "{record}")?;
        }
        let last = page(&mut file, "abc", false, "fixture".into(), Cursor::default())?;
        assert!(!serde_json::to_string(&last)?.contains("secret"));
        assert_eq!(last.entries.last().unwrap().call, "edit");
        assert_eq!(last.entries[last.entries.len() - 2].text, "x\n-a\n+b");
        let first = page(
            &mut file,
            "abc",
            false,
            "fixture".into(),
            Cursor {
                before: Some(last.start),
                generation: "fixture".into(),
                ..Default::default()
            },
        )?;
        assert_eq!(first.start, 0);
        assert_eq!(first.end, last.start);
        assert_eq!(first.entries.len() + last.entries.len(), 123);
        assert_eq!(first.entries[0].text, "question 0");
        Ok(())
    }

    #[test]
    fn a_message_sent_mid_turn_shows_as_the_user_s() -> Result<()> {
        let mut file = tempfile::tempfile()?;
        let queued = |mode: &str, origin: &str, prompt: serde_json::Value| {
            json!({"sessionId":"abc","type":"attachment","timestamp":"2026-12-30T16:18:49Z",
                "attachment":{"type":"queued_command","commandMode":mode,"origin":{"kind":origin},"prompt":prompt}})
        };
        for record in [
            json!({"sessionId":"abc","type":"user","message":{"content":"first"}}),
            queued("prompt", "human", "sent while working".into()),
            queued("prompt", "human", json!([{"type":"text","text":"with a picture"},{"type":"image"}])),
            queued("prompt", "human", "<pasted_content id=\"a1\">\npasted capture\n</pasted_content id=\"a1\">\nlook".into()),
            queued("task-notification", "task-notification", "secret".into()),
            queued("prompt", "peer", "secret".into()),
            json!({"sessionId":"other","type":"attachment","attachment":{"type":"queued_command",
                "commandMode":"prompt","origin":{"kind":"human"},"prompt":"secret"}}),
        ] {
            writeln!(file, "{record}")?;
        }
        let page = page(&mut file, "abc", false, "fixture".into(), Cursor::default())?;
        assert!(!serde_json::to_string(&page)?.contains("secret"));
        let users: Vec<_> = page
            .entries
            .iter()
            .filter(|e| e.kind == Kind::User)
            .map(|e| e.text.as_str())
            .collect();
        assert_eq!(
            users,
            [
                "first",
                "sent while working",
                "with a picture",
                "pasted capture\nlook"
            ]
        );
        assert_eq!(page.entries[1].time, "2026-12-30T16:18:49Z");
        Ok(())
    }

    #[test]
    fn pasted_text_shows_without_its_wrapper() -> Result<()> {
        let mut file = tempfile::tempfile()?;
        for text in [
            "Sure. \n\n<pasted_content id=\"aae0\">\nfirst paste\n</pasted_content id=\"aae0\">\n\n Then <pasted_content id=\"b1\">\nsecond\nline\n</pasted_content id=\"b1\">\n",
            "Unclosed <pasted_content id=\"c2\">\nstays as typed\n</pasted_content id=\"other\">",
        ] {
            writeln!(
                file,
                "{}",
                json!({"sessionId":"abc","type":"user","message":{"content":[{"type":"text","text":text}]}})
            )?;
        }
        let page = page(&mut file, "abc", false, "fixture".into(), Cursor::default())?;
        let texts: Vec<_> = page.entries.iter().map(|e| e.text.as_str()).collect();
        assert_eq!(
            texts,
            [
                "Sure. \n\nfirst paste\n\n Then second\nline",
                "Unclosed <pasted_content id=\"c2\">\nstays as typed\n</pasted_content id=\"other\">",
            ]
        );
        Ok(())
    }

    #[test]
    fn slash_commands_show_as_typed() -> Result<()> {
        let mut file = tempfile::tempfile()?;
        for (text, meta) in [
            (
                "<command-message>i-have-adhd</command-message>\n<command-name>/i-have-adhd</command-name>\n<command-args>give me an overview\nof where we stand</command-args>",
                false,
            ),
            ("Base directory for this skill: /skills/i-have-adhd", true),
            (
                "<command-name>/clear</command-name>\n<command-message>clear</command-message>\n<command-args></command-args>",
                false,
            ),
            ("Why does <command-name>/x</command-name> show?", false),
        ] {
            writeln!(
                file,
                "{}",
                json!({"sessionId":"abc","type":"user","isMeta":meta,"message":{"content":text}})
            )?;
        }
        let page = page(&mut file, "abc", false, "fixture".into(), Cursor::default())?;
        let texts: Vec<_> = page
            .entries
            .iter()
            .map(|e| (e.title.as_str(), e.text.as_str()))
            .collect();
        assert_eq!(
            texts,
            [
                ("/i-have-adhd", "/i-have-adhd give me an overview\nof where we stand"),
                ("/clear", "/clear"),
                ("", "Why does <command-name>/x</command-name> show?"),
            ]
        );
        Ok(())
    }
}
