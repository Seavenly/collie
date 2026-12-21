//! Report URLs are capabilities. Never log the path or disclose validators
//! before checking registration and opening the requested regular file.
use crate::{Service, database, projection::files, snapshot};
use anyhow::{Result, ensure};
use axum::{
    body::Body,
    http::{HeaderMap, StatusCode, header},
    response::Response,
};
use flate2::{Compression, write::GzEncoder};
use percent_encoding::percent_decode_str;
use rustix::fs::{Mode, OFlags, openat};
use std::{
    fs::File,
    io::{Read, Seek},
    path::{Path, PathBuf},
};
use tokio::io::AsyncReadExt;
use tokio_util::io::ReaderStream;

pub async fn get(
    service: Service,
    path: &str,
    headers: &HeaderMap,
) -> Result<Response, StatusCode> {
    let (id, suffix) = path
        .strip_prefix("/reports/")
        .ok_or(StatusCode::NOT_FOUND)?
        .split_once('/')
        .ok_or(StatusCode::NOT_FOUND)?;
    if id.len() != 48
        || !id
            .bytes()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
        || suffix.is_empty()
    {
        return Err(StatusCode::NOT_FOUND);
    }
    let (id, suffix, headers) = (id.to_owned(), suffix.to_owned(), headers.clone());
    tokio::task::spawn_blocking(move || serve(&service, &id, &suffix, &headers))
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
        .map_err(|_| StatusCode::NOT_FOUND)
}

fn open(root: &Path, id: &str, suffix: &str) -> Result<(PathBuf, File)> {
    let folder = root.join("reports").join(id);
    let suffix = percent_decode_str(suffix).decode_utf8()?;
    ensure!(!suffix.starts_with('/'), "Invalid relative path");
    let path = folder.join(suffix.as_ref()).canonicalize()?;
    ensure!(path.starts_with(&folder), "Outside report");
    // Allow links resolving inside this report. Walk the canonical components
    // by descriptor so a directory replaced with a symlink cannot redirect us.
    let mut directory = File::open(root)?;
    let mut components = path.strip_prefix(root)?.iter().peekable();
    let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK;
    while let Some(component) = components.next() {
        let options = if components.peek().is_some() {
            flags | OFlags::DIRECTORY
        } else {
            flags
        };
        directory = openat(&directory, component, options, Mode::empty())?.into();
    }
    ensure!(directory.metadata()?.is_file(), "Invalid report file");
    Ok((path, directory))
}

fn serve(service: &Service, id: &str, suffix: &str, headers: &HeaderMap) -> Result<Response> {
    service.attention.with(&service.root, |db| {
        database::check(db)?;
        ensure!(
            db.prepare_cached("SELECT 1 FROM reports WHERE id=?")?
                .exists([id])?,
            "Unknown report"
        );
        Ok(())
    })?;
    let (path, mut file) = open(&service.root, id, suffix)?;
    let meta = file.metadata()?;
    let tag = format!("\"{}\"", files::revision(&meta));
    let mut builder = Response::builder()
        .header(header::CACHE_CONTROL, "no-store")
        .header(header::VARY, "Accept-Encoding");
    if headers.get_all(header::IF_NONE_MATCH).iter().any(|v| {
        v.to_str()
            .unwrap_or_default()
            .split(',')
            .map(str::trim)
            .any(|s| {
                let value = s.strip_prefix("W/").unwrap_or(s);
                value == "*" || value == tag
            })
    }) {
        return Ok(builder
            .status(StatusCode::NOT_MODIFIED)
            .header(header::ETAG, tag)
            .body(Body::empty())?);
    }
    let mime = mime_guess::from_path(&path).first_or_octet_stream();
    let kind = mime.essence_str();
    let mut policy = snapshot::CONTENT_POLICY.to_owned();
    if kind == "text/html" {
        if path
            .file_name()
            .and_then(|s| s.to_str())
            .is_some_and(|s| s.ends_with(".interactive.html"))
        {
            policy
                .push_str("; sandbox allow-scripts; script-src 'unsafe-inline'; frame-src 'none'");
        } else {
            policy.push_str("; frame-src 'self'");
        }
    }
    builder = builder
        .header(header::CONTENT_TYPE, kind)
        .header(header::CONTENT_SECURITY_POLICY, policy)
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
        .header(header::REFERRER_POLICY, "no-referrer");
    if (1024..=16 * 1024 * 1024).contains(&meta.len())
        && (kind.starts_with("text/")
            || matches!(
                kind,
                "application/json" | "application/javascript" | "image/svg+xml"
            ))
        && headers.get_all(header::ACCEPT_ENCODING).iter().any(|v| {
            v.to_str()
                .unwrap_or_default()
                .split(',')
                .any(|s| s.trim().eq_ignore_ascii_case("gzip"))
        })
    {
        let mut encoder = GzEncoder::new(Vec::new(), Compression::new(4));
        std::io::copy(&mut Read::by_ref(&mut file).take(meta.len()), &mut encoder)?;
        let bytes = encoder.finish()?;
        if (bytes.len() as u64) < meta.len() {
            return Ok(builder
                .header(header::ETAG, format!("W/{tag}"))
                .header(header::CONTENT_ENCODING, "gzip")
                .body(Body::from(bytes))?);
        }
        file.rewind()?;
    }
    let stream = ReaderStream::new(tokio::fs::File::from_std(file).take(meta.len()));
    Ok(builder
        .header(header::ETAG, tag)
        .header(header::CONTENT_LENGTH, meta.len())
        .body(Body::from_stream(stream))?)
}
