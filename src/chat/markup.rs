use anyhow::Result;
pub(super) fn prepare(bytes: &[u8]) -> Result<(Vec<u8>, (u32, u32, Vec<u8>))> {
    let reader = image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format()?;
    let (w, h) = reader.into_dimensions()?;
    anyhow::ensure!(
        w.max(h) <= 16384 && w as u64 * h as u64 <= 16000000,
        "Image is too large to edit"
    );
    let img = image::load_from_memory(bytes)?;
    let thumb = img.thumbnail(192, 192).into_rgba8();
    let mut data = std::io::Cursor::new(Vec::new());
    img.write_to(&mut data, image::ImageFormat::Png)?;
    Ok((
        data.into_inner(),
        (thumb.width(), thumb.height(), thumb.into_raw()),
    ))
}

use super::*;
use crate::{
    theme,
    ui::{
        self, color,
        controls::{self, ActionIcon, icon_button},
    },
};
use rune::{El, Phase, Pixels, col, el, row};
use std::sync::mpsc;

#[derive(Clone, Copy, PartialEq)]
enum Tool {
    Arrow,
    Ellipse,
    Box,
}
#[derive(Clone, Copy)]
struct Mark {
    tool: Tool,
    ink: usize,
    a: [f32; 2],
    b: [f32; 2],
}
const COLORS: [(&str, &str, [u8; 4]); 3] = [
    ("Coral", "#ff455d", [255, 69, 93, 255]),
    ("Gold", "#ffcb32", [255, 203, 50, 255]),
    ("Blue", "#328bff", [50, 139, 255, 255]),
];

impl Mark {
    // The preview and exported PNG use identical geometry in image coordinates.
    fn lines(self, [w, h]: [f32; 2], mut line: impl FnMut([f32; 2], [f32; 2])) {
        let [x, y] = [self.a[0] * w, self.a[1] * h];
        let [u, v] = [self.b[0] * w, self.b[1] * h];
        match self.tool {
            Tool::Arrow => {
                line([x, y], [u, v]);
                let a = (y - v).atan2(x - u);
                let len = ((x - u).hypot(y - v) * 0.38).min(w.min(h) * 0.065);
                for angle in [a - 0.5, a + 0.5] {
                    line([u, v], [u + len * angle.cos(), v + len * angle.sin()]);
                }
            }
            Tool::Box => {
                for p in [[x, y], [u, v]] {
                    line(p, [x, v]);
                    line(p, [u, y]);
                }
            }
            Tool::Ellipse => {
                let point = |i: usize| {
                    let t = i as f32 * std::f32::consts::TAU / 80.;
                    [
                        (x + u + (x - u) * t.cos()) * 0.5,
                        (y + v + (y - v) * t.sin()) * 0.5,
                    ]
                };
                for i in 0..80 {
                    line(point(i), point(i + 1));
                }
            }
        }
    }
}

type Saved = Result<(String, (u32, u32, Vec<u8>)), String>;
pub(crate) struct Editor {
    pixels: Pixels,
    owner: String,
    scope: String,
    target: Target,
    replace: Option<String>,
    marks: Vec<Mark>,
    draft: Option<Mark>,
    tool: Tool,
    ink: usize,
    pending: Option<mpsc::Receiver<Saved>>,
    error: Option<String>,
}

pub(crate) fn edit_button(pixels: &Pixels, replace: Option<String>, touch: bool) -> El {
    let pixels = pixels.clone();
    icon_button(
        "chat-annotate",
        "Annotate and attach to draft",
        ActionIcon::Edit,
        touch,
        move |s, tx| {
            let Some(a) = agent(s).filter(|_| visible(s)) else {
                return;
            };
            s.markup = Some(Editor {
                pixels: pixels.clone(),
                owner: a.id.clone(),
                scope: s.command.chat_scope(),
                target: a.target.clone(),
                replace: replace.clone(),
                marks: vec![],
                draft: None,
                tool: Tool::Arrow,
                ink: 0,
                pending: None,
                error: None,
            });
            tx.focus_when_shown("markup-area", false);
        },
    )
}

fn export(mut img: image::RgbaImage, marks: &[Mark]) -> Result<Vec<u8>> {
    let (w, h) = img.dimensions();
    let radius = (w.min(h) as f32 * 0.004).ceil().max(1.) as i32;
    for m in marks {
        m.lines([w as f32, h as f32], |a, b| {
            let dx = b[0] - a[0];
            let dy = b[1] - a[1];
            let steps = dx.hypot(dy).ceil().max(1.) as usize;
            for n in 0..=steps {
                let t = n as f32 / steps as f32;
                let cx = (a[0] + dx * t).round() as i32;
                let cy = (a[1] + dy * t).round() as i32;
                for y in -radius..=radius {
                    for x in -radius..=radius {
                        if x * x + y * y <= radius * radius
                            && let Some(p) =
                                img.get_pixel_mut_checked((cx + x) as u32, (cy + y) as u32)
                        {
                            *p = image::Rgba(COLORS[m.ink].2);
                        }
                    }
                }
            }
        });
    }
    let mut bytes = std::io::Cursor::new(Vec::new());
    img.write_to(&mut bytes, image::ImageFormat::Png)?;
    Ok(bytes.into_inner())
}

fn matches(s: &State, e: &Editor) -> bool {
    visible(s)
        && s.command.chat_scope() == e.scope
        && agent(s).is_some_and(|a| a.id == e.owner && a.target == e.target)
}

fn finish(s: &mut State, tx: &mut Tx) {
    let Some(e) = s
        .markup
        .as_ref()
        .filter(|e| matches(s, e) && e.pending.is_none() && !e.marks.is_empty())
    else {
        return;
    };
    let Some(worker) = s.hq_worker.as_ref() else {
        return;
    };
    let destination = worker.image_destination();
    let target = e.target.clone();
    let Some((w, h, rgba)) = e.pixels.to_rgba() else {
        return;
    };
    let marks = e.marks.clone();
    let (send, rx) = mpsc::channel();
    s.markup.as_mut().unwrap().pending = Some(rx);
    std::thread::spawn(move || {
        let save = || -> Result<_> {
            let img = image::RgbaImage::from_raw(w, h, rgba)
                .ok_or_else(|| anyhow::anyhow!("Invalid screenshot"))?;
            let bytes = export(img, &marks)?;
            let (_, thumb) = prepare(&bytes)?;
            Ok((destination.save(&target, &bytes)?, thumb))
        };
        let _ = send.send(save().map_err(|e| e.to_string()));
    });
    tx.wake_after(Duration::from_millis(70));
}

pub(crate) fn poll(s: &mut State, tx: &mut Tx) -> bool {
    let Some(e) = &s.markup else { return false };
    if !matches(s, e) {
        s.markup = None;
        return true;
    }
    let Some(rx) = &e.pending else { return false };
    match rx.try_recv() {
        Err(TryRecvError::Empty) => {
            tx.wake_after(Duration::from_millis(70));
            return false;
        }
        Ok(Ok((path, (w, h, rgba)))) => {
            let e = s.markup.take().unwrap();
            let pixels = Some(Pixels::from_rgba(w, h, rgba));
            if let Some(old) = e.replace
                && let Some(item) = s
                    .compact_images
                    .get_mut(&e.target)
                    .and_then(|v| v.iter_mut().find(|a| a.path == old))
            {
                *item = Attachment { path, pixels };
                terminal::composer::draft_changed(s, false, &e.target);
            } else {
                attachments::attach(s, &e.target, &e.owner, [Attachment { path, pixels }], tx);
            }
            if s.rex_details.is_some() {
                crate::rex_ui::close(s, tx);
            }
            if viewer_open(s) {
                images::close(s, tx);
            }
            tx.focus_when_shown("compact-terminal-input", false);
        }
        other => {
            let e = s.markup.as_mut().unwrap();
            e.pending = None;
            e.error = Some(match other {
                Ok(Err(e)) => e,
                _ => "Image upload interrupted".into(),
            });
        }
    }
    true
}

#[cfg(feature = "desktop")]
pub(super) fn proof_state(s: &State) -> (usize, Option<String>) {
    let e = s.markup.as_ref().unwrap();
    (e.marks.len(), e.error.clone())
}
pub(crate) fn view(s: &State, bounds: [f32; 4], touch: bool) -> Option<El> {
    let e = s.markup.as_ref()?;
    let busy = e.pending.is_some();
    let h = controls::target_size(touch, 34.);
    let mut bar = row().items_center().w_full().gap(2.);
    for (name, tool, path) in [
        ("Arrow", Tool::Arrow, "M2 14L14 2 M6 2H14V10"),
        (
            "Ellipse",
            Tool::Ellipse,
            "M14 8C14 16 2 16 2 8C2 0 14 0 14 8",
        ),
        ("Rectangle", Tool::Box, "M2 3H14V13H2Z"),
    ] {
        bar = bar.child(
            controls::toolbar_button(
                &format!("markup-{name}"),
                "",
                e.tool == tool,
                move |s, _| s.markup.as_mut().unwrap().tool = tool,
            )
            .size(h, h)
            .px(0.)
            .center()
            .label(name)
            .help(name)
            .disabled(busy)
            .child(
                rune::canvas(rune::Shape::new().stroke_svg(
                    path,
                    1.7,
                    rune::LineCap::Round,
                    color(theme::TEXT),
                ))
                .size(16., 16.),
            ),
        );
    }
    let [w, bh] = [bounds[2], (bounds[3] - h * 2.).max(1.)];
    let (iw, ih) = e.pixels.size();
    let scale = (w / iw as f32).min(bh / ih as f32);
    let size = [iw as f32 * scale, ih as f32 * scale];
    let mut shape = rune::Shape::new();
    for m in e.marks.iter().chain(&e.draft) {
        let ink = rune::color::hex(COLORS[m.ink].1).unwrap();
        m.lines(size, |a, b| {
            shape = std::mem::take(&mut shape).line(
                a,
                b,
                (scale * iw.min(ih) as f32 * 0.008).max(2.),
                rune::LineCap::Round,
                ink,
            )
        });
    }
    let area = el()
        .size(size[0], size[1])
        .clip_rounded(0.)
        .child(
            el().size(size[0], size[1])
                .pixels_fit(&e.pixels, rune::SurfaceFit::Fit),
        )
        .child(
            el().shape(shape)
                .key("markup-area")
                .pin(Some(0.), Some(0.), None, None)
                .size(size[0], size[1])
                .focusable(true)
                .claims_drag_axis(false)
                .touch_drag_axis(false)
                .on_drag(|s: &mut State, d, tx| {
                    let Some(e) = s.markup.as_mut().filter(|e| e.pending.is_none()) else {
                        return;
                    };
                    let p = [(d.x / d.w).clamp(0., 1.), (d.y / d.h).clamp(0., 1.)];
                    match d.phase {
                        Phase::Down => {
                            e.draft = Some(Mark {
                                a: p,
                                b: p,
                                tool: e.tool,
                                ink: e.ink,
                            })
                        }
                        Phase::Move => {
                            if let Some(mark) = &mut e.draft {
                                mark.b = p;
                            }
                        }
                        Phase::Up => {
                            if let Some(mut mark) = e.draft.take()
                                && !d.cancelled()
                                && ((mark.a[0] - p[0]) * d.w).hypot((mark.a[1] - p[1]) * d.h) > 3.
                                && e.marks.len() < 128
                            {
                                mark.b = p;
                                e.marks.push(mark);
                            }
                        }
                    }
                    tx.instant();
                }),
        );
    let mut foot = row().w_full().items_center().gap(2.);
    for (i, (name, hex, _)) in COLORS.iter().enumerate() {
        foot = foot.child(
            controls::toolbar_button(&format!("markup-color-{i}"), "", i == e.ink, move |s, _| {
                s.markup.as_mut().unwrap().ink = i
            })
            .label(*name)
            .help(*name)
            .size(h, h)
            .px(0.)
            .center()
            .disabled(busy)
            .child(
                el().size(17., 17.)
                    .radius(9.)
                    .fill(rune::color::hex(hex).unwrap()),
            ),
        );
    }
    foot = foot.child(el().grow(1.)).child(
        icon_button(
            "markup-undo",
            "Undo annotation",
            ActionIcon::Back,
            touch,
            |s, _| {
                s.markup.as_mut().unwrap().marks.pop();
            },
        )
        .disabled(busy || e.marks.is_empty()),
    );
    bar = bar
        .child(el().grow(1.))
        .child(
            icon_button(
                "markup-apply",
                "Apply to draft",
                if busy {
                    ActionIcon::Refreshing
                } else {
                    ActionIcon::Check
                },
                touch,
                finish,
            )
            .disabled(busy || e.marks.is_empty() || s.hq_worker.is_none()),
        )
        .child(controls::close_button("markup-close", touch, |s, _| {
            s.markup = None
        }));
    Some(
        ui::dialog_layer("markup", bounds)
            .modal_tx(true, |s: &mut State, _| s.markup = None)
            .label("Annotate image")
            .fill(color(theme::PANEL))
            .child(bar)
            .child(col().w_full().h(bh).center().child(area))
            .child(foot)
            .children(e.error.as_ref().map(|err| {
                ui::label(err)
                    .wrap()
                    .pin(Some(4.), Some(h), Some(4.), None)
                    .fill(color(theme::PANEL))
            })),
    )
}
