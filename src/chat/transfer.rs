//! Shares and second opinions always end in an editable draft. The selected
//! server, owner and terminal are checked again after asynchronous uploads.
use super::*;
use crate::{
    image_processing::{self, Thumbnail},
    theme,
    ui::{self, chrome_button, color, controls, type_scale},
};
use collie::server_id::server_of;
use rune::{El, col, row, text};
use std::sync::{Arc, mpsc};

pub(crate) struct File {
    pub name: String,
    pub bytes: Arc<[u8]>,
}

type Uploaded = Vec<(String, Option<Thumbnail>)>;
#[derive(Default)]
pub(crate) struct Transfer {
    pub body: String,
    pub files: Vec<File>,
    source: Option<server_api::Agent>,
    pending: Option<(String, server_api::Agent, mpsc::Receiver<Result<Uploaded, String>>)>,
    pub error: Option<String>,
}

pub(super) fn opinion(s: &mut State, source: server_api::Agent, excerpt: &str, tx: &mut Tx) {
    let quote = excerpt
        .lines()
        .map(|l| format!("> {l}"))
        .collect::<Vec<_>>()
        .join("\n");
    let reference = command_ui::session_ref::text(s, &source);
    s.chat_transfer = Some(Transfer {
        source: Some(source),
        body: format!(
            "Please give me an independent second opinion on this excerpt. Check the assumptions and risks without modifying files.\n\n{reference}\n\n{quote}"
        ),
        ..Default::default()
    });
    tx.clear_text_selection();
    tx.focus_when_shown("chat-destinations", false);
}

fn valid(s: &State, a: &server_api::Agent) -> bool {
    !a.starting
        && !a.background_viewer
        && a.archived_at.is_none()
        && s.active_terminal_agent(&a.target)
            .is_some_and(|b| b.id == a.id)
        && ui::terminal_for(s, &a.target).is_some()
        && s.chat_transfer.as_ref().is_some_and(|t| {
            t.source.as_ref().is_none_or(|src| {
                src.id != a.id
                    && server_of(&src.id) == server_of(&a.id)
                    && reader(s).is_some_and(|r| r.id == src.id)
            })
        })
}

fn append(s: &mut State, a: &server_api::Agent, files: Uploaded, tx: &mut Tx) {
    if !valid(s, a) {
        return;
    }
    let target = a.target.clone();
    visits::save(s, None);
    command_ui::navigation::command(s, tx);
    s.open_terminal(&target, tx);
    if !agent(s).is_some_and(|b| b.id == a.id) {
        s.chat_transfer.as_mut().unwrap().error =
            Some("Couldn’t open that task. Choose a connected task.".into());
        return;
    }
    s.hide_report();
    visits::open(s, a.clone(), true, false, tx);
    let t = s.chat_transfer.take().unwrap();
    let draft = s.compact_drafts.entry(target.clone()).or_default();
    if !t.body.is_empty() {
        let sep = if draft.text.is_empty() { "" } else { "\n\n" };
        *draft = TextEdit::new(format!("{}{sep}{}", draft.text, t.body));
    }
    for (path, thumb) in files {
        let pixels = thumb.map(|(w, h, rgba)| rune::Pixels::from_rgba(w, h, rgba));
        s.compact_images
            .entry(target.clone())
            .or_default()
            .push(Attachment { path, pixels });
    }
    terminal::composer::draft_changed(s, false, &target);
    tx.focus_when_shown("compact-terminal-input", false);
    tx.announce("Added to draft", rune::LiveRegion::Polite);
}

fn choose(s: &mut State, a: &server_api::Agent, tx: &mut Tx) {
    if !valid(s, a) {
        return;
    }
    let scope = s.command.chat_scope();
    let t = s.chat_transfer.as_mut().unwrap();
    if t.pending.is_some() {
        return;
    }
    if t.files.is_empty() {
        append(s, a, vec![], tx);
        return;
    }
    let Some(w) = &s.server_worker else {
        t.error = Some("Connect to the destination server first.".into());
        return;
    };
    let destination = w.image_destination();
    let files: Vec<_> = t
        .files
        .iter()
        .map(|f| (f.name.clone(), f.bytes.clone()))
        .collect();
    let target = a.target.clone();
    let (send, recv) = mpsc::channel();
    t.pending = Some((scope, a.clone(), recv));
    t.error = None;
    std::thread::spawn(move || {
        let upload = || -> anyhow::Result<Uploaded> {
            let mut results = vec![];
            for (name, bytes) in files {
                if matches!(
                    image::guess_format(&bytes),
                    Ok(image::ImageFormat::Png | image::ImageFormat::Jpeg)
                ) {
                    let (png, thumb) = image_processing::prepare_attachment(&bytes)?;
                    results.push((destination.save(&target, &png)?, Some(thumb)));
                } else {
                    results.push((destination.save_file(&target, &name, &bytes)?, None));
                }
            }
            Ok(results)
        };
        let _ = send.send(upload().map_err(|e| format!("Couldn’t add the files. {e}")));
    });
    tx.wake_after(Duration::from_millis(80));
}

pub(crate) fn poll(s: &mut State, tx: &mut Tx) -> bool {
    #[cfg(all(target_os = "android", collie_webview))]
    if s.chat_transfer.is_none()
        && let Some(t) = incoming().lock().unwrap().pop_front()
    {
        s.chat_transfer = Some(t);
        tx.focus_when_shown("chat-destinations", false);
        return true;
    }
    let Some(t) = s.chat_transfer.as_mut() else {
        return false;
    };
    let Some((scope, a, rx)) = t.pending.take() else {
        return false;
    };
    match rx.try_recv() {
        Err(TryRecvError::Empty) => {
            t.pending = Some((scope, a, rx));
            tx.wake_after(Duration::from_millis(100));
            return false;
        }
        Ok(Err(e)) => t.error = Some(e),
        Err(_) => t.error = Some("Transfer interrupted. Try again.".into()),
        Ok(Ok(files)) => {
            if scope == s.command.chat_scope() && valid(s, &a) {
                append(s, &a, files, tx);
            } else {
                s.chat_transfer.as_mut().unwrap().error =
                    Some("Task changed. Choose the destination again.".into());
            }
        }
    }
    true
}

pub(crate) fn close(s: &mut State, tx: &mut Tx) {
    s.chat_transfer = None;
    tx.focus_when_shown(LOG, false);
}

pub(crate) fn view(s: &State, bounds: [f32; 4], touch: bool) -> Option<El> {
    let t = s.chat_transfer.as_ref()?;
    let h = controls::target_size(touch, 34.);
    let mut list = col()
        .key("chat-destinations")
        .focusable(true)
        .scroll(rune::ScrollSpec {
            stick_bottom: false,
        })
        .w_full()
        .min_h(0.)
        .gap(6.);
    if !t.body.is_empty() {
        let sample = if t.source.is_some() {
            t.body
                .split_once("\n\n> ")
                .map_or(t.body.as_str(), |(_, excerpt)| excerpt)
        } else {
            &t.body
        };
        let mut preview: String = sample.chars().take(180).collect();
        if preview.len() < sample.len() {
            preview.push('…');
        }
        list = list.child(ui::label(preview).wrap_anywhere());
    }
    for (i, f) in t.files.iter().enumerate() {
        list = list.child(
            row()
                .w_full()
                .items_center()
                .child(ui::label(&f.name).grow(1.).min_w(0.).truncate())
                .child(
                    controls::icon_button(
                        &format!("share-remove/{i}"),
                        "Remove file",
                        controls::ActionIcon::Close,
                        touch,
                        move |s, _| {
                            if let Some(t) = &mut s.chat_transfer
                                && i < t.files.len()
                            {
                                t.files.remove(i);
                            }
                        },
                    )
                    .disabled(t.pending.is_some()),
                ),
        );
    }
    if let Some(error) = &t.error {
        list = list.child(
            text(error)
                .font(type_scale::body())
                .color(color(theme::ERROR_TEXT))
                .wrap(),
        );
    }
    if t.pending.is_some() {
        list = list.child(ui::label("Uploading to the selected task…"));
    } else if !t.body.is_empty() || !t.files.is_empty() {
        if let Some(src) = &t.source {
            let target = src.target.clone();
            let provider = match src.provider {
                server_api::Provider::Codex => server_api::Provider::Claude,
                server_api::Provider::Claude => server_api::Provider::Codex,
            };
            list = list.child(
                chrome_button(
                    "chat-new-opinion",
                    &format!("New {} task", provider.name()),
                    false,
                    move |s, tx| {
                        if s.launch.open
                            || !s
                                .chat_transfer
                                .as_ref()
                                .and_then(|t| t.source.as_ref())
                                .is_some_and(|a| reader(s).is_some_and(|r| r.id == a.id))
                        {
                            return;
                        }
                        let t = s.chat_transfer.take().unwrap();
                        let archived = s.chat.as_ref().is_some_and(|c| c.archive);
                        if archived {
                            visits::close_archive(s, tx);
                        }
                        s.begin_launch_from(Some(&target), tx);
                        if archived {
                            s.launch.session = None;
                            s.launch.cwd = TextEdit::new(t.source.as_ref().unwrap().cwd.clone());
                        }
                        s.launch.provider = provider;
                        s.launch.prompt = TextEdit::new(t.body);
                    },
                )
                .w_full()
                .h(h),
            );
        }
        let mut count = 0;
        for a in s.attention.agents.iter().filter(|a| valid(s, a)) {
            count += 1;
            let dest = a.clone();
            let name = crate::servers::label(s, &a.target).unwrap_or("Local");
            let title = format!("{} · {} · {}", a.provider.name(), name, a.title);
            list = list.child(
                chrome_button(
                    &format!("chat-destination/{}", a.id),
                    "",
                    false,
                    move |s, tx| choose(s, &dest, tx),
                )
                .label(&title)
                .w_full()
                .min_w(0.)
                .min_h(h)
                .py(6.)
                .child(
                    text(title)
                        .font(type_scale::body())
                        .color(color(theme::TEXT))
                        .wrap_anywhere()
                        .grow(1.)
                        .min_w(0.),
                ),
            );
        }
        if count == 0 && t.source.is_none() {
            list = list.child(
                ui::label("Open a connected Claude or Codex task to receive this share.").wrap(),
            );
        }
    }
    Some(
        ui::form_overlay("chat-transfer", bounds).padding(8.).child(
            controls::dialog("chat-transfer-dialog", "Choose a destination", theme::PANEL)
                .modal_tx(true, close)
                .w_full()
                .max_w(480.)
                .max_h((bounds[3] - 16.).max(32.))
                .min_h(0.)
                .radius(8.)
                .fill(color(theme::PANEL))
                .padding(10.)
                .gap(8.)
                .child(
                    row()
                        .w_full()
                        .items_center()
                        .child(
                            text(if t.source.is_some() {
                                "Ask another agent"
                            } else {
                                "Add to draft"
                            })
                            .font(type_scale::section())
                            .color(color(theme::TEXT))
                            .grow(1.)
                            .min_w(0.)
                            .truncate(),
                        )
                        .child(controls::close_button("chat-transfer-close", touch, close)),
                )
                .child(list),
        ),
    )
}

#[cfg(all(target_os = "android", collie_webview))]
pub(crate) fn incoming() -> &'static std::sync::Mutex<std::collections::VecDeque<Transfer>> {
    static INBOX: std::sync::Mutex<std::collections::VecDeque<Transfer>> =
        std::sync::Mutex::new(std::collections::VecDeque::new());
    &INBOX
}
