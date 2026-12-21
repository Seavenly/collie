//! Patches and their source objects stay together. The client gets an
//! opaque ticket, never a way to ask for an arbitrary blob in the clone.
mod context;
mod review;
pub(crate) mod status;
mod worktree;
use crate::{Service, git, provider, snapshot};
use anyhow::{Context, Result, ensure};
use axum::{
    body::Body,
    http::{HeaderMap, StatusCode, header},
    response::Response,
};
pub(crate) use context::Contexts;
use context::Source;
use serde_json::{Value, json};
use std::{collections::BTreeMap, path::Path};

const PATCH: u64 = 8 * 1024 * 1024;
pub(crate) const STATUS: u64 = 2 * 1024 * 1024;
const FORMAT: [&str; 6] = [
    "--no-color",
    "--no-ext-diff",
    "--no-textconv",
    "--src-prefix=a/",
    "--dst-prefix=b/",
    "--submodule=short",
];

struct Patch {
    text: String,
    source: Option<Source>,
    pinned: Option<(String, String)>,
}

impl Patch {
    fn plain(text: String) -> Self {
        Self {
            text,
            source: None,
            pinned: None,
        }
    }
    fn response(self, contexts: &Contexts) -> Result<Response> {
        let mut response = Response::builder()
            .header(header::CACHE_CONTROL, "no-store")
            .header(header::CONTENT_TYPE, "text/plain; charset=utf-8");
        if let Some((base, head)) = self.pinned {
            for prefix in ["X-Collie-Git", "X-Rune-Git"] {
                response = response
                    .header(format!("{prefix}-Base"), &base)
                    .header(format!("{prefix}-Head"), &head);
            }
        }
        if let Some(source) = self.source {
            let (header, revision) = source.headers()?;
            response = response
                .header(header, contexts.register(source)?)
                .header("X-Collie-Diff-Context-Revision", revision);
        }
        Ok(response.body(Body::from(self.text))?)
    }
}

fn relative(path: &str) -> Result<()> {
    ensure!(
        path.chars().count() <= 4096
            && !path.contains('\0')
            && path.split('/').all(|s| !matches!(s, "" | "." | "..")),
        "Choose a file in this checkout."
    );
    Ok(())
}

fn decode(bytes: &[u8]) -> Result<String> {
    let text = String::from_utf8_lossy(bytes);
    ensure!(text.len() <= PATCH as usize, "Decoded diff exceeds 8 MiB.");
    Ok(text.into_owned())
}

pub(crate) async fn run(root: &Path, args: &[&str], limit: u64, seconds: u64) -> Result<String> {
    let mut cmd = git::command(root)?;
    cmd.arg("--no-replace-objects").args(args);
    let bytes = provider::output(cmd, limit, seconds, false).await?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

async fn patch(
    root: &Path,
    staged: bool,
    context: Option<&str>,
    revisions: &[&str],
    paths: &[&str],
    old: bool,
) -> Result<Patch> {
    let mut args = vec!["--literal-pathspecs", "diff"];
    if staged {
        args.push("--cached")
    }
    args.extend(FORMAT);
    args.extend(context);
    if old {
        args.extend(["--patch-with-raw", "-z", "--no-abbrev"])
    }
    args.extend(["--find-renames", "--diff-filter=ACDMRT"]);
    args.extend(revisions);
    args.push("--");
    args.extend(paths);
    let mut text = run(root, &args, PATCH + if old { STATUS } else { 0 }, 8).await?;
    let mut source = None;
    if old {
        if let Some((raw, body)) = text.split_once("\0\0") {
            if !body.is_empty()
                && let Some(blobs) = old_blobs(raw)
                && !blobs.is_empty()
            {
                source = Some(Source::Blobs(root.to_owned(), blobs));
            }
            text = body.to_owned();
        } else {
            ensure!(
                !text.contains('\0'),
                "Git returned incomplete patch metadata."
            )
        }
    }
    ensure!(text.len() <= PATCH as usize, "Decoded diff exceeds 8 MiB.");
    Ok(Patch {
        text,
        source,
        pinned: None,
    })
}

fn old_blobs(raw: &str) -> Option<BTreeMap<String, String>> {
    if raw.len() > STATUS as usize {
        return None;
    }
    let mut fields = raw.split('\0');
    let mut blobs = BTreeMap::new();
    while let Some(header) = fields.next() {
        let parts: Vec<_> = header.split_whitespace().collect();
        let [mode, _, sha, _, status] = parts.as_slice() else {
            return None;
        };
        if !mode.starts_with(':') {
            return None;
        }
        let original = fields.next()?;
        let name = if status.starts_with(['R', 'C']) {
            fields.next()?
        } else {
            original
        };
        if original.is_empty() || name.is_empty() {
            return None;
        }
        if matches!(*mode, ":100644" | ":100755")
            && git::revision(sha)
            && !sha.trim_matches('0').is_empty()
            && !name.contains('�')
            && (blobs.len() >= 4096 || blobs.insert(name.to_owned(), sha.to_string()).is_some())
        {
            return None;
        }
    }
    Some(blobs)
}

async fn serve(service: &Service, path: &str, query: &str) -> Result<Response> {
    let mut data = json!({});
    let mut paths = Vec::new();
    for (key, value) in url::form_urlencoded::parse(query.as_bytes()).filter(|(_, v)| !v.is_empty())
    {
        if key == "path" {
            paths.push(value.to_string())
        }
        if data[key.as_ref()].is_null() {
            data[key.as_ref()] = Value::String(value.into_owned());
        } else if matches!(key.as_ref(), "assess_close" | "lines") {
            data[key.as_ref()] = Value::Bool(false);
        }
    }
    let result = match path {
        "/v1/review/diff-context" => return service.contexts.read(&data).await,
        "/v1/worktree" => return status::read(&service.root, &data).await,
        "/v1/worktree/diff" => worktree::read(&service.root, &data, &paths).await?,
        _ => review::read(service, path, query, &data).await?,
    };
    result.response(&service.contexts)
}

pub async fn get(
    service: &Service,
    path: &str,
    query: &str,
    headers: &HeaderMap,
) -> Result<Response, StatusCode> {
    if !snapshot::authorized(headers, &service.authorization) {
        return Err(StatusCode::NOT_FOUND);
    }
    Ok(match serve(service, path, query).await {
        Ok(r) => r,
        Err(err) => snapshot::error(StatusCode::CONFLICT, &err.to_string()),
    })
}

fn param<'a>(data: &'a Value, key: &str) -> &'a str {
    data[key].as_str().unwrap_or_default()
}
fn commits(data: &Value, base: &str) -> Result<(String, String)> {
    let sha = |key| {
        data[key]
            .as_str()
            .filter(|s| git::revision(s))
            .map(str::to_owned)
            .context("This review has no pinned base and head.")
    };
    Ok((sha(base)?, sha("head")?))
}
