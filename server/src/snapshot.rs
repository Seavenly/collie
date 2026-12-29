use crate::{
    Service,
    projection::{self, archive},
};
use anyhow::Result;
use axum::{
    body::Body,
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
};
use flate2::{Compression, write::GzEncoder};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{io::Write, time::Duration};
use subtle::ConstantTimeEq;

pub struct Snapshot {
    pub revision: String,
    pub value: Value,
    bytes: Vec<u8>,
}

pub fn authorized(headers: &HeaderMap, expected: &HeaderValue) -> bool {
    let mut auth = headers.get_all(header::AUTHORIZATION).iter();
    auth.next()
        .is_some_and(|actual| bool::from(actual.as_bytes().ct_eq(expected.as_bytes())))
        && auth.next().is_none()
}

pub async fn read(service: &Service, live: bool) -> Result<Snapshot> {
    service.runtime.tick(service);
    let service = service.clone();
    tokio::task::spawn_blocking(move || {
        let mut value = service.attention.with(&service.root, |conn| {
            projection::attention(conn, &service.root, &service.runtime, live)
        })?;
        if let Some(id) = service.default_space.get() {
            value["default_spaces"] = serde_json::json!([id]);
        }
        // An older or unavailable workflow store must never block attention.
        if live {
            let _ = crate::workflows::progress(&service.root, &mut value);
        }
        let bytes = serde_json::to_vec(&value)?;
        let revision = format!("{:x}", Sha256::digest(&bytes));
        Ok(Snapshot {
            revision,
            value,
            bytes,
        })
    })
    .await?
}

pub async fn http(
    service: &Service,
    headers: &HeaderMap,
    live: bool,
) -> Result<Response, StatusCode> {
    if !authorized(headers, &service.authorization) {
        return Err(StatusCode::NOT_FOUND);
    }
    let snapshot = tokio::time::timeout(Duration::from_secs(10), read(service, live))
        .await
        .map_err(|_| StatusCode::GATEWAY_TIMEOUT)?
        .map_err(|e| {
            eprintln!("Attention snapshot failed: {e:#}");
            StatusCode::SERVICE_UNAVAILABLE
        })?;
    let headers = headers.clone();
    let mut reply = tokio::task::spawn_blocking(move || {
        response(
            snapshot.bytes,
            &headers,
            if live {
                Representation::Live(snapshot.revision)
            } else {
                Representation::Legacy
            },
        )
    })
    .await
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    if let Some(host) = &service.reference_host {
        reply
            .headers_mut()
            .insert(collie_protocol::HOST_HEADER, host.clone());
    }
    Ok(reply)
}

pub fn error(status: StatusCode, message: &str) -> Response {
    (
        status,
        [(header::CACHE_CONTROL, "no-store")],
        axum::Json(serde_json::json!({"message":message})),
    )
        .into_response()
}

pub async fn archive(
    service: &Service,
    headers: &HeaderMap,
    query: &str,
) -> Result<Response, StatusCode> {
    if !authorized(headers, &service.authorization) {
        return Err(StatusCode::NOT_FOUND);
    }
    let query = match archive::parse(query) {
        Ok(query) => query,
        Err(message) => return Ok(error(StatusCode::BAD_REQUEST, message)),
    };
    let service = service.clone();
    let headers = headers.clone();
    tokio::task::spawn_blocking(move || -> Result<Response> {
        match service
            .archive
            .with(&service.root, |conn| archive::read(conn, &query))?
        {
            archive::Page::Changed => Ok(error(
                StatusCode::CONFLICT,
                "Archive changed while it was loading.",
            )),
            archive::Page::TooLarge => Ok(error(
                StatusCode::PAYLOAD_TOO_LARGE,
                "This archived task is too large to load.",
            )),
            archive::Page::Data(bytes) => response(
                bytes,
                &headers,
                if query.stable {
                    Representation::Archive(query.version)
                } else {
                    Representation::Legacy
                },
            ),
        }
    })
    .await
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
    .map_err(|e| {
        eprintln!("Archive read failed: {e:#}");
        StatusCode::SERVICE_UNAVAILABLE
    })
}

pub(crate) enum Representation {
    Conditional,
    Live(String),
    Archive(String),
    Legacy,
}

pub(crate) fn response(
    bytes: Vec<u8>,
    headers: &HeaderMap,
    representation: Representation,
) -> Result<Response> {
    let mut builder = Response::builder().header(header::CACHE_CONTROL, "no-store");
    let digest = match representation {
        Representation::Live(digest) => {
            builder = builder.header("collie-events", collie_protocol::SUBPROTOCOL);
            Some(digest)
        }
        Representation::Archive(version) => {
            builder = builder.header("X-Collie-Archive-Version", version);
            Some(format!("{:x}", Sha256::digest(&bytes)))
        }
        Representation::Conditional => Some(format!("{:x}", Sha256::digest(&bytes))),
        Representation::Legacy => None,
    };
    let large = bytes.len() >= 32 * 1024;
    if large {
        builder = builder.header(header::VARY, "Accept-Encoding");
    }
    let gzip = large
        && headers.get_all(header::ACCEPT_ENCODING).iter().any(|v| {
            v.to_str()
                .unwrap_or_default()
                .split(',')
                .any(|s| s.trim().eq_ignore_ascii_case("gzip"))
        });
    if let Some(digest) = digest {
        let tag = format!("\"{}{}\"", if gzip { "gzip-" } else { "" }, digest);
        builder = builder.header(
            header::ETAG,
            if gzip {
                format!("W/{tag}")
            } else {
                tag.clone()
            },
        );
        let conditions = headers.get_all(header::IF_NONE_MATCH);
        if conditions.iter().any(|v| {
            let text = v.to_str().unwrap_or_default();
            (text.trim() == "*" && conditions.iter().count() == 1)
                || text
                    .split(',')
                    .map(str::trim)
                    .any(|s| s.strip_prefix("W/").unwrap_or(s) == tag)
        }) {
            return Ok(builder
                .status(StatusCode::NOT_MODIFIED)
                .body(Body::empty())?);
        }
    }
    let bytes = if gzip {
        builder = builder.header(header::CONTENT_ENCODING, "gzip");
        let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(&bytes)?;
        encoder.finish()?
    } else {
        bytes
    };
    Ok(builder
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
        .header(header::REFERRER_POLICY, "no-referrer")
        .header(header::CONTENT_SECURITY_POLICY, CONTENT_POLICY)
        .body(Body::from(bytes))?)
}

pub const CONTENT_POLICY: &str = "default-src 'none'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; font-src 'self'; base-uri 'none'; form-action 'none'";
