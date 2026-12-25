use super::*;
use crate::{
    theme,
    ui::{self, chrome_button, color, controls, type_scale},
};
use collie::worker::download::Content;
use rune::{El, col, row, text};

#[derive(Default)]
pub(super) struct Preview {
    report: Option<hq::Report>,
    pending: Option<hq::chat::Pending<hq::chat::report::Teaser>>,
    teaser: Option<hq::chat::report::Teaser>,
    figure: Option<hq::chat::Pending<Content>>,
    pixels: Option<rune::Pixels>,
    failed: bool,
}

pub(super) fn poll(s: &mut State, tx: &mut Tx) -> bool {
    if !visible(s) {
        return false;
    }
    let report = agent(s)
        .and_then(|a| crate::reports::published(s, &a.target))
        .cloned();
    let p = &mut s.chat.as_mut().unwrap().report;
    if report != p.report {
        let pending = s
            .hq_worker
            .as_ref()
            .zip(report.as_ref())
            .and_then(|(w, r)| w.chat_report(r).ok());
        *p = Preview {
            report,
            pending,
            ..Default::default()
        };
        tx.wake_after(Duration::from_millis(70));
        return true;
    }
    if let Some(rx) = &p.pending {
        match rx.try_recv() {
            Err(TryRecvError::Empty) => tx.wake_after(Duration::from_millis(80)),
            res => {
                p.teaser = res.ok().and_then(Result::ok);
                p.pending = None;
                return true;
            }
        }
    }
    if let Some(rx) = &p.figure {
        match rx.try_recv() {
            Err(TryRecvError::Empty) => tx.wake_after(Duration::from_millis(80)),
            res => {
                if let Ok(Ok(Content::Image {
                    width,
                    height,
                    rgba,
                })) = res
                {
                    p.pixels = Some(rune::Pixels::from_rgba(width, height, rgba))
                } else {
                    p.failed = true;
                }
                p.figure = None;
                return true;
            }
        }
    }
    false
}

pub(super) fn card(s: &State, c: &Chat, touch: bool) -> Option<El> {
    let p = &c.report;
    let report = p.report.as_ref()?;
    if crate::reports::published(s, &agent(s)?.target) != Some(report) {
        return None;
    }
    let h = controls::target_size(touch, 30.);
    let expected = report.clone();
    let mut heading = row()
        .w_full()
        .items_center()
        .min_w(0.)
        .child(ui::label("Task report").min_w(0.).grow(1.).truncate());
    if cfg!(collie_webview) || s.demo {
        heading = heading.child(
            chrome_button("chat-report", "Open", false, move |s, tx| {
                if visible(s) && crate::reports::published(s, &expected.target) == Some(&expected) {
                    command_ui::terminal_tools::open_report(s, &expected.target, tx);
                }
            })
            .h(h),
        );
    }
    let mut card = col()
        .key("chat-report-preview")
        .w_full()
        .min_w(0.)
        .gap(5.)
        .px(10.)
        .py(6.)
        .radius(6.)
        .fill(color(theme::FIELD))
        .child(heading);
    if let Some(t) = &p.teaser {
        if !t.title.is_empty() {
            card = card.child(
                text(&t.title)
                    .font(type_scale::section())
                    .color(color(theme::TEXT))
                    .wrap(),
            );
        }
        if !t.summary.is_empty() {
            card = card.child(
                text(&t.summary)
                    .font(type_scale::body())
                    .color(color(theme::MUTED))
                    .wrap(),
            );
        }
        if let Some(path) = t.figure.clone() {
            let expected = report.clone();
            let title = if p.pixels.is_some() {
                "Hide figure"
            } else if p.figure.is_some() {
                "Loading…"
            } else if p.failed {
                "Retry figure"
            } else {
                "View figure"
            };
            card = card.child(
                chrome_button("chat-figure", title, false, move |s, tx| {
                    if !visible(s)
                        || crate::reports::published(s, &expected.target) != Some(&expected)
                    {
                        return;
                    }
                    let p = &mut s.chat.as_mut().unwrap().report;
                    if p.pixels.take().is_none() && p.figure.is_none() {
                        p.figure = s
                            .hq_worker
                            .as_ref()
                            .and_then(|w| w.chat_figure(&expected, &path).ok());
                        tx.wake_after(Duration::from_millis(80));
                    }
                })
                .h(h),
            );
        }
        if let Some(pixels) = &p.pixels {
            let (w, h) = pixels.size();
            card = card.child(
                col()
                    .w_full()
                    .h((390. * h as f32 / w as f32).clamp(90., 380.))
                    .pixels_fit(pixels, rune::SurfaceFit::Fit)
                    .label("Report figure"),
            );
        }
    }
    Some(card)
}
