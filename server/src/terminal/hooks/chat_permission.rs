//! Bridge one live PermissionRequest to an opted-in foreground client. The
//! tool payload only crosses the socket. Neither it nor an answer is stored.
use crate::{Service, commands, database, snapshot};
use anyhow::{Result, ensure};
use axum::{
    Json,
    extract::Request,
    http::{StatusCode, header},
    response::{IntoResponse, Response},
};
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use std::{
    fs,
    io::{Read, Write},
    net::Shutdown,
    os::unix::{
        fs::{DirBuilderExt, OpenOptionsExt},
        net::{UnixListener, UnixStream},
    },
    path::{Path, PathBuf},
    time::{Duration, Instant, SystemTime},
};

// Darwin limits a Unix socket address to 103 path bytes. Keep the socket
// inside the private state directory, using a temporary private alias only
// during bind/connect when the absolute address is too long.
fn with_socket_path<T>(
    path: &Path,
    open: impl FnOnce(&Path) -> std::io::Result<T>,
) -> std::io::Result<T> {
    if path.as_os_str().len() <= 103 {
        return open(path);
    }
    let alias = tempfile::Builder::new()
        .prefix("collie-")
        .tempdir_in("/tmp")?;
    let link = alias.path().join("chat");
    std::os::unix::fs::symlink(path.parent().unwrap().canonicalize()?, &link)?;
    open(&link.join(path.file_name().unwrap()))
}

const IO: Duration = Duration::from_millis(500);
fn leased(root: &Path, agent: &str) -> bool {
    root.join("chat")
        .join(agent)
        .symlink_metadata()
        .is_ok_and(|m| {
            m.is_file()
                && m.modified()
                    .ok()
                    .and_then(|t| t.elapsed().ok())
                    .is_some_and(|d| d < Duration::from_secs(8))
        })
}

pub(super) struct Prompt {
    path: PathBuf,
    socket: UnixListener,
    agent: String,
    question: String,
    address: [String; 2],
    detail: Vec<u8>,
}

impl Drop for Prompt {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

impl Prompt {
    pub(super) fn prepare(hook: &super::Hook<'_>, key: &str) -> Option<Self> {
        let agent = hook.agent.as_deref()?;
        if !crate::commands::valid(agent)
            || !leased(hook.root, agent)
            || hook.child.is_some()
            || !hook.payload["agent_id"].is_null()
            || !hook.payload["tool_input"].is_object()
            || hook.tool.is_empty()
            || hook.tool.len() > 128
            || hook.tool.contains(char::is_control)
            || matches!(
                hook.tool,
                "AskUserQuestion" | "request_user_input" | "request_user_input_async"
            )
        {
            return None;
        }
        let question:String=hook.db.query_row("SELECT id FROM active_questions WHERE agent=? AND event_key=? AND resolved IS NULL AND kind='approval'",params![agent,key],|r|r.get(0)).ok()?;
        if !commands::valid(&question) {
            return None;
        }
        let detail = serde_json::to_vec(
            &json!({"question":question,"tool":hook.tool,"input":hook.payload["tool_input"]}),
        )
        .ok()?;
        if detail.len() > 24 * 1024 {
            return None;
        }
        let path = hook.root.join("chat").join(format!("p-{question}"));
        let socket = with_socket_path(&path, |p| UnixListener::bind(p)).ok()?;
        socket.set_nonblocking(true).ok()?;
        Some(Self {
            path,
            socket,
            agent: agent.to_owned(),
            question,
            address: hook.address.clone(),
            detail,
        })
    }

    fn current(&self, db: &Connection) -> bool {
        db.prepare("SELECT 1 FROM active_questions WHERE id=? AND agent=? AND session=? AND block=? AND kind='approval' AND resolved IS NULL")
            .and_then(|mut q|q.exists(params![self.question,self.agent,self.address[0],self.address[1]])).unwrap_or(false)
    }

    pub(super) fn wait(self, root: &Path, db: &Connection) -> Option<bool> {
        let until = Instant::now() + Duration::from_secs(24);
        while Instant::now() < until && leased(root, &self.agent) {
            match self.socket.accept() {
                Ok((mut stream, _)) => {
                    stream.set_read_timeout(Some(IO)).ok()?;
                    stream.set_write_timeout(Some(IO)).ok()?;
                    let mut action = [0];
                    if stream.read_exact(&mut action).is_err() {
                        continue;
                    }
                    if !self.current(db) || Instant::now() >= until || !leased(root, &self.agent) {
                        return None;
                    }
                    match action[0] {
                        b'?' => {
                            let _ = stream.write_all(&self.detail);
                        }
                        b'T' => {
                            let _ = stream.write_all(b"{}");
                            return None;
                        }
                        b'Y' | b'N' => {
                            // Only the invocation that created this exact prompt can consume it.
                            let changed=db.execute("UPDATE questions SET resolved=unixepoch() WHERE id=?1 AND resolved IS NULL AND id IN
                                (SELECT id FROM active_questions WHERE id=?1 AND agent=?2 AND session=?3 AND block=?4 AND kind='approval')",
                                params![self.question,self.agent,self.address[0],self.address[1]]).ok()?;
                            if changed != 1 {
                                return None;
                            }
                            let _ = stream.write_all(b"{}");
                            return Some(action[0] == b'Y');
                        }
                        _ => return None,
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(80))
                }
                Err(_) => return None,
            }
        }
        None
    }
}

pub(crate) async fn handle(service: &Service, request: Request) -> Result<Response, StatusCode> {
    if !snapshot::authorized(request.headers(), &service.authorization) {
        return Err(StatusCode::NOT_FOUND);
    }
    let body = match commands::read_object(request).await {
        Ok(v) => v,
        Err(response) => return Ok(response),
    };
    let root = service.root.clone();
    let response=database::with_connection(&service.root,move|db|{
        let agent=body["agent"].as_str().unwrap_or("");
        let question=body["question"].as_str().unwrap_or("");
        ensure!(commands::valid(agent) && db.prepare("SELECT 1 FROM agent_sessions WHERE id=? AND archived_at IS NULL AND background_viewer=0")?.exists([agent])?);
        let dir=root.join("chat");
        let action=body["action"].as_str().unwrap_or("");
        if action=="watch" {
            if !dir.exists(){fs::DirBuilder::new().mode(0o700).create(&dir)?;}
            ensure!(dir.symlink_metadata()?.is_dir());
            let file=fs::OpenOptions::new().write(true).create(true).truncate(false).mode(0o600)
                .custom_flags(libc::O_NOFOLLOW|libc::O_NONBLOCK).open(dir.join(agent))?;
            ensure!(file.metadata()?.is_file());
            file.set_modified(SystemTime::now())?;
            if question.is_empty(){return Ok(json!({}));}
        }
        ensure!(commands::valid(question) && leased(&root,agent) &&
            db.prepare("SELECT 1 FROM active_questions WHERE id=? AND agent=? AND kind='approval' AND resolved IS NULL")?.exists(params![question,agent])?);
        let code=match action{"watch"=>b'?',"terminal"=>b'T',"allow"=>b'Y',"deny"=>b'N',_=>anyhow::bail!("Invalid action")};
        let mut stream=with_socket_path(&dir.join(format!("p-{question}")), |p| UnixStream::connect(p))?;
        stream.set_read_timeout(Some(Duration::from_secs(2)))?;
        stream.set_write_timeout(Some(IO))?;
        stream.write_all(&[code])?;
        stream.shutdown(Shutdown::Write)?;
        Ok(serde_json::from_reader::<_,Value>(stream.take(32768))?)
    }).await.map_err(|_|StatusCode::CONFLICT)?;
    Ok(([(header::CACHE_CONTROL, "no-store")], Json(response)).into_response())
}
