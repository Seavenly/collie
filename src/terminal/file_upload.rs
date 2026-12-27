use crate::{State, command_ui::navigation};
use collie::{
    backend::Target,
    worker::{Command, UploadStatus},
};
use rune::{FileDialogOptions, FileHandle, Tx};
use tokio::sync::watch;

use super::{TerminalVisit, input_target};

#[derive(Default)]
pub(crate) struct Upload {
    target: Option<Target>,
    count: usize,
    pending: Option<watch::Receiver<UploadStatus>>,
}

pub(super) fn pending_for(s: &State, target: &Target) -> bool {
    s.file_upload.target.as_ref() == Some(target)
}

pub(crate) fn uploading(s: &State) -> bool {
    s.file_upload.pending.is_some()
}

pub(crate) fn pick(s: &mut State, tx: &mut Tx) {
    super::picker_from_draft(s, tx);
    if uploading(s) {
        navigation::set_feedback(s, "A file is already being uploaded to Rex.".into(), tx);
        return;
    }
    let Some(target) = input_target(s) else {
        navigation::set_feedback(s, "Wait for the terminal to connect before attaching a file.".into(), tx);
        return;
    };
    let visit = TerminalVisit::capture(s, target.clone());
    tx.pick_file(
        FileDialogOptions::new(),
        move |s: &mut State, result, tx| {
            if !visit.current(s) || uploading(s) {
                return;
            }
            let file = match result {
                Ok(Some(file)) => file,
                Ok(None) => return,
                Err(error) => {
                    navigation::set_feedback(
                        s,
                        format!("Could not open the file picker. {error}"),
                        tx,
                    );
                    return;
                }
            };
            upload(s, target, file, tx);
        },
    );
}

pub(super) fn upload(s: &mut State, target: Target, file: FileHandle, tx: &mut Tx) -> bool {
    upload_files(s, target, vec![file], tx)
}

pub(super) fn upload_files(s: &mut State, target: Target, files: Vec<FileHandle>, tx: &mut Tx) -> bool {
    let (reply, pending) = watch::channel(UploadStatus::Preparing);
    let count = files.len();
    if !s.send(Command::UploadFile {
        target: target.clone(),
        selection: s.snapshot.selection_ack,
        files,
        reply,
    }) {
        return false;
    }
    begin(s, target, count, pending);
    if tx.focused() != Some("compact-terminal-input") {
        tx.focus_when_shown("terminal", false);
    }
    true
}

fn begin(s: &mut State, target: Target, count: usize, pending: watch::Receiver<UploadStatus>) {
    navigation::clear_upload_receipt(s);
    s.file_upload = Upload { target: Some(target), count, pending: Some(pending) };
}

pub(crate) fn overlay(s: &State, width: f32) -> Option<rune::El> {
    if !crate::ui::command_terminal_visible(s) || !pending_for(s, s.snapshot.selected.as_ref()?) {
        return None;
    }
    let pending = s.file_upload.pending.as_ref()?;
    let (message, progress) = match *pending.borrow() {
        UploadStatus::Preparing => ("Preparing file…".into(), None),
        UploadStatus::Sending { sent, total } => {
            let size = crate::command_ui::traffic::amount(total);
            let destination = if width < 256. { "File" } else { "Sending to Rex" };
            let sent = sent.min(total);
            let total = total.max(1);
            let percent = sent.saturating_mul(100) / total;
            (format!("{destination} · {percent}% of {size}"), Some(sent as f32 / total as f32))
        }
        UploadStatus::Confirming => {
            let message = if width < 256. { "Waiting for Rex…" } else { "Waiting for Rex to confirm the file…" };
            (message.into(), None)
        }
        UploadStatus::Finished(_) => return None,
    };
    Some(navigation::overlay_message(&message).w(240.).py(5.).gap(5.).children(progress.map(|fraction| {
        crate::ui::controls::progress_track(fraction, crate::ui::color(crate::theme::ACCENT))
            .key("upload-progress").w_full()
    })))
}

pub(crate) fn poll(s: &mut State, tx: &mut Tx) -> bool {
    let Some(pending) = &mut s.file_upload.pending else {
        return false;
    };
    // A final value can still be unread after the worker drops its sender.
    let closed = match pending.has_changed() {
        Ok(false) => return false,
        Ok(true) => false,
        Err(_) => true,
    };
    let result = match pending.borrow_and_update().clone() {
        UploadStatus::Finished(result) => result,
        _ if closed => Err("The upload stopped before Rex confirmed the file.".into()),
        _ => return true,
    };
    let original = s.file_upload.target.take();
    s.file_upload.pending = None;
    let destination = original.as_ref()
        .map(|target| navigation::upload_destination(s, target))
        .unwrap_or_else(|| "the original terminal".into());
    match result {
        Ok(()) => navigation::confirm_upload(s, &destination, s.file_upload.count, tx),
        Err(error) => {
            s.notice = format!("Upload to {destination} failed. {error}");
            tx.announce(&s.notice, rune::LiveRegion::Polite);
        }
    }
    true
}

#[cfg(feature = "desktop")]
pub(crate) fn fixture(s: &mut State) -> watch::Sender<UploadStatus> {
    let (sender, pending) = watch::channel(UploadStatus::Preparing);
    begin(s, s.snapshot.selected.clone().expect("Selected upload fixture"), 1, pending);
    sender
}

#[test]
fn upload_blocks_only_its_own_composer_until_acknowledged() {
    use super::composer::attaching;
    let mut rt = rune::Runtime::new(
        crate::init(),
        |_, _| rune::el(),
        (390., 680.),
        rune::Env::new(true, 1.),
    );
    let target = Target {
        session: "test".into(),
        block: "block".into(),
    };
    let other = Target {
        session: "other".into(),
        ..target.clone()
    };
    rt.update(|s, tx| {
        let (reply, pending) = watch::channel(UploadStatus::Preparing);
        s.file_upload.target = Some(target.clone());
        s.file_upload.pending = Some(pending);
        assert!(attaching(s, &target));
        assert!(!attaching(s, &other));
        reply.send(UploadStatus::Finished(Ok(()))).unwrap();
        drop(reply);
        assert!(poll(s, tx));
        assert!(!attaching(s, &target));
        let (reply, pending) = watch::channel(UploadStatus::Preparing);
        s.file_upload.target = Some(target.clone());
        s.file_upload.pending = Some(pending);
        drop(reply);
        assert!(poll(s, tx));
        assert!(!attaching(s, &target) && s.notice.contains("before Rex confirmed"));
    });
}
