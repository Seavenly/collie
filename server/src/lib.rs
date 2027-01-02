//! Collie Server and the authenticated workspace event stream.
mod attention;
mod brief;
mod cleanup;
mod clipboard;
mod commands;
mod database;
mod default_space;
mod diff;
mod engineering;
mod epics;
mod git;
mod handoffs;
mod health;
mod host;
mod launch;
mod notes;
mod projection;
mod projects;
mod provider;
mod publish;
mod push;
mod rex;
pub use host::{current_exe, prepare};
mod reports;
mod review;
mod runtime;
mod snapshot;
pub mod terminal;
#[cfg(test)]
mod testing;
mod today;
mod transcript;
pub mod usage;
mod waits;
mod workflows;
pub use workflows::shutdown::drain_workflows;
mod workspace;

use anyhow::{Result, ensure};
use axum::{
    Router,
    extract::{Request, State},
    http::{HeaderValue, Method, StatusCode},
    response::Response,
    routing::get,
};
use std::{path::PathBuf, sync::Arc};

#[derive(Clone)]
struct Service {
    reference_host: Option<HeaderValue>,
    default_space: Arc<std::sync::OnceLock<String>>,
    root: Arc<PathBuf>,
    github: Arc<review::feed::Poller>,
    authorization: HeaderValue,
    attention: Arc<database::Reader>,
    archive: Arc<database::Reader>,
    usage: Arc<usage::Reader>,
    health: Arc<health::Monitor>,
    push: Arc<std::sync::OnceLock<Arc<push::Push>>>,
    projects: Arc<projects::Index>,
    contexts: Arc<diff::Contexts>,
    runtime: Arc<runtime::Runtime>,
    cleanups: Arc<cleanup::Runs>,
    overviews: Arc<review::overview::Cache>,
    epics: Arc<tokio::sync::OnceCell<epics::Workspace>>,
    registry: Arc<review::inventory::Inventory>,
    review_terminals: Arc<tokio::sync::Mutex<()>>,
    inbox: Arc<tokio::sync::Notify>,
    waits: Arc<tokio::sync::Notify>,
    workflows_ready: tokio::sync::watch::Sender<bool>,
    today: Arc<tokio::sync::Mutex<()>>,
}

pub fn router(root: PathBuf) -> Result<Router> {
    let token = std::fs::read_to_string(root.join("token"))?;
    let token = token.trim();
    ensure!(
        token.len() == 64 && token.bytes().all(|c| c.is_ascii_hexdigit()),
        "Invalid server token"
    );
    let mut authorization = HeaderValue::from_str(&format!("Bearer {token}"))?;
    authorization.set_sensitive(true);
    let service = Service {
        reference_host: host::reference_id(&root)
            .map_err(|e| eprintln!("Cannot load Collie reference host: {e:#}"))
            .ok()
            .and_then(|id| id.parse().ok()),
        default_space: Default::default(),
        github: Arc::new(review::feed::Poller::restore(&root)),
        root: Arc::new(root.clone()),
        authorization,
        attention: Default::default(),
        archive: Default::default(),
        usage: Default::default(),
        health: Default::default(),
        push: Arc::new(push::start(&root).map(Into::into).unwrap_or_default()),
        projects: Default::default(),
        contexts: Default::default(),
        runtime: Arc::new(runtime::Runtime::new(&root)?),
        epics: Default::default(),
        overviews: Default::default(),
        cleanups: std::sync::Arc::new(crate::cleanup::Runs::new()?),
        registry: Default::default(),
        review_terminals: Default::default(),
        inbox: Default::default(),
        waits: Default::default(),
        workflows_ready: tokio::sync::watch::Sender::new(false),
        today: Default::default(),
    };
    default_space::start(service.root.clone(), service.default_space.clone());
    let feed = attention::Feed::start(service.clone(), root.join("attention.sqlite3"));
    launch::resume::deferred::start(service.root.clone(),feed.clone());
    launch::resume::inbox::start(service.root.clone(), feed.clone(), service.inbox.clone());
    brief::start(service.root.clone());
    terminal::hooks::briefs::start(service.root.clone(), feed.clone());
    today::start(service.clone());
    usage::start(service.clone());
    health::start(service.root.clone(), &service.health, service.push.clone());
    clipboard::start(service.root.clone());
    workflows::start(service.root.clone(), service.workflows_ready.clone());
    waits::start(service.root.clone(), feed.clone(), service.waits.clone());
    Ok(Router::new()
        .route(
            collie_protocol::PATH,
            get(attention::upgrade).with_state(feed.clone()),
        )
        .fallback(dispatch)
        .with_state((service, feed)))
}

async fn dispatch(
    State((service, feed)): State<(Service, attention::Feed)>,
    request: Request,
) -> Result<Response, StatusCode> {
    if request.method() == Method::POST && request.uri().path() == "/v1/workflows" {
        return workflows::handle(&service, request).await;
    }
    if request.method() == Method::POST && request.uri().path() == "/v1/chat/permission" {
        return terminal::hooks::chat_permission::handle(&service, request).await;
    }
    if (request.method() == Method::GET && request.uri().path() == "/v1/repos")
        || (request.method() == Method::POST && request.uri().path() == "/v1/repos/verify-folder")
    {
        return projects::handle(&service, request).await;
    }
    if request.method() == Method::POST
        && (launch::resume::route(request.uri().path()).is_some()
            || launch::resume::model_route(request.uri().path()).is_some()
            || matches!(
                request.uri().path(),
                "/v1/today/conversation"
                    | "/v1/today/editor"
                    | "/v1/review/tuicr"
                    | "/v1/review/tuicr-restore"
                    | "/v1/review/tuicr-pinned"
                    | "/v1/worktree/tuicr"
                    | "/v1/agents"
                    | "/v1/agents/split"
                    | "/v1/worktree/editor"
                    | "/v1/worktree/lazygit"
            ))
    {
        return launch::handle(&service, feed, request).await;
    }
    if matches!(*request.method(), Method::GET | Method::POST)
        && request.uri().path() == "/v1/today"
    {
        return today::handle(&service, feed, request).await;
    }
    if request.method() == Method::POST && request.uri().path() == "/v1/today/engineering" {
        return engineering::handle(&service, feed, request).await;
    }
    if request.method() == Method::POST && request.uri().path() == "/v1/today/brief" {
        return brief::handle(&service, feed, request).await;
    }
    if request.method() == Method::POST
        && matches!(
            request.uri().path(),
            "/v1/terminals/clipboard-image" | "/v1/terminals/draft-file"
        )
    {
        return clipboard::handle(&service, request).await;
    }
    if request.method() == Method::POST && request.uri().path() == "/v1/diagnostics/handoffs" {
        return handoffs::handle(&service, request).await;
    }
    if request.method() == Method::POST && request.uri().path() == "/v1/push/register" {
        return push::handle(&service, request).await;
    }
    if request.method() == Method::POST
        && matches!(
            request.uri().path(),
            "/v1/task-cleanup/preview" | "/v1/task-cleanup/start"
        )
    {
        return cleanup::post(service, feed, request).await;
    }
    if let Some(action) = review::Action::route(request.method(), request.uri().path()) {
        return review::handle(&service, feed, action, request).await;
    }
    if request.method() == Method::GET {
        if matches!(
            request.uri().path(),
            "/v1/review/pull" | "/v1/review/pull/refresh"
        ) {
            return review::overview::get(&service, request).await;
        }
        if let Some(route) = review::branches::Route::parse(request.uri().path()) {
            return route
                .get(
                    &service,
                    request.headers(),
                    request.uri().query().unwrap_or_default(),
                )
                .await;
        }
        if matches!(request.uri().path(), "/v1/epics" | "/v1/epics/detail") {
            return epics::get(&service, request).await;
        }
        if let Some(route) = cleanup::Route::parse(request.uri().path()) {
            return cleanup::get(&service, request, route).await;
        }
        if let Some(agent) = request
            .uri()
            .path()
            .strip_prefix("/v1/agents/")
            .and_then(|s| s.strip_suffix("/completions"))
            .filter(|id| commands::valid(id))
        {
            return transcript::completions::get(&service, request.headers(), agent).await;
        }
        if let Some(agent) = request
            .uri()
            .path()
            .strip_prefix("/v1/agents/")
            .and_then(|s| s.strip_suffix("/models"))
            .filter(|id| commands::valid(id))
        {
            return transcript::models::get(&service, request.headers(), agent).await;
        }
        if let Some(agent) = request
            .uri()
            .path()
            .strip_prefix("/v1/agents/")
            .and_then(|s| s.strip_suffix("/context-window"))
            .filter(|id| commands::valid(id))
        {
            return transcript::completions::window(
                &service,
                request.headers(),
                agent,
                request.uri().query().unwrap_or_default(),
            )
            .await;
        }
        if let Some(agent) = request
            .uri()
            .path()
            .strip_prefix("/v1/agents/")
            .and_then(|s| s.strip_suffix("/chat"))
            .filter(|id| commands::valid(id))
        {
            return transcript::chat::get(
                &service,
                request.headers(),
                agent,
                request.uri().query().unwrap_or_default(),
            )
            .await;
        }
        if let Some(agent) = request
            .uri()
            .path()
            .strip_prefix("/v1/agents/")
            .and_then(|s| s.strip_suffix("/recovery"))
            .filter(|id| commands::valid(id))
        {
            return transcript::recovery::get(&service, request.headers(), agent).await;
        }
        let query = request.uri().query().unwrap_or_default();
        match request.uri().path() {
            path if path.starts_with("/reports/") => {
                return reports::get(service, path, request.headers()).await;
            }
            "/v1/today/source" => {
                return notes::inbox::get(&service, request.headers(), query).await;
            }
            "/v1/review/agent-comments" => {
                return review::comments::get(&service, request.headers(), query).await;
            }
            path @ ("/v1/review/agent-patch"
            | "/v1/review/diff"
            | "/v1/review/diff-context"
            | "/v1/worktree"
            | "/v1/worktree/diff") => {
                return diff::get(&service, path, query, request.headers()).await;
            }
            "/v1/health" => {
                return health::get(
                    &service,
                    request.headers(),
                    request.uri().query().unwrap_or_default(),
                )
                .await;
            }
            "/v1/usage" => {
                return usage::get(&service, request.headers(), request.uri().query()).await;
            }
            "/v1/attention" => {
                let live = url::form_urlencoded::parse(query.as_bytes())
                    .filter(|(k, v)| k == "scope" && !v.is_empty())
                    .map(|(_, v)| v)
                    .eq(["live"]);
                return crate::snapshot::http(&service, request.headers(), live).await;
            }
            "/v1/archive" => {
                return crate::snapshot::archive(&service, request.headers(), query).await;
            }
            _ => (),
        }
    }

    if request.method() == Method::POST
        && matches!(request.uri().path(), "/v1/waits" | "/v1/waits/preview")
    {
        return waits::handle(&service, feed, request).await;
    }
    if request.method() == Method::POST
        && let Some(action) = commands::Action::route(request.uri().path())
    {
        return commands::handle(&service, feed, action, request).await;
    }
    Err(StatusCode::NOT_FOUND)
}
