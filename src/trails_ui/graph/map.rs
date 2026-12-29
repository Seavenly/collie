//! Columns are recorded execution groups. A stage labels the span of its
//! children; it isn't an extra serial step between two batches.
use super::*;
use rune::{LineCap, Path, Shape, canvas};
use std::collections::BTreeSet;

pub(super) const CARD_HEIGHT: f32 = 68.;
const MIN_STRIDE: f32 = MAP_MIN / 2.;
const PITCH: f32 = CARD_HEIGHT + 10.;
const MARGIN: f32 = 12.;

const COUNT_SPACE: f32 = 32.;

#[derive(Clone, Copy)]
struct Bounds {
    above: f32,
    below: f32,
}

impl Bounds {
    fn stack(lanes: usize, heading: bool) -> Self {
        let half = (CARD_HEIGHT + lanes.saturating_sub(1) as f32 * PITCH) / 2.;
        let gap = if lanes > 1 {
            COUNT_SPACE
        } else if heading {
            8.
        } else {
            0.
        };
        Self {
            above: half + gap + if heading { CARD_HEIGHT } else { 0. },
            below: half + if heading { MARGIN } else { 0. },
        }
    }

    fn height(self) -> f32 {
        self.above + self.below
    }

    fn route(self, height: f32) -> f32 {
        // Give sparse maps a little more breathing room below the route.
        let spare = height - self.height();
        (self.above + spare * 0.5 - ((spare - 2. * MARGIN) / 6.).clamp(0., 72.)).round()
    }
}

struct Column<'a> {
    stage: Option<&'a Node>,
    workers: Vec<&'a Node>,
}

fn columns<'a>(nodes: &'a [Node], folded: &BTreeSet<String>) -> Vec<Column<'a>> {
    let mut hidden = BTreeSet::new();
    let mut cols: Vec<Column> = Vec::new();
    for n in nodes {
        // Only a parent rendered on this page can hide a step.
        if !n.parent.is_empty() && hidden.contains(n.parent.as_str()) {
            hidden.insert(n.key.as_str());
            continue;
        }
        if folded.contains(&n.key) {
            hidden.insert(n.key.as_str());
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

// Consecutive batches can share a backdrop only when the recorded stage matches.
fn stage_group<'a>(cols: &[Column<'a>]) -> Option<(&'a Node, usize, Bounds)> {
    let stage = cols[0].stage.filter(|_| !cols[0].workers.is_empty())?;
    // Calls may be nested under a checkpoint or an attempt. Follow only
    // links already seen in this contiguous stage, never a matching name.
    let mut members = BTreeSet::from([stage.key.as_str()]);
    let mut span = 0;
    let mut lanes = 0;
    for col in cols {
        if !col
            .workers
            .first()
            .is_some_and(|n| members.contains(n.parent.as_str()))
        {
            break;
        }
        members.extend(col.workers.iter().map(|n| n.key.as_str()));
        span += 1;
        lanes = lanes.max(col.workers.len());
    }
    Some((stage, span, Bounds::stack(lanes, true)))
}

struct Layout<'a> {
    bounds: Bounds,
    headings: Vec<Option<(&'a Node, usize, Bounds)>>,
}

fn layout<'a>(cols: &[Column<'a>]) -> Layout<'a> {
    let mut headings = Vec::with_capacity(cols.len());
    let mut total = Bounds::stack(1, false);
    for (i, col) in cols.iter().enumerate() {
        let group = stage_group(&cols[i..]);
        headings.push(group);
        let local = group.map_or_else(
            || Bounds::stack(col.workers.len(), false),
            |(_, _, bounds)| bounds,
        );
        total.above = total.above.max(local.above);
        total.below = total.below.max(local.below);
    }
    Layout {
        bounds: total,
        headings,
    }
}

fn curve(shape: Shape, a: [f32; 2], b: [f32; 2], tone: rune::Color) -> Shape {
    if a[1] == b[1] {
        // A straight route needs no curve tessellation. Adjacent pieces
        // share a flush edge at the fork.
        return shape.rounded_rect([a[0], a[1] - 1., b[0] - a[0], 2.], 0., tone);
    }
    let mid = (a[0] + b[0]) * 0.5;
    let path = Path::new().move_to(a).cubic_to([mid, a[1]], [mid, b[1]], b);
    shape.stroke_path(&path, 1.8, LineCap::Round, tone)
}

// Quiet contour lines behind the routes. Keep geometry bounded even for
// large histories, and leave the middle clear for labels.
fn terrain(width: f32, height: f32) -> Shape {
    let mut shape = Shape::new();
    for i in 0..6 {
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
        shape = shape.stroke_path(&path, 1., LineCap::Round, color(theme::MUTED).alpha(0.055));
        let path = Path::new().move_to([width - 360. - d, 0.]).cubic_to(
            [width - 180. - d, 168. + d],
            [width - 80., 14. + d],
            [width, 90. + d],
        );
        shape = shape.stroke_path(&path, 1., LineCap::Round, color(theme::MUTED).alpha(0.055));
    }
    // A third bank of contours through the body keeps wide maps from
    // losing the landscape when both ends have scrolled out of view.
    for band in 0..(width / 950.).ceil().min(12.) as usize {
        let x = band as f32 * 950.;
        if width - x < 1210. {
            break;
        }
        let y = height * 0.54;
        for ring in 0..5 {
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

#[derive(PartialEq)]
enum Placement {
    Heading,
    Foldable,
    Step,
}

fn card(t: &Trails, n: &Node, width: f32, placement: Placement, touch: bool, selected: bool) -> El {
    let (fill, border) = if selected {
        (color(theme::SELECTED), color(theme::ACCENT))
    } else if placement == Placement::Heading {
        (rune::Color::TRANSPARENT, rune::Color::TRANSPARENT)
    } else {
        (color(theme::PANEL), color(theme::BORDER))
    };
    let mut frame = row()
        .key(format!("trail-card-{}", n.key))
        .size(width, CARD_HEIGHT)
        .items_center()
        .radius(8.)
        .fill(fill)
        .border(if selected { 1.5 } else { 1. }, border)
        .child(tile(n, selected, false));
    if placement != Placement::Step {
        let key = n.key.clone();
        let closed = t.location.folded.contains(&key);
        frame = frame.child(
            controls::icon_button(
                &format!("trail-fold-{key}"),
                &format!(
                    "{} steps · {}",
                    if closed { "Expand" } else { "Collapse" },
                    step_title(n)
                ),
                if closed {
                    ActionIcon::NextPage
                } else {
                    ActionIcon::Compress
                },
                touch,
                move |s, tx| {
                    let t = &mut s.trails;
                    if t.location.folded.remove(&key) {
                        return;
                    }
                    t.location.folded.insert(key.clone());
                    if let (Some(trace), Some(current)) = (&t.trace, t.focus()) {
                        let current = current.key.clone();
                        let hides_selection = ancestors(trace, &current).any(|k| k == key);
                        t.paused = true;
                        if hides_selection {
                            t.reset_node(Some(key.clone()));
                            tx.scroll_to_instant("trail-inspector", 0., 0.);
                            t.reveal(tx);
                        } else if t.location.node.is_none() {
                            t.location.node = Some(current);
                        }
                    }
                },
            )
            .expanded(!closed)
            .mr(6.),
        );
    }
    frame
}

// Reveal whole columns, including fold controls. The margin is the gap
// from a card to its column edge, rather than a fixed amount of panning.
fn spacing(viewport: f32, count: usize) -> (f32, f32) {
    let visible = (viewport / MIN_STRIDE)
        .floor()
        .clamp(1., count.max(1) as f32);
    let stride = (viewport / visible).clamp(MIN_STRIDE, 340.);
    (stride, (stride - 54.).clamp(178., 222.))
}

pub(super) fn margin(viewport: f32) -> f32 {
    let (stride, card) = spacing(viewport, usize::MAX);
    (stride - card) / 2.
}

// On resize the prior pixel offset can bisect both edge columns, even
// when the selected card is fully visible. Keep the closest whole set of
// columns containing the selection. Direct pans are never quantized.
fn aligned_offset(viewport: f32, count: usize, selected: usize, offset: f32) -> f32 {
    let (stride, _) = spacing(viewport, count);
    let slots = (viewport / stride).round().max(1.) as usize;
    let first = (selected + 1).saturating_sub(slots);
    let last = selected.min(count.saturating_sub(slots));
    // In a two-column map, keep the next group beside the selected one.
    // The last group still has its predecessor for context.
    if slots == 2 {
        return last as f32 * stride;
    }
    (offset / stride).round().clamp(first as f32, last as f32) * stride
}

pub(super) fn align(t: &Trails, key: &str, tx: &mut Tx) {
    let Some(trace) = &t.trace else { return };
    let cols = columns(&trace.nodes, &t.location.folded);
    if let Some(i) = cols.iter().position(|col| {
        col.stage.is_some_and(|s| s.key == key) || col.workers.iter().any(|n| n.key == key)
    }) {
        tx.scroll_to_x(
            "trail-graph",
            aligned_offset(t.map_size[0], cols.len(), i, t.location.pan_x.get()),
        );
    }
}

pub(super) fn draw(t: &Trails, trace: &Trace, touch: bool) -> (El, bool) {
    let cols = columns(&trace.nodes, &t.location.folded);
    let parents: BTreeSet<_> = trace.nodes.iter().map(|n| n.parent.as_str()).collect();
    let [vw, vh] = t.map_size;
    // Keep whole groups in view on common widths. Never squeeze the fork
    // to fit a long run: scroll to the next set of columns instead.
    let (stride, card_width) = spacing(vw, cols.len());
    let gap = stride - card_width;
    let span = cols.len() as f32 * stride;
    let width = vw.max(span);
    let layout = layout(&cols);
    let height = vh.max(layout.bounds.height() + 2. * MARGIN);
    let center = layout.bounds.route(height);
    let mut shape = terrain(width, height);
    let focus = t.focus().map(|f| &f.key);
    let mut previous = None;
    let mut cards = vec![];
    for (i, c) in cols.iter().enumerate() {
        let x = (width - span) * 0.5 + i as f32 * stride + gap * 0.5;
        let left = [x - gap * 0.5 + if i == 0 { 8. } else { 0. }, center];
        let right = [
            x + card_width + gap * 0.5 - if i + 1 == cols.len() { 8. } else { 0. },
            center,
        ];
        if let Some((stage, span, local)) = layout.headings[i] {
            let header_y = center - local.above;
            shape = shape.rounded_rect(
                [
                    x - gap * 0.5 + 8.,
                    header_y,
                    span as f32 * stride - 16.,
                    local.height(),
                ],
                8.,
                color(theme::MUTED).alpha(0.055),
            );
            let header = card(
                t,
                stage,
                stride - 16.,
                Placement::Heading,
                touch,
                focus == Some(&stage.key),
            );
            cards.push(if span == 1 {
                header.absolute(x - gap * 0.5 + 8., header_y)
            } else {
                row()
                    .key(format!("trail-stage-{}", stage.key))
                    .size(span as f32 * stride - 16., CARD_HEIGHT)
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
            let count_y = center - Bounds::stack(c.workers.len(), false).above + 7.;
            cards.push(
                label(format!("{done} of {} finished", c.workers.len()))
                    .key(format!("trail-count-{}", c.workers[0].key))
                    .absolute(x + 8., count_y),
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
        for (j, n) in group.iter().enumerate() {
            let y = center + (j as f32 - (group.len() - 1) as f32 * 0.5) * PITCH;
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
            let end = [x + card_width, y];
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
                card(
                    t,
                    n,
                    card_width,
                    if parents.contains(n.key.as_str()) {
                        Placement::Foldable
                    } else {
                        Placement::Step
                    },
                    touch,
                    selected,
                )
                .absolute(x, y - CARD_HEIGHT / 2.),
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
    let map = col()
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
        .children(cards);
    (map, height <= vh)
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
        let key = next.key.clone();
        select_step(t, &key, tx);
        t.reveal(tx);
        tx.focus("trail-graph", false);
    }
    true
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
        assert_eq!(stage_group(&cols).unwrap().1, 5);
        let layout = layout(&cols).bounds;
        assert_eq!(
            layout.height(),
            CARD_HEIGHT * 2. + PITCH + COUNT_SPACE + MARGIN
        );
        let minimum = layout.height() + 2. * MARGIN;
        assert_eq!(layout.route(minimum) - layout.above, MARGIN);
        assert_eq!(minimum - layout.route(minimum) - layout.below, MARGIN);
        assert_eq!(
            cols.iter().map(|c| c.workers.len()).collect::<Vec<_>>(),
            [2, 2, 1, 1, 1, 1]
        );
    }

    #[test]
    fn resizing_frames_whole_columns_without_losing_the_selected_card() {
        assert_eq!(aligned_offset(1038., 10, 1, 240.), 259.5);
        assert_eq!(aligned_offset(1430., 10, 1, 240.), 286.);
        assert_eq!(aligned_offset(526., 10, 9, 0.), 2104.);
        assert_eq!(aligned_offset(527., 10, 1, 0.), 263.5);
        assert_eq!(aligned_offset(700., 2, 1, 240.), 0.);
        assert_eq!(aligned_offset(480., 10, 0, 240.), 0.);
    }

    #[test]
    fn the_narrowest_map_fits_two_complete_columns() {
        for width in [480., 481., 488., 526.] {
            let (stride, card) = spacing(width, 6);
            assert_eq!(stride * 2., width);
            assert_eq!(margin(width) * 2. + card, stride);
        }
    }

    #[test]
    fn nested_calls_and_decisions_stay_under_the_same_stage_heading() {
        let nodes = [
            step("plan", "", None),
            step("checkpoint", "plan", None),
            step("call", "checkpoint", None),
            step("decision", "plan", None),
            step("orphan", "other", None),
        ];
        let cols = columns(&nodes, &BTreeSet::new());
        assert_eq!(stage_group(&cols).unwrap().1, 3);
        let cols = columns(&nodes, &BTreeSet::from(["checkpoint".to_owned()]));
        assert_eq!(stage_group(&cols).unwrap().1, 2);
        let cols = columns(&nodes, &BTreeSet::from(["plan".to_owned()]));
        assert!(stage_group(&cols).is_none());
        assert_eq!(cols[1].workers[0].key, "orphan");
    }

    #[test]
    fn a_fold_on_a_different_page_cannot_hide_an_orphan() {
        let nodes = [step("check", "build", None)];
        let cols = columns(&nodes, &BTreeSet::from(["build".to_owned()]));
        assert_eq!(cols.len(), 1);
        assert_eq!(cols[0].workers[0].key, "check");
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
        assert_eq!(layout(&cols).bounds.height(), CARD_HEIGHT);
    }
}
