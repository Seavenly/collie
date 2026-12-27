use super::*;
use rune::{LineCap, Shape, canvas_with};

fn format_value(metric: usize, n: u32) -> String {
    if metric == CPU {
        format!("{:.1}%", n as f32 / 10.)
    } else {
        size(n)
    }
}
fn select(s: &mut State, x: f32, w: f32, start: i64, span: i64) {
    let h = &mut s.connection_details.health;
    let at = start + (((x - 2.) / (w - 4.).max(1.)).clamp(0., 1.) * span as f32).round() as i64;
    h.cursor = Some(at);
}
pub(super) fn plot(
    h: &View,
    s: &Sample,
    metric: usize,
    title: &str,
    role: theme::Role,
    width: f32,
) -> El {
    let step = STEPS[h.range] as i64;
    let span = RANGES[h.range] as i64;
    let start = s.at - span;
    let mut points = Vec::new();
    let mut events = Vec::new();
    if let Some(data) = &h.history {
        for p in &data.points {
            if let Some(v) = p.1[metric]
                && p.0 + step > start
            {
                points.push((p.0, v));
            }
        }
        events.extend(data.events.iter().filter(|e| e.at >= start).map(|e| e.at));
    }
    if let Some(n) = s.values[metric] {
        if let Some((at, v)) = points
            .last_mut()
            .filter(|(at, _)| *at == s.at / step * step)
        {
            v[0] = v[0].min(n);
            v[2] = v[2].max(n);
            if *at == s.at {
                v[1] = n;
            }
        } else {
            points.push((s.at / step * step, [n; 3]));
        }
    }
    let cursor = h.cursor;
    let selected = cursor.and_then(|at| {
        points
            .iter()
            .find(|(t, _)| at / step == t / step)
            .map(|p| p.1)
    });
    let value = if cursor.is_some() {
        selected.map(|p| p[1])
    } else {
        s.values[metric]
    };
    let display = value
        .map(|n| format_value(metric, n))
        .unwrap_or_else(|| "—".into());
    let mut head = row().w_full().items_center().gap(5.).child(
        text(title)
            .font(font(13., 500.))
            .color(color(theme::PROSE))
            .grow(1.)
            .min_w(0.)
            .truncate(),
    );
    if let Some([min, _, max]) = selected
        && min != max
        && width >= 335.
    {
        head = head.child(
            label(format!(
                "{} – {}",
                format_value(metric, min),
                format_value(metric, max)
            ))
            .font(font(11., 400.)),
        );
    }
    let ink = color(role);
    head = head.child(text(&display).font(font(14., 600.)).color(ink));
    let peak = points.iter().map(|p| p.1[2]).max().unwrap_or(1);
    let top = if metric == CPU {
        1000
    } else {
        let max = peak.max(1);
        let unit = if max >= 1024 { 1024 } else { 1 };
        let count = max.div_ceil(unit);
        let base = 10u32.pow(count.ilog10());
        [1, 2, 3, 4, 5, 6, 8, 10]
            .into_iter()
            .map(|k| k * base)
            .find(|n| *n >= count)
            .unwrap_or(count)
            .saturating_mul(unit)
            .max(2)
    };
    let grid = color(theme::BORDER);
    let marker = color(theme::WORKING);
    let line = color(theme::TEXT);
    let height = if width < 330. { 60. } else { 74. };
    let graph = canvas_with(move |[w, h], _| {
        let x = |t: i64| ((t - start) as f32 / span as f32).clamp(0., 1.) * (w - 4.).max(0.) + 2.;
        let y = |n: u32| 2. + (1. - n as f32 / top as f32) * (h - 4.);
        let mut shape = Shape::new();
        for v in [0, top / 2, top] {
            shape = shape.line([0., y(v)], [w, y(v)], 0.7, LineCap::Butt, grid);
        }
        for &t in &events {
            shape = shape.rounded_rect([x(t) - 1.5, h - 5., 3., 5.], 1., marker);
        }
        let mut last = None;
        let mut path: Vec<[f32; 2]> = Vec::new();
        for &(at, [lo, avg, hi]) in &points {
            let pt = [x(at), y(avg)];
            if last.is_some_and(|t| at - t > step) {
                if path.len() > 1 {
                    shape = shape.stroke(std::mem::take(&mut path), 1.7, ink);
                } else {
                    shape = shape.rounded_rect(
                        [x(last.unwrap()) - 1.5, path[0][1] - 1.5, 3., 3.],
                        1.,
                        ink,
                    );
                    path.clear();
                }
            }
            if lo != hi {
                shape = shape.line(
                    [pt[0], y(lo)],
                    [pt[0], y(hi)],
                    (w * step as f32 / span as f32).clamp(1., 5.),
                    LineCap::Round,
                    ink.alpha(0.30),
                );
            }
            path.push(pt);
            last = Some(at);
        }
        if path.len() > 1 {
            shape = shape.stroke(path, 1.7, ink);
        } else if let Some(p) = path.first() {
            shape = shape.rounded_rect([p[0] - 1.5, p[1] - 1.5, 3., 3.], 1.5, ink);
        }
        if let Some(at) = cursor {
            shape = shape.line([x(at), 0.], [x(at), h], 1., LineCap::Butt, line.alpha(0.65));
            if let Some(v) = selected {
                shape = shape.rounded_rect([x(at) - 3., y(v[1]) - 3., 6., 6.], 3., ink);
            }
        }
        shape
    })
    .key(format!("health-chart-{metric}"))
    .w(0.)
    .grow(1.)
    .h(height)
    .label(format!("{title} {display}. Drag to inspect history."))
    .focusable(true)
    .on_key(move |s: &mut State, e, tx| {
        let h = &mut s.connection_details.health;
        let at = h.cursor.unwrap_or(start + span);
        match e.key {
            rune::Key::Left => h.cursor = Some((at - step).max(start)),
            rune::Key::Right => h.cursor = Some((at + step).min(start + span)),
            rune::Key::End => refresh(s, tx),
            _ => return false,
        }
        true
    })
    .on_press_tx(move |s: &mut State, tx| {
        if let Some(p) = tx.press_point() {
            select(s, p.x, p.w, start, span);
        } else {
            s.connection_details.health.cursor = Some(start + span);
        }
    })
    .on_drag(move |s: &mut State, d, _| select(s, d.x, d.w, start, span))
    .touch_drag_axis(true);
    let axis = col()
        .w(46.)
        .h(height)
        .justify_between()
        .children([top, top / 2, 0].map(|n| {
            let val = if metric == CPU {
                format!("{}%", n / 10)
            } else if n >= 1024 {
                format!("{:.0}G", n as f32 / 1024.)
            } else if n == 0 {
                "0".into()
            } else {
                format!("{n}M")
            };
            label(val).font(font(11., 400.))
        }));
    let mut plot = col()
        .w_full()
        .gap(3.)
        .child(head)
        .child(row().w_full().items_center().child(axis).child(graph));
    if metric == CPU {
        plot = plot.child(row().w_full().pl(46.).justify_between().children(
            [start, s.at].map(|at| label(stamp(at, h.range >= 2)).font(font(11., 400.))),
        ));
    }
    plot
}
