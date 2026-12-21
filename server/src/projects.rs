//! Bounded project discovery. Keep serving the last scan during a refresh.
pub(crate) mod checkout;
use crate::{Service, commands, host, snapshot};
use axum::{
    Json,
    extract::Request,
    http::{Method, StatusCode, header},
    response::{IntoResponse, Response},
};
use caseless::Caseless;
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    fs,
    io::{self, ErrorKind},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

#[derive(Default)]
pub struct Index(Mutex<Cache>, tokio::sync::Notify);

#[derive(Default)]
struct Cache {
    paths: Vec<String>,
    warning: Option<&'static str>,
    updated: Option<Instant>,
    scanning: bool,
}

fn serializable(path: &Path) -> Option<&str> {
    path.to_str().filter(|s| s.len() <= 2048)
}

fn discover(home: &Path, root: PathBuf) -> io::Result<(Vec<String>, Option<&'static str>)> {
    let start = Instant::now();
    let mut paths: HashSet<_> = [home.join(".dotfiles"), home.join("notes")]
        .into_iter()
        .filter(|p| p.is_dir())
        .collect();
    let mut stack = vec![(root, 0)];
    let mut visited = 0;
    let mut warning = None;
    'scan: while let Some((dir, depth)) = stack.pop() {
        if dir != home && fs::metadata(dir.join(".git")).is_ok_and(|m| m.is_file() || m.is_dir()) {
            paths.insert(dir);
            if paths.len() >= 640 {
                warning = Some("Repository scan reached its result limit.");
                break;
            }
            continue;
        }
        if depth == 3 {
            continue;
        }
        let entries = match fs::read_dir(dir) {
            Ok(entries) => entries,
            Err(err)
                if matches!(err.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory)
                    || (depth > 0 && err.kind() == ErrorKind::PermissionDenied) =>
            {
                continue;
            }
            Err(err) => return Err(err),
        };
        for entry in entries {
            let entry = entry?;
            visited += 1;
            if visited > 20_000 || start.elapsed() >= Duration::from_secs(15) {
                warning = Some("Repository scan reached its search limit.");
                break 'scan;
            }
            let name = entry.file_name();
            if name.as_encoded_bytes().starts_with(b".")
                || matches!(
                    name.to_str(),
                    Some("node_modules" | "target" | "vendor" | "dist" | "build" | "__pycache__")
                )
                || !entry.file_type()?.is_dir()
            {
                continue;
            }
            stack.push((entry.path(), depth + 1));
        }
    }
    let mut paths: Vec<_> = paths
        .iter()
        .filter(|p| p.as_path() != home)
        .filter_map(|p| serializable(p).map(str::to_owned))
        .collect();
    paths.sort();
    paths.sort_by_cached_key(|s| {
        s.rsplit('/')
            .next()
            .unwrap_or_default()
            .chars()
            .default_case_fold()
            .collect::<String>()
    });
    Ok((paths, warning))
}

impl Index {
    pub async fn lookup(self: &Arc<Self>) -> anyhow::Result<(Vec<String>, bool)> {
        let ready = self.1.notified();
        self.current(host::home()?, false);
        let cold = self.0.lock().unwrap().updated.is_none();
        if cold {
            let _ = tokio::time::timeout(Duration::from_secs(4), ready).await;
        }
        let cache = self.0.lock().unwrap();
        Ok((cache.paths.clone(), cache.scanning))
    }

    fn current(self: &Arc<Self>, home: PathBuf, force: bool) -> Value {
        let mut cache = self.0.lock().unwrap();
        let ttl = Duration::from_secs(if cache.warning.is_some() { 30 } else { 600 });
        if !cache.scanning && (force || cache.updated.is_none_or(|t| t.elapsed() >= ttl)) {
            cache.scanning = true;
            let index = self.clone();
            let home = home.clone();
            tokio::task::spawn_blocking(move || {
                let root = host::variable("COLLIE_PROJECTS_DIR")
                    .or_else(|| host::variable("PROJECTS_DIR"))
                    .unwrap_or_else(|| home.join("dev"));
                let root = root.strip_prefix("~").map(|p| home.join(p)).unwrap_or(root);
                let result = std::path::absolute(root).and_then(|root| discover(&home, root));
                let mut cache = index.0.lock().unwrap();
                match result {
                    Ok((paths, warning)) => {
                        cache.paths = paths;
                        cache.warning = warning;
                    }
                    Err(_) => {
                        cache.warning = Some("Cannot scan the Rex host's projects directory.")
                    }
                }
                cache.updated = Some(Instant::now());
                cache.scanning = false;
                index.1.notify_waiters();
            });
        }
        json!({"paths":cache.paths,"warning":cache.warning,"home":serializable(&home),"scanning":cache.scanning})
    }
}

fn verify(data: &Value) -> Result<(), &'static str> {
    let cwd = data["cwd"]
        .as_str()
        .filter(|s| s.chars().count() <= 4096 && !s.contains('\0') && Path::new(s).is_absolute())
        .ok_or("Use an absolute folder path on the Rex host.")?;
    if !Path::new(cwd).is_dir() {
        return Err("That folder does not exist on the Rex host.");
    }
    use rustix::fs::{Access, access};
    access(cwd, Access::READ_OK | Access::EXEC_OK).map_err(|_| "Rex could not read that folder.")
}

pub async fn handle(service: &Service, request: Request) -> Result<Response, StatusCode> {
    if !snapshot::authorized(request.headers(), &service.authorization) {
        return Err(StatusCode::NOT_FOUND);
    }
    if request.method() == Method::GET {
        let force =
            url::form_urlencoded::parse(request.uri().query().unwrap_or_default().as_bytes())
                .filter(|(k, v)| k == "refresh" && !v.is_empty())
                .map(|(_, v)| v)
                .eq(["1"]);
        let home = host::home().map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
        return Ok(Json(service.projects.current(home, force)).into_response());
    }
    if request.headers().contains_key(header::TRANSFER_ENCODING) {
        return Err(StatusCode::LENGTH_REQUIRED);
    }
    let data = match commands::read_object(request).await {
        Ok(v) => v,
        Err(r) => return Ok(r),
    };
    Ok(
        match tokio::task::spawn_blocking(move || verify(&data))
            .await
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
        {
            Ok(()) => Json(json!({})).into_response(),
            Err(msg) => snapshot::error(StatusCode::CONFLICT, msg),
        },
    )
}
