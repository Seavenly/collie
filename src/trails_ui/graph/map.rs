//! Columns are recorded execution groups. A stage labels the span of its
//! children; it isn't an extra serial step between two batches.
use super::*;
use rune::{LineCap, Path, Shape, canvas};
use std::collections::BTreeSet;

const CARD: f32 = 166.;
const MIN_STRIDE: f32 = 244.;
const PITCH: f32 = 68.;
const TOP: f32 = 102.;

struct Column<'a> {
    stage: Option<&'a Node>,
    workers: Vec<&'a Node>,
}

fn columns<'a>(nodes: &'a [Node], folded: &BTreeSet<String>) -> Vec<Column<'a>> {
    let mut hidden = BTreeSet::new();
    let mut cols: Vec<Column> = Vec::new();
    for n in nodes {
        if !n.parent.is_empty()
            && (folded.contains(&n.parent) || hidden.contains(n.parent.as_str()))
        {
            hidden.insert(n.key.as_str());
            continue;
        }
        if n.kind == "stage" {
            let stage = Some(n);
            cols.push(Column {
                stage,
                workers: vec![],
            });
            continue;
        }
        if let Some(col) = cols.last_mut()
            && (col.workers.is_empty() && col.stage.is_some_and(|s| s.key == n.parent)
                || col.workers.last().is_some_and(|last| {
                    n.batch.is_some() && last.batch == n.batch && last.parent == n.parent
                }))
        {
            col.workers.push(n);
            continue;
        }
        cols.push(Column {
            stage: None,
            workers: vec![n],
        });
    }
    cols
}

fn curve(shape: Shape, a: [f32; 2], b: [f32; 2], tone: rune::Color) -> Shape {
    let mid = (a[0] + b[0]) * 0.5;
    let path = Path::new().move_to(a).cubic_to([mid, a[1]], [mid, b[1]], b);
    shape.stroke_path(&path, 1.8, LineCap::Round, tone)
}

// Quiet contour lines behind the routes. Keep geometry bounded even for
// large histories, and leave the middle clear for labels.
fn terrain(width: f32, height: f32) -> Shape {
    let mut shape = Shape::new();
    for i in 0..10 {
        let d = i as f32 * 11.;
        let path = Path::new()
            .move_to([0., height - 80. - d])
            .cubic_to(
                [105. + d, height - 220. - d],
                [164., height - 22. - d],
                [270. + d, height - 54. - d],
            )
            .cubic_to(
                [410. + d, height - 116. - d],
                [414. + d, height - 10.],
                [540. + d, height],
            );
        shape = shape.stroke_path(&path, 1., LineCap::Round, color(theme::MUTED).alpha(0.09));
        let path = Path::new().move_to([width - 360. - d, 0.]).cubic_to(
            [width - 180. - d, 168. + d],
            [width - 80., 14. + d],
            [width, 90. + d],
        );
        shape = shape.stroke_path(&path, 1., LineCap::Round, color(theme::MUTED).alpha(0.09));
    }
    // A third bank of contours through the body keeps wide maps from
    // losing the landscape when both ends have scrolled out of view.
    for band in 0..(width / 950.).ceil().min(12.) as usize {
        let x = band as f32 * 950.;
        let y = height * 0.54;
        for ring in 0..9 {
            let d = ring as f32 * 10.;
            let path = Path::new()
                .move_to([x + 95. + d, 0.])
                .cubic_to(
                    [x + 210. + d, y * 0.48],
                    [x + 480. + d, y * 0.22],
                    [x + 508. + d, y * 0.73],
                )
                .cubic_to(
                    [x + 540. + d, y * 1.21],
                    [x + 750. + d, y * 0.96],
                    [x + 762. + d, height],
                );
            shape = shape.stroke_path(&path, 1., LineCap::Round, color(theme::MUTED).alpha(0.065));
        }
    }
    shape
}

fn card(t: &Trails, n: &Node, width: f32, fold: bool, touch: bool) -> El {
    let selected = t.focus().is_some_and(|f| f.key == n.key);
    let mut frame = row()
        .key(format!("trail-card-{}", n.key))
        .size(width, 58.)
        .items_center()
        .radius(6.)
        .fill(color(if selected {
            theme::SELECTED
        } else {
            theme::PANEL
        }))
        .border(
            1.,
            color(if selected {
                theme::ACCENT
            } else {
                theme::BORDER
            }),
        )
        .child(el().w(3.).h(29.).radius(2.).fill(color(ink(&n.state))))
        .child(tile(n, selected, false));
    if fold {
        let key = n.key.clone();
        let closed = t.location.folded.contains(&key);
        frame = frame.child(
            controls::icon_button(
                &format!("trail-fold-{key}"),
                if closed {
                    "Expand steps"
                } else {
                    "Collapse steps"
                },
                if closed {
                    ActionIcon::NextPage
                } else {
                    ActionIcon::Compress
                },
                touch,
                move |s, tx| {
                    let t = &mut s.trails;
                    if !t.location.folded.remove(&key) {
                        t.location.folded.insert(key.clone());
                        t.paused = true;
                        t.reset_node(Some(key.clone()));
                    }
                    t.reveal(tx);
                },
            )
            .expanded(!closed),
        );
    }
    frame
}

pub(super) fn draw(t: &Trails, trace: &Trace, touch: bool) -> El {
    let cols = columns(&trace.nodes, &t.location.folded);
    let parents: BTreeSet<_> = trace.nodes.iter().map(|n| n.parent.as_str()).collect();
    let lanes = cols
        .iter()
        .map(|c| c.workers.len())
        .max()
        .unwrap_or(1)
        .max(1);
    let [vw, vh] = t.map_size;
    // Keep whole groups in view on common widths. Never squeeze the fork
    // to fit a long run: scroll to the next set of columns instead.
    let visible = (vw / MIN_STRIDE)
        .floor()
        .clamp(1., cols.len().max(1) as f32);
    let stride = (vw / visible).clamp(MIN_STRIDE, 340.);
    let gap = stride - CARD;
    let span = cols.len() as f32 * stride;
    let width = vw.max(span);
    let height = vh.max(TOP + lanes as f32 * PITCH + 20.);
    let center = (height + TOP - 20.) / 2.;
    let mut shape = terrain(width, height);
    let header_y = ((height - TOP - lanes as f32 * PITCH - 20.) * 0.5 - 28.).max(10.);
    let focus = t.focus().map(|f| &f.key);
    let mut previous = None;
    let mut cards = vec![];
    for (i, c) in cols.iter().enumerate() {
        let x = (width - span) * 0.5 + i as f32 * stride + gap * 0.5;
        let left = [x - gap * 0.5 + if i == 0 { 8. } else { 0. }, center];
        let right = [
            x + CARD + gap * 0.5 - if i + 1 == cols.len() { 8. } else { 0. },
            center,
        ];
        if let Some(stage) = c.stage.filter(|_| !c.workers.is_empty()) {
            let span = 1 + cols[i + 1..]
                .iter()
                .take_while(|next| next.stage.is_none())
                .count();
            let header = card(t, stage, stride - 16., true, touch);
            cards.push(if span == 1 {
                header.absolute(x - gap * 0.5 + 8., header_y)
            } else {
                row()
                    .key(format!("trail-stage-{}", stage.key))
                    .size(span as f32 * stride - 16., 58.)
                    .absolute(x - gap * 0.5 + 8., header_y)
                    .child(header.sticky_left(8.))
            });
        }
        if c.workers.len() > 1 {
            let done = c
                .workers
                .iter()
                .filter(|n| {
                    !matches!(
                        n.state.as_str(),
                        "queued" | "running" | "waiting" | "planned"
                    )
                })
                .count();
            cards.push(
                label(format!("{done} of {} finished", c.workers.len()))
                    .key(format!("trail-count-{}", c.workers[0].key))
                    .absolute(x + 8., header_y + 64.),
            );
        }
        let single;
        let group = if c.workers.is_empty() {
            single = [c.stage.expect("empty columns represent stages")];
            &single[..]
        } else {
            &c.workers[..]
        };
        let parallel = group.len() > 1;
        let rise = if parallel {
            0.
        } else {
            [0., -1., 0., 1.][i % 4] * ((height - TOP - PITCH - 20.) / 2.).clamp(0., 42.)
        };
        for (j, n) in group.iter().enumerate() {
            let y = center + rise + (j as f32 - (group.len() - 1) as f32 * 0.5) * PITCH;
            let selected = focus == Some(&n.key);
            let tone = color(if selected {
                theme::ACCENT
            } else {
                ink(&n.state)
            })
            .alpha(if selected { 1. } else { 0.72 });
            let start = if parallel {
                left
            } else {
                previous.unwrap_or(left)
            };
            shape = curve(shape, start, [x, y], tone);
            let pending = matches!(
                n.state.as_str(),
                "running" | "waiting" | "queued" | "planned"
            );
            let end = [x + CARD, y];
            if parallel || i + 1 == cols.len() || cols[i + 1].workers.len() > 1 {
                shape = curve(
                    shape,
                    end,
                    right,
                    if pending { color(theme::BORDER) } else { tone },
                );
                previous = Some(right);
            } else {
                previous = Some(end);
            }
            cards.push(
                card(t, n, CARD, parents.contains(n.key.as_str()), touch).absolute(x, y - 29.),
            );
        }
        if i == 0 || parallel {
            shape =
                shape.rounded_rect([left[0] - 4., center - 4., 8., 8.], 4., color(theme::MUTED));
        }
        if i + 1 == cols.len() || parallel {
            shape = shape.rounded_rect(
                [right[0] - 4., center - 4., 8., 8.],
                4.,
                color(theme::MUTED),
            );
        }
    }
    col()
        .key("trail-canvas")
        .size(width, height)
        .child(
            canvas(shape)
                .key("trail-paths")
                .absolute(0., 0.)
                .w_full()
                .h_full()
                .a11y_hidden(),
        )
        .children(cards)
}

pub(super) fn navigate(s: &mut State, event: &rune::KeyEvent, tx: &mut Tx) -> bool {
    use rune::Key;
    if event.mods != Default::default()
        || !matches!(event.key, Key::Up | Key::Down | Key::Left | Key::Right)
    {
        return false;
    }
    let t = &mut s.trails;
    let Some(trace) = &t.trace else { return false };
    let Some(focus) = t.focus() else { return false };
    let groups = columns(&trace.nodes, &t.location.folded);
    let entries: Vec<Vec<_>> = groups
        .iter()
        .map(|group| {
            group
                .stage
                .into_iter()
                .chain(group.workers.iter().copied())
                .collect()
        })
        .collect();
    let Some((x, y)) = entries
        .iter()
        .enumerate()
        .find_map(|(x, col)| col.iter().position(|n| n.key == focus.key).map(|y| (x, y)))
    else {
        return false;
    };
    let (x, y) = match event.key {
        Key::Left => (x.saturating_sub(1), y),
        Key::Right => ((x + 1).min(entries.len() - 1), y),
        Key::Up => (x, y.saturating_sub(1)),
        Key::Down => (x, y + 1),
        _ => return false,
    };
    let col = &entries[x];
    let next = col[y.min(col.len() - 1)];
    if next.key != focus.key {
        t.paused = true;
        t.reset_node(Some(next.key.clone()));
        t.reveal(tx);
        tx.scroll_to_instant("trail-inspector", 0., 0.);
        tx.focus("trail-graph", false);
    }
    true
}

pub(super) fn fits_height(t: &Trails, trace: &Trace) -> bool {
    columns(&trace.nodes, &t.location.folded)
        .iter()
        .all(|c| TOP + PITCH * c.workers.len().max(1) as f32 + 20. <= t.map_size[1])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn step(key: &str, parent: &str, batch: Option<u64>) -> Node {
        Node {
            key: key.into(),
            parent: parent.into(),
            batch,
            kind: if parent.is_empty() { "stage" } else { "step" }.into(),
            ..Default::default()
        }
    }

    #[test]
    fn branches_require_adjacent_siblings_in_a_recorded_batch() {
        let nodes = [
            step("review", "", None),
            step("one", "review", Some(1)),
            step("two", "review", Some(1)),
            step("critic", "review", Some(2)),
            step("overview", "review", Some(2)),
            step("verify", "review", None),
            step("audit", "review", None),
            step("retry", "review", Some(1)),
            step("other", "elsewhere", Some(1)),
        ];
        let cols = columns(&nodes, &BTreeSet::new());
        assert_eq!(cols[0].stage.unwrap().key, "review");
        assert_eq!(
            cols.iter().map(|c| c.workers.len()).collect::<Vec<_>>(),
            [2, 2, 1, 1, 1, 1]
        );
    }

    #[test]
    fn folding_a_stage_hides_descendants_but_preserves_the_next_stage() {
        let nodes = [
            step("build", "", None),
            step("attempt", "build", None),
            step("check", "attempt", None),
            step("report", "", None),
        ];
        let cols = columns(&nodes, &BTreeSet::from(["build".to_owned()]));
        assert_eq!(cols.len(), 2);
        assert!(cols.iter().all(|c| c.workers.is_empty()));
        assert_eq!(cols[1].stage.unwrap().key, "report");
    }
}
