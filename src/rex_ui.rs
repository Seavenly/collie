//! On-demand terminal details. Each response belongs to one terminal visit.
use crate::{
    State, theme,
    ui::{chrome_button, color, controls, divider, font, form_overlay, label, terminal_for},
};
use collie::{
    backend::Target,
    worker::{
        Command,
        inspect::{Details, Recovery},
    },
};
use rune::{El, ScrollSpec, Tx, col, row, text};
use tokio::sync::oneshot;

use collie::worker::download::{Content, Request, Response, Save};
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};

pub(super) struct Cache {
    target: Target,
    epoch: u64,
    path: String,
    version: Option<String>,
    content: Display,
    size: u64,
}
enum Display {
    Text(String),
    Image(rune::Pixels),
}
struct File {
    zoom: crate::ui::image_reader::Zoom,
    path: String,
    size: u64,
    save_only: bool,
    visit: Arc<()>,
    progress: Option<Arc<AtomicU64>>,
    received: u64,
    pending: Option<oneshot::Receiver<Result<Response, String>>>,
    ready: bool,
}

pub(crate) fn preview(
    s: &mut State,
    target: &Target,
    link: &collie::terminal_screen::WebLink,
    tx: &mut Tx,
) {
    let Some(path) = link
        .file_path()
        .and_then(|p| p.into_os_string().into_string().ok())
    else {
        return;
    };
    #[cfg(target_os = "macos")]
    if collie::worker::download::is_html(&path) && crate::reports::local_files(s, &target.session) {
        s.rex_details = None;
        crate::local_html::show_web(s, link);
        tx.focus_when_shown("reload-html", tx.by_keys());
        return;
    }
    begin_file(s, target, path, None);
    download(s, tx);
}

fn begin_file(s: &mut State, target: &Target, path: String, download_size: Option<u64>) {
    s.rex_details = Some(Dialog {
        check: None,
        web: Default::default(),
        target: target.clone(),
        epoch: s.snapshot.connection_epoch,
        pending: None,
        details: None,
        error: None,
        file: Some(File {
            zoom: Default::default(),
            path,
            save_only: download_size.is_some(),
            size: download_size.unwrap_or_default(),
            visit: Arc::new(()),
            progress: None,
            received: 0,
            pending: None,
            ready: false,
        }),
    });
}

#[cfg(collie_webview)]
pub(crate) fn download_page(s: &mut State, target: &Target, path: String, size: u64, tx: &mut Tx) {
    begin_file(s, target, path, Some(size));
    pick_destination(s, tx, true);
}

fn choose_destination(s: &mut State, tx: &mut Tx) {
    pick_destination(s, tx, false);
}

fn pick_destination(s: &mut State, tx: &mut Tx, close_on_cancel: bool) {
    let Some(file) = s.rex_details.as_ref().and_then(|d| d.file.as_ref()) else {
        return;
    };
    let visit = file.visit.clone();
    let name = file.path.rsplit('/').next().unwrap_or_default();
    if matches!(name, "" | "." | "..") || name.contains('\\') {
        return;
    }
    let options = rune::FileDialogOptions {
        title: "Download file".into(),
        file_name: Some(name.to_owned()),
        ..Default::default()
    };
    tx.pick_save_file(options, move |s: &mut State, result, tx| {
        let Some(dialog) = &mut s.rex_details else {
            return;
        };
        if dialog.epoch != s.snapshot.connection_epoch
            || !dialog
                .file
                .as_ref()
                .is_some_and(|f| Arc::ptr_eq(&f.visit, &visit) && f.pending.is_none())
        {
            return;
        }
        match result {
            Ok(Some(destination)) => request_file(s, Some(destination), tx),
            Ok(None) if close_on_cancel => s.rex_details = None,
            Ok(None) => (),
            Err(error) => dialog.error = Some(format!("Could not choose a destination. {error}")),
        }
    });
}

fn download(s: &mut State, tx: &mut Tx) {
    request_file(s, None, tx);
}

fn request_file(s: &mut State, destination: Option<rune::FileHandle>, tx: &mut Tx) {
    let Some(dialog) = &s.rex_details else { return };
    let Some(file) = &dialog.file else { return };
    let target = dialog.target.clone();
    let version = s
        .rex_cache
        .as_ref()
        .filter(|c| c.target == target && c.epoch == dialog.epoch && c.path == file.path)
        .and_then(|c| c.version.clone());
    #[cfg(target_os = "android")]
    let saved = crate::ssh::private_directory().and_then(|root| {
        let id = collie::server_id::server_of(&target.session);
        Some(collie::worker::download::Saved {
            root: root.join("reading-v1"),
            server: crate::servers::reading_scope(s, id)?,
            label: crate::servers::name(s, id).unwrap_or("Rex").to_owned(),
            force: file.ready,
        })
    });
    #[cfg(not(target_os = "android"))]
    let saved = None;
    let progress = destination.as_ref().map(|_| Arc::new(AtomicU64::new(0)));
    let fresh = destination.is_some();
    let request = Request {
        webview: cfg!(collie_webview),
        save: destination
            .zip(progress.clone())
            .map(|(destination, received)| Save {
                expected_size: file.size,
                destination,
                received,
            }),
        path: file.path.clone(),
        version: if fresh || saved.is_some() || file.ready {
            None
        } else {
            version
        },
        saved: if fresh { None } else { saved },
    };
    let (reply, pending) = oneshot::channel();
    let sent = s.send(Command::Download {
        target,
        request,
        reply,
    });
    let dialog = s.rex_details.as_mut().unwrap();
    let file = dialog.file.as_mut().unwrap();
    file.ready = false;
    file.pending = sent.then_some(pending);
    file.progress = progress.filter(|_| sent);
    file.received = 0;
    if file.progress.is_some() {
        tx.wake_after(std::time::Duration::from_millis(100));
    }
    dialog.error = (!sent).then(|| "Could not reach the Rex server.".into());
    tx.focus_when_shown("rex-close", tx.by_keys());
}

use collie::worker::forward;
#[derive(Default)]
struct Web {
    link: Option<(u16, String)>,
    pending: Option<oneshot::Receiver<Result<forward::Lease, String>>>,
    port: u16,
    lease: Option<forward::Lease>,
}

pub(super) struct Preview {
    target: Target,
    remote: u16,
    lease: forward::Lease,
}

impl Preview {
    pub(crate) fn new(target: Target, remote: u16, lease: forward::Lease) -> Self {
        Self {
            target,
            remote,
            lease,
        }
    }

    fn matches(&self, target: &Target, port: u16) -> bool {
        self.target == *target && self.remote == port && self.lease.active()
    }
}

fn keep(s: &mut State, tx: &mut Tx) {
    let Some(dialog) = &mut s.rex_details else {
        return;
    };
    let Some(lease) = dialog.web.lease.take() else {
        return;
    };
    if lease.active() {
        s.kept_previews
            .push(Preview::new(dialog.target.clone(), dialog.web.port, lease));
    }
    close(s, tx);
}

fn stop(s: &mut State, local: u16) {
    s.kept_previews.retain(|p| p.lease.port != local);
}

pub(crate) fn active_previews(s: &State, touch: bool, compact: bool) -> Option<El> {
    if s.kept_previews.is_empty() {
        return None;
    }
    let mut list = col()
        .key("active-previews")
        .w_full()
        .gap(8.)
        .child(divider())
        .child(label("Web previews"));
    for preview in &s.kept_previews {
        let host = crate::servers::name(s, collie::server_id::server_of(&preview.target.session))
            .unwrap_or("Rex");
        let local = preview.lease.port;
        let height = if touch { 44. } else { 30. };
        let identity = format!("{host} · port {}", preview.remote);
        let address = col()
            .min_w(0.)
            .gap(3.)
            .child(line(&identity))
            .child(label(format!("localhost:{local}")).wrap_anywhere());
        let open = chrome_button(
            &format!("preview-open-{local}"),
            "Open",
            false,
            move |s, tx| {
                if s.kept_previews
                    .iter()
                    .any(|p| p.lease.port == local && p.lease.active())
                    && tx.open_url(&format!("http://127.0.0.1:{local}/")).is_err()
                {
                    crate::command_ui::navigation::set_feedback(
                        s,
                        "Could not open the browser.".into(),
                        tx,
                    );
                }
            },
        )
        .label(format!("Open {identity}"))
        .h(height)
        .min_w(44.)
        .border(1., color(theme::BORDER));
        let stop = controls::icon_button(
            &format!("preview-stop-{local}"),
            &format!("Stop forwarding {identity}"),
            controls::ActionIcon::Stop,
            touch,
            move |s, _| stop(s, local),
        );
        let actions = row().gap(6.);
        let card = if compact {
            col()
                .gap(6.)
                .child(address.w_full())
                .child(actions.w_full().child(open.grow(1.)).child(stop.grow(1.)))
        } else {
            row()
                .items_center()
                .gap(8.)
                .child(address.grow(1.))
                .child(actions.child(open).child(stop))
        };
        list = list.child(
            card.key(format!("preview-card-{local}"))
                .w_full()
                .padding(8.)
                .radius(6.)
                .border(1., color(theme::BORDER)),
        );
    }
    if s.kept_previews.len() > 1 {
        list = list.child(
            chrome_button("preview-stop-all", "Stop all previews", false, |s, _| {
                s.kept_previews.clear()
            })
            .w_full()
            .h(if touch { 44. } else { 30. }),
        );
    }
    Some(list)
}

fn route(url: &str) -> Option<(u16, String)> {
    let rest = url.strip_prefix("http://")?;
    let (authority, suffix) = rest.split_at(rest.find(['/', '?', '#']).unwrap_or(rest.len()));
    let (host, port) = authority.split_once(':')?;
    if !(host.eq_ignore_ascii_case("localhost") || host == "127.0.0.1")
        || !port.bytes().all(|b| b.is_ascii_digit())
        || suffix.contains('\\')
        || suffix.chars().any(char::is_control)
    {
        return None;
    }
    let port = port.parse::<u16>().ok()?;
    (port != 0).then(|| (port, suffix.to_owned()))
}

pub(crate) fn forwardable(link: &collie::terminal_screen::WebLink) -> bool {
    route(&link.url).is_some()
}

pub(crate) fn web(
    s: &mut State,
    target: &Target,
    link: &collie::terminal_screen::WebLink,
    tx: &mut Tx,
) -> bool {
    if crate::reports::local_files(s, &target.session) {
        return false;
    }
    let Some(route) = route(&link.url) else {
        return false;
    };
    inspect(s, target.clone(), Some(route), tx);
    true
}

fn start(s: &mut State, port: u16, tx: &mut Tx) {
    let Some(dialog) = &s.rex_details else { return };
    if dialog.web.pending.is_some() || dialog.web.lease.is_some() {
        return;
    }
    if let Some(existing) = s
        .kept_previews
        .iter()
        .find(|p| p.matches(&dialog.target, port))
    {
        let suffix = dialog
            .web
            .link
            .as_ref()
            .map_or("/", |(_, path)| path.as_str());
        if tx
            .open_url(&format!(
                "http://127.0.0.1:{}{}",
                existing.lease.port, suffix
            ))
            .is_err()
        {
            s.rex_details.as_mut().unwrap().error = Some("Could not open the browser.".into());
        }
        return;
    }
    let target = dialog.target.clone();
    let Ok(config) = crate::servers::config(s, collie::server_id::server_of(&target.session))
    else {
        return;
    };
    if config.host.is_empty() {
        if tx.open_url(&format!("http://127.0.0.1:{port}/")).is_err()
            && let Some(dialog) = &mut s.rex_details
        {
            dialog.error = Some("Could not open the browser.".into());
        }
        return;
    }
    let request = forward::Request { port };
    let (reply, pending) = oneshot::channel();
    if s.send(Command::Forward {
        target,
        request,
        reply,
    }) {
        let dialog = s.rex_details.as_mut().unwrap();
        dialog.error = None;
        dialog.web.port = port;
        dialog.web.pending = Some(pending);
    }
}

struct Check {
    agent: String,
    pending: Option<collie::server_api::task_cleanup::Pending<String>>,
    status: String,
}

pub(super) struct Dialog {
    check: Option<Check>,
    web: Web,
    file: Option<File>,
    target: Target,
    epoch: u64,
    pending: Option<oneshot::Receiver<Result<Details, String>>>,
    details: Option<Details>,
    error: Option<String>,
}

pub(crate) fn open(s: &mut State, tx: &mut Tx) {
    let Some(target) = s.snapshot.selected.clone() else {
        return;
    };
    inspect(s, target, None, tx);
}

fn inspect(s: &mut State, target: Target, link: Option<(u16, String)>, tx: &mut Tx) {
    let (reply, pending) = oneshot::channel();
    if !s.send(Command::Inspect {
        target: target.clone(),
        reply,
    }) {
        return;
    }
    let check = if link.is_none() {
        s.active_terminal_agent(&target)
            .filter(|a| !a.background_viewer && !a.starting)
            .map(|a| Check {
                agent: a.id.clone(),
                pending: s
                    .server_worker
                    .as_ref()
                    .and_then(|w| w.recovery_status(&a.id).ok()),
                status: String::new(),
            })
    } else {
        None
    };
    s.rex_details = Some(Dialog {
        check,
        target,
        epoch: s.snapshot.connection_epoch,
        web: Web {
            link,
            ..Default::default()
        },
        file: None,
        pending: Some(pending),
        details: None,
        error: None,
    });
    tx.focus_when_shown("rex-close", tx.by_keys());
}

pub(crate) fn close(s: &mut State, tx: &mut Tx) {
    s.rex_details = None;
    if s.rex_cache.as_ref().is_some_and(|c| c.version.is_none()) {
        s.rex_cache = None;
    }
    tx.focus_when_shown("terminal", false);
}

pub(super) fn poll(s: &mut State, tx: &mut Tx) -> bool {
    let count = s.kept_previews.len();
    s.kept_previews.retain(|p| {
        p.lease.active()
            && s.snapshot.sessions.iter().any(|session| {
                session.session_id == p.target.session
                    && session
                        .blocks
                        .iter()
                        .any(|block| block.block_id == p.target.block)
            })
    });
    if count != s.kept_previews.len() {
        return true;
    }
    if s.rex_cache
        .as_ref()
        .is_some_and(|c| c.epoch != s.snapshot.connection_epoch)
    {
        s.rex_cache = None;
    }
    let Some(dialog) = &mut s.rex_details else {
        return false;
    };
    if dialog
        .web
        .lease
        .as_ref()
        .is_some_and(|lease| !lease.active())
    {
        dialog.web.lease = None;
        dialog.error = Some("Preview disconnected. Open it again to reconnect.".into());
        return true;
    }
    if dialog.epoch != s.snapshot.connection_epoch
        || !matches!(s.snapshot.connection, collie::worker::Connection::Online(_))
        || (dialog.file.is_none()
            && dialog.web.link.is_none()
            && Some(&dialog.target) != s.snapshot.selected.as_ref())
    {
        close(s, tx);
        return true;
    }
    if let Some(check) = &mut dialog.check
        && let Some(receiver) = &check.pending
    {
        match receiver.try_recv() {
            Err(std::sync::mpsc::TryRecvError::Empty) => {
                tx.wake_after(std::time::Duration::from_millis(140))
            }
            result => {
                check.pending = None;
                check.status = result.ok().and_then(Result::ok).unwrap_or_default();
                tx.wake_after(std::time::Duration::ZERO);
                return true;
            }
        }
    }
    if let Some(pending) = &mut dialog.web.pending {
        match pending.try_recv() {
            Err(oneshot::error::TryRecvError::Empty) => return false,
            Err(_) => dialog.error = Some("Connection interrupted.".into()),
            Ok(Err(error)) => dialog.error = Some(error),
            Ok(Ok(lease)) => {
                let suffix = dialog
                    .web
                    .link
                    .as_ref()
                    .map_or("/", |(_, path)| path.as_str());
                let url = format!("http://127.0.0.1:{}{}", lease.port, suffix);
                if tx.open_url(&url).is_ok() {
                    dialog.web.lease = Some(lease)
                } else {
                    dialog.error = Some("Could not open the browser.".into());
                }
            }
        }
        dialog.web.pending = None;
        return true;
    }
    if let Some(file) = &mut dialog.file {
        let Some(pending) = &mut file.pending else {
            return false;
        };
        match pending.try_recv() {
            Err(oneshot::error::TryRecvError::Empty) => {
                if let Some(progress) = &file.progress {
                    tx.wake_after(std::time::Duration::from_millis(100));
                    let received = progress.load(Ordering::Relaxed);
                    return std::mem::replace(&mut file.received, received) != received;
                }
                return false;
            }
            Err(_) => dialog.error = Some("Transfer interrupted.".into()),
            Ok(Err(e)) => dialog.error = Some(e),
            Ok(Ok(Response::Saved(name))) => {
                close(s, tx);
                crate::command_ui::navigation::set_feedback(s, format!("Saved {name}"), tx);
                return true;
            }
            Ok(Ok(Response::SaveOnly(size))) => {
                if file.progress.is_some() {
                    dialog.error =
                        Some("File size changed. Check the new size before downloading.".into());
                }
                file.size = size;
                file.save_only = true;
            }
            Ok(Ok(Response::Html(page, size))) => {
                file.size = size;
                file.save_only = true;
                #[cfg(collie_webview)]
                {
                    let target = dialog.target.clone();
                    let path = file.path.clone();
                    if s.snapshot.selected.as_ref() != Some(&target) {
                        close(s, tx);
                        return true;
                    }
                    file.pending = None;
                    if crate::local_html::show_rex_page(s, target, &path, page, size) {
                        s.rex_details = None;
                        tx.focus_when_shown("reload-html", tx.by_keys());
                    } else if let Some(dialog) = &mut s.rex_details {
                        dialog.error = Some("Couldn’t open the HTML preview.".into());
                    }
                    return true;
                }
                #[cfg(not(collie_webview))]
                drop(page);
            }
            Ok(Ok(Response::Unchanged)) => {
                if let Some(cache) = &s.rex_cache {
                    file.size = cache.size;
                    file.ready = true;
                }
            }
            Ok(Ok(Response::Loaded(version, data, size))) => {
                file.size = size;
                let content = match data {
                    Content::Text(text) => Display::Text(text),
                    Content::Image {
                        width,
                        height,
                        rgba,
                    } => Display::Image(rune::Pixels::from_rgba(width, height, rgba)),
                };
                s.rex_cache = Some(Cache {
                    target: dialog.target.clone(),
                    epoch: dialog.epoch,
                    path: file.path.clone(),
                    version,
                    content,
                    size,
                });
                file.ready = true;
            }
        }
        if file.progress.take().is_some() && dialog.error.is_some() {
            file.save_only = true;
        }
        file.pending = None;
        return true;
    }
    let Some(pending) = &mut dialog.pending else {
        return false;
    };
    match pending.try_recv() {
        Err(oneshot::error::TryRecvError::Empty) => return false,
        Err(_) => dialog.error = Some("Connection interrupted.".into()),
        Ok(Err(error)) => dialog.error = Some(error),
        Ok(Ok(details)) => dialog.details = Some(details),
    }
    dialog.pending = None;
    true
}

fn file_size(bytes: u64) -> String {
    match bytes {
        0..=1023 => format!("{bytes} bytes"),
        1024..=1048575 => format!("{:.1} KiB", bytes as f64 / 1024.),
        _ => format!("{:.1} MiB", bytes as f64 / 1048576.),
    }
}

fn line(value: impl Into<String>) -> El {
    text(value.into())
        .font(font(13., 450.))
        .color(color(theme::TEXT))
        .wrap_anywhere()
        .w_full()
}
fn document_link(s: &mut State, url: &str, tx: &mut Tx) {
    use collie::terminal_screen::WebLink;
    let Some(dialog) = &mut s.rex_details else {
        return;
    };
    if url.starts_with("https://") || url.starts_with("http://") {
        dialog.error = tx.open_url(url).err().map(|error| error.to_string());
        return;
    }
    let Some(file) = &dialog.file else { return };
    let link = WebLink::parse(url).filter(WebLink::is_file).or_else(|| {
        let relative = url.split(['?', '#']).next()?;
        if relative.is_empty() || relative.contains(':') || relative.starts_with("//") {
            return None;
        }
        let path = percent_encoding::percent_decode_str(relative)
            .decode_utf8()
            .ok()?;
        WebLink::file(
            &std::path::Path::new(&file.path)
                .parent()?
                .join(path.as_ref()),
        )
    });
    if let Some(link) = link {
        let target = dialog.target.clone();
        preview(s, &target, &link, tx);
    } else {
        dialog.error = Some("This link cannot be opened in Preview.".into());
    }
}

/// The title, toolbar and contents of a loaded file, for either frame.
fn reader(
    chat: bool,
    zoom: &crate::ui::image_reader::Zoom,
    cache: &Cache,
    host: &str,
    touch: bool,
) -> (String, El, El) {
    let path = std::path::Path::new(&cache.path);
    let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(&cache.path);
    let title = format!("{host} · {} · {}", cache.path, file_size(cache.size));
    let toolbar = row()
        .w_full()
        .items_center()
        .px(8.)
        .py(2.)
        .gap(4.)
        .child(
            text(name.to_owned())
                .font(font(14., 600.))
                .color(color(theme::TEXT))
                .grow(1.)
                .min_w(0.)
                .truncate()
                .help(&title),
        )
        .children(match &cache.content {
            Display::Image(pixels) if chat => Some(crate::chat::markup::edit_button(
                pixels,
                Some(cache.path.clone()),
                touch,
            )),
            _ => None,
        })
        .child(controls::icon_button(
            "rex-refresh-file",
            "Refresh",
            controls::ActionIcon::Refresh,
            touch,
            download,
        ))
        .child(controls::icon_button(
            "rex-save",
            "Download",
            controls::ActionIcon::Download,
            touch,
            choose_destination,
        ))
        .child(controls::close_button("rex-close", touch, close).press_on_return());
    let area = col().key("rex-scroll").w_full().grow(1.).min_h(0.);
    let content = match &cache.content {
        Display::Image(pixels) => crate::ui::image_reader::view(area, pixels, name, zoom, |s| {
            Some(&mut s.rex_details.as_mut()?.file.as_mut()?.zoom)
        }),
        Display::Text(source) => {
            let markdown = path
                .extension()
                .and_then(|ext| ext.to_str())
                .is_some_and(|ext| {
                    ["md", "markdown", "mdown", "mkd"]
                        .iter()
                        .any(|s| ext.eq_ignore_ascii_case(s))
                });
            let document = if source.trim().is_empty() {
                label("Empty file")
            } else if markdown {
                crate::ui::markdown::document(source.as_str())
                    .html_as_text(true)
                    .on_link_tx(document_link)
                    .render(&crate::ui::markdown::style(font(14., 400.).lh(21.)))
            } else {
                line(source).font(font(13., 450.).mono()).selectable(true)
            };
            // Prose keeps Chat's reading width. Source keeps its own lines.
            let document = col()
                .key("rex-document")
                .w_full()
                .min_w(0.)
                .padding(14.)
                .child(document);
            let document = if markdown {
                document.max_w(crate::chat::COLUMN_WIDTH)
            } else {
                document
            };
            area.scroll(ScrollSpec {
                stick_bottom: false,
            })
            .child(col().w_full().min_w(0.).items_center().child(document))
        }
    };
    (title, toolbar, content)
}

/// A full-window reader. Its toolbar starts after the macOS window buttons,
/// `titlebar` points from the leading edge (0 elsewhere and in full screen).
pub(crate) fn reader_frame(
    bounds @ [_, _, w, h]: [f32; 4], titlebar: f32, title: String, toolbar: El, content: El,
    error: Option<&str>, close: fn(&mut State, &mut Tx),
) -> El {
    let toolbar = if titlebar > 0. {
        row().w_full().items_center().child(rune::el().w(titlebar).shrink_by(0.)).child(toolbar.grow(1.).min_w(0.))
    } else {
        toolbar
    };
    form_overlay("rex-overlay", bounds).child(
        controls::dialog("rex-reader", title, theme::PANEL)
            .modal_tx(true, close)
            .size(w, h)
            .radius(0.)
            .border(0., color(theme::BORDER))
            .child(toolbar)
            .child(divider())
            .children(error.map(|e| line(e).color(color(theme::ERROR_TEXT))))
            .child(content),
    )
}

struct Loaded<'a> {
    dialog: &'a Dialog,
    file: &'a File,
    cache: &'a Cache,
}

fn loaded(s: &State) -> Option<Loaded<'_>> {
    let dialog = s.rex_details.as_ref()?;
    let file = dialog.file.as_ref()?;
    let cache = s.rex_cache.as_ref().filter(|c| {
        c.path == file.path && c.target == dialog.target && c.epoch == dialog.epoch
    })?;
    (file.ready && !file.save_only && file.progress.is_none())
        .then_some(Loaded { dialog, file, cache })
}

fn host(s: &State, target: &Target) -> String {
    crate::servers::config(s, collie::server_id::server_of(&target.session))
        .ok()
        .map(|c| c.host)
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| "Local Rex".into())
}

/// On the Flock page a loaded file takes the middle column, as a report does,
/// so the sidebar and side panel stay in view and usable. Other pages keep the overlay.
fn column_file(s: &State) -> Option<Loaded<'_>> {
    loaded(s).filter(|_| !(s.review.open || s.today.open || s.trails.open || s.epic.open))
}

/// The column shows the file while its terminal is selected. Another task's column
/// shows that task, and the file returns with its own.
pub(crate) fn in_column(s: &State) -> bool {
    column_file(s).is_some_and(|f| s.snapshot.selected.as_ref() == Some(&f.dialog.target))
}

/// Whether a Rex dialog or overlay holds the window. A file in the column does not.
pub(crate) fn modal(s: &State) -> bool {
    s.rex_details.is_some() && column_file(s).is_none()
}

pub(crate) fn column(s: &State, touch: bool) -> Option<El> {
    let Loaded { dialog, file, cache } = column_file(s).filter(|_| in_column(s))?;
    let chat = crate::chat::active(s) && s.snapshot.selected.as_ref() == Some(&dialog.target);
    let (title, toolbar, content) = reader(chat, &file.zoom, cache, &host(s, &dialog.target), touch);
    Some(
        col()
            .key("rex-reader")
            .role("dialog")
            .label(&title)
            .w_full()
            .grow(1.)
            .min_w(0.)
            .min_h(0.)
            .fill(color(theme::PANEL))
            .child(toolbar)
            .child(divider())
            .children(dialog.error.as_deref().map(|e| line(e).color(color(theme::ERROR_TEXT))))
            .child(content),
    )
}

pub(super) fn view(s: &State, bounds @ [_, _, w, h]: [f32; 4], touch: bool, titlebar: f32) -> Option<El> {
    let dialog = s.rex_details.as_ref()?;
    let target = &dialog.target;
    let height = if touch || s.compact_layout { 44. } else { 30. };
    let title = if dialog.web.link.is_some() {
        "Web preview"
    } else if dialog
        .file
        .as_ref()
        .is_some_and(|f| f.save_only || f.progress.is_some())
    {
        "Download file"
    } else if dialog.file.is_some() {
        "File preview"
    } else {
        "Terminal details"
    };
    let mut body = col().w_full().padding(16.).gap(9.);
    let host = host(s, target);
    if column_file(s).is_some() {
        return None;
    }
    if let Some(Loaded { file, cache, .. }) = loaded(s) {
        let chat = crate::chat::visible(s) && s.snapshot.selected.as_ref() == Some(target);
        let (title, toolbar, content) = reader(chat, &file.zoom, cache, &host, touch);
        let error = dialog.error.as_deref();
        return Some(reader_frame(bounds, titlebar, title, toolbar, content, error, close));
    }
    body = body.child(label(host).wrap_anywhere());
    if let Some((port, suffix)) = &dialog.web.link {
        let path = suffix.split(['?', '#']).next().unwrap_or_default();
        body = body.child(line(format!("localhost:{port}{path}")));
    }
    if let Some(file) = &dialog.file {
        body = body.child(line(&file.path).selectable(true));
        let save =
            || crate::ui::primary_button("rex-save", "Download", choose_destination).h(height);
        if file.progress.is_some() {
            let fraction = file.received as f32 / file.size.max(1) as f32;
            body = body
                .child(line(format!(
                    "{} of {}",
                    file_size(file.received),
                    file_size(file.size)
                )))
                .child(controls::progress_track(fraction, color(theme::LINK)).w_full());
        } else if file.save_only {
            body = body.child(line(file_size(file.size))).child(save());
        } else {
            body = body.child(line(dialog.error.as_deref().unwrap_or("Checking file…")));
        }
        if (file.save_only || file.ready)
            && let Some(error) = &dialog.error
        {
            body = body.child(line(error).color(color(theme::ERROR_TEXT)));
        }
    } else if let Some(info) = &dialog.details {
        if dialog.web.link.is_none() {
            let owner = if s.snapshot.terminal_owned_elsewhere {
                format!(
                    "Size controlled by {}",
                    info.owner.as_deref().unwrap_or("another client")
                )
            } else if s.snapshot.interactive {
                "Size controlled here".into()
            } else {
                "Automatic sizing".into()
            };
            body = body.child(line(owner));
            if s.snapshot.terminal_owned_elsewhere {
                let target = target.clone();
                body = body.child(
                    chrome_button("rex-resize", "Resize here", false, move |s, tx| {
                        close(s, tx);
                        crate::command_ui::terminal_tools::resize_here(s, &target, tx);
                    })
                    .h(height),
                );
            }
            if let Some(block) = terminal_for(s, target) {
                for status in block.statuses.iter().filter(|st| {
                    st.state == "blocked"
                        && !crate::command_ui::resolved(st, s.active_terminal_agent(target))
                }) {
                    body = body.child(line(crate::command_ui::waiting_label(&status.kind)));
                    if !status.msg.is_empty() {
                        body = body.child(label(&status.msg).wrap_anywhere());
                    }
                }
            }
            body = body.child(divider()).child(label("Recovery"));
            if let Some(agent) = s.active_terminal_agent(target) {
                let provider = agent.provider.name();
                let check = dialog.check.as_ref().filter(|c| c.agent == agent.id);
                let message = match check {
                    _ if agent.background_viewer => {
                        "This viewer belongs to a background job.".into()
                    }
                    _ if agent.starting => "Waiting for the agent to start.".into(),
                    Some(c) if c.pending.is_some() => {
                        format!("Checking the {provider} transcript…")
                    }
                    Some(c) if c.status == "verified" => format!(
                        "{provider} transcript verified. After archiving, reopen this conversation from Archive."
                    ),
                    Some(c) if c.status == "folder_missing" => {
                        "Transcript found. Restore the working folder before resuming.".into()
                    }
                    Some(c) if c.status == "missing" => {
                        format!("No matching {provider} transcript found. Keep this terminal open.")
                    }
                    _ => "Collie Server could not verify this conversation. Check before closing.".into(),
                };
                body = body.child(line(message));
            }
            body = body.child(line(match info.recovery {
                Recovery::Unknown => "Rex recovery information unavailable.",
                Recovery::Empty => "Rex has no program saved for restart.",
                Recovery::Untrusted => "Rex has no trusted restart selected.",
                Recovery::Trusted => {
                    "Rex has a trusted restart command. It may start a fresh conversation."
                }
            }));
        }
        body = body.child(divider()).child(label("Local servers"));
        match &info.ports {
            None => body = body.child(line("Port discovery unavailable.")),
            Some(ports) if ports.is_empty() => {
                body = body.child(line("No local servers found. Refresh after starting one."))
            }
            Some(ports) => {
                if let Some(error) = &dialog.error {
                    body = body.child(line(error));
                }
                if let Some(lease) = &dialog.web.lease {
                    body = body.child(line(format!(
                        "Forwarding on 127.0.0.1:{}. Other apps on this device can reach it. Manage kept previews in Servers.",
                        lease.port
                    ))).child(chrome_button("rex-keep","Keep open",false,keep).h(height));
                } else if dialog.web.pending.is_some() {
                    body = body.child(line("Opening a private SSH connection…"));
                } else {
                    if let Some((port, _)) = &dialog.web.link
                        && !ports.iter().any(|item| item.port == *port)
                    {
                        body=body.child(line(format!("Port {port} is not listed for this terminal. Refresh after the server starts.")));
                    }
                    for item in ports.iter().filter(|item| {
                        dialog
                            .web
                            .link
                            .as_ref()
                            .is_none_or(|(p, _)| *p == item.port)
                    }) {
                        let port = item.port;
                        let name = if item.process.is_empty() {
                            "TCP listener"
                        } else {
                            &item.process
                        };
                        let active = s.kept_previews.iter().find(|p| p.matches(target, port));
                        body = body
                            .child(line(format!("{name} · 127.0.0.1:{port}")))
                            .child(
                                chrome_button(
                                    &format!("rex-forward-{port}"),
                                    if active.is_some() {
                                        "Reopen in browser"
                                    } else {
                                        "Open in browser"
                                    },
                                    false,
                                    move |s, tx| start(s, port, tx),
                                )
                                .h(height),
                            );
                        if let Some(active) = active {
                            let local = active.lease.port;
                            body = body.child(
                                chrome_button(
                                    &format!("rex-stop-{port}"),
                                    "Stop preview",
                                    false,
                                    move |s, _| stop(s, local),
                                )
                                .h(height),
                            );
                        }
                    }
                    body = body.child(
                        label(if crate::reports::local_files(s, &target.session) {
                            "Only open HTTP services you trust."
                        } else {
                            "Open trusted HTTP services only. Kept previews stay available until stopped or disconnected."
                        })
                        .wrap(),
                    );
                }
            }
        }
    } else {
        body = body.child(line(dialog.error.as_deref().unwrap_or("Checking Rex…")));
    }
    Some(
        form_overlay("rex-overlay", bounds).child(
            crate::ui::controls::dialog("rex-dialog", title, theme::PANEL)
                .modal_tx(true, close)
                .w((w - 24.).clamp(0., 520.))
                .max_h((h - 24.).clamp(0., 610.))
                .child(
                    row()
                        .w_full()
                        .items_center()
                        .padding(10.)
                        .gap(6.)
                        .child(
                            text(title)
                                .font(font(16., 600.))
                                .color(color(theme::TEXT))
                                .grow(1.)
                                .min_w(0.)
                                .wrap(),
                        )
                        .child(
                            if dialog.web.lease.is_some() {
                                controls::icon_button(
                                    "rex-close",
                                    "Stop forwarding",
                                    controls::ActionIcon::Stop,
                                    touch,
                                    close,
                                )
                            } else {
                                controls::close_button("rex-close", touch, close)
                            }
                            .press_on_return(),
                        ),
                )
                .child(divider())
                .child(
                    col()
                        .key("rex-scroll")
                        .w_full()
                        .shrink()
                        .min_h(0.)
                        .scroll(ScrollSpec {
                            stick_bottom: false,
                        })
                        .child(body),
                )
                .children(
                    (dialog.file.is_none()
                        && dialog.pending.is_none()
                        && dialog.web.pending.is_none()
                        && dialog.web.lease.is_none())
                    .then(|| {
                        chrome_button("rex-refresh", "Refresh", false, |s, tx| {
                            if let Some(d) = &s.rex_details {
                                inspect(s, d.target.clone(), d.web.link.clone(), tx)
                            }
                        })
                        .h(height)
                    }),
                ),
        ),
    )
}

#[test]
fn only_explicit_loopback_http_is_forwarded() {
    assert_eq!(
        route("http://localhost:3000/a?b=c#d"),
        Some((3000, "/a?b=c#d".into()))
    );
    for url in [
        "http://localhost:0",
        "http://localhost:65536",
        "http://localhost:8080@other",
        "http://other:80",
        "https://localhost:8080",
        "http://localhost:30\\other",
    ] {
        assert!(route(url).is_none())
    }
}

#[cfg(feature = "desktop")]
pub(super) fn image_transform(s: &State) -> Option<(f32, [f32; 2])> {
    Some(s.rex_details.as_ref()?.file.as_ref()?.zoom.transform())
}

#[cfg(feature = "desktop")]
/// The message the open preview shows in place of its contents, if any.
pub(super) fn preview_error(s: &State) -> Option<&str> {
    s.rex_details.as_ref()?.error.as_deref()
}

pub(super) fn file_loaded(s: &State) -> bool {
    s.rex_details
        .as_ref()
        .and_then(|d| d.file.as_ref())
        .is_some_and(|f| f.ready)
}

#[cfg(feature = "desktop")]
pub(super) fn inspected(s: &State) -> bool {
    s.rex_details.as_ref().is_some_and(|d| d.details.is_some())
}

#[cfg(feature = "desktop")]
pub(super) fn download_offered(s: &State) -> bool {
    s.rex_details
        .as_ref()
        .and_then(|d| d.file.as_ref())
        .is_some_and(|f| f.save_only && f.pending.is_none())
}
