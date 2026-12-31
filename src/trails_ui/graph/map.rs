//! Columns are recorded execution groups. A stage labels the span of its
//! children; it isn't an extra serial step between two batches.
use super::*;
use rune::{LineCap, Path, Shape, canvas};
use std::collections::BTreeSet;

pub(super) const CARD_HEIGHT: f32 = 68.;
const MIN_STRIDE: f32 = 276.;
const PITCH: f32 = CARD_HEIGHT + 18.;
const MARGIN: f32 = 20.;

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
            16.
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

// Derive defaults from the current page so a resumed stage reopens. Only
// explicit choices persist across refreshes, resizing and navigation.
fn visible_columns<'a>(trace: &'a Trace, location: &Location) -> Vec<Column<'a>> {
    let mut folded = location.folded.clone();
    if trace.run.kind == "feature" {
        let mut keep = BTreeSet::new();
        if let Some(key) = &location.node {
            keep.extend(ancestors(trace, key));
        }
        if let Some(focus) = trace.focus() {
            keep.insert(focus.key.as_str());
            keep.extend(ancestors(trace, &focus.key));
        }
        for n in &trace.nodes {
            if n.kind == "stage"
                && matches!(
                    n.state.as_str(),
                    "complete" | "completed" | "failed" | "interrupted" | "skipped" | "cancelled"
                )
                && !location.expanded.contains(&n.key)
                && !keep.contains(n.key.as_str())
            {
                folded.insert(n.key.clone());
            }
        }
    }
    columns(&trace.nodes, &folded)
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

struct Band<'a> {
    start: usize,
    bounds: Bounds,
    headings: Vec<Option<(&'a Node, usize, Bounds)>>,
}

// Pack complete stages where possible. A wide stage can continue on the
// next row, but a recorded parallel batch always occupies one column.
fn bands<'a>(cols: &[Column<'a>], capacity: usize) -> Vec<Band<'a>> {
    let mut rows = Vec::new();
    let mut i = 0;
    let mut continuation = None;
    while i < cols.len() {
        let mut band = Band {
            start: i,
            bounds: Bounds::stack(1, false),
            headings: vec![],
        };
        while i < cols.len() && band.headings.len() < capacity {
            let remaining = capacity - band.headings.len();
            let group = continuation
                .take()
                .or_else(|| stage_group(&cols[i..]).map(|(s, n, _)| (s, n)));
            let (span, heading, local) = if let Some((stage, n)) = group {
                if n > remaining && (n <= capacity || remaining == 1) && !band.headings.is_empty() {
                    break;
                }
                let span = n.min(remaining);
                if span < n {
                    continuation = Some((stage, n - span));
                }
                let lanes = cols[i..i + span]
                    .iter()
                    .map(|c| c.workers.len())
                    .max()
                    .unwrap_or(1);
                let local = Bounds::stack(lanes, true);
                (span, Some((stage, span, local)), local)
            } else {
                (1, None, Bounds::stack(cols[i].workers.len(), false))
            };
            band.headings.push(heading);
            band.headings.resize(band.headings.len() + span - 1, None);
            band.bounds.above = band.bounds.above.max(local.above);
            band.bounds.below = band.bounds.below.max(local.below);
            i += span;
        }
        rows.push(band);
    }
    rows
}

const ROW_GAP: f32 = 72.;
// Route through the empty gutter between rows and around both card edges.
fn turn(shape: Shape, [x, y]: [f32; 2], [left, next]: [f32; 2], mid: f32) -> Shape {
    let r = 12.;
    let path = Path::new()
        .move_to([x, y])
        .cubic_to([x + r, y], [x + r, y], [x + r, y + r])
        .line_to([x + r, mid - r])
        .cubic_to([x + r, mid], [x + r, mid], [x, mid])
        .line_to([left, mid])
        .cubic_to([left - r, mid], [left - r, mid], [left - r, mid + r])
        .line_to([left - r, next - r])
        .cubic_to([left - r, next], [left - r, next], [left, next]);
    let tone = color(theme::MUTED).alpha(0.75);
    let arrow = Path::new()
        .move_to([left - 5., next - 4.])
        .line_to([left, next])
        .line_to([left - 5., next + 4.]);
    shape
        .stroke_path(&path, 1.8, LineCap::Round, tone)
        .stroke_path(&arrow, 1.8, LineCap::Round, tone)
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
    if t.trace.as_ref().is_some_and(|tr| tr.run.junction) && !n.child.is_empty() {
        frame = frame.child(expand_child(t, n, touch));
    }
    if placement != Placement::Step {
        let key = n.key.clone();
        let closed = (n.kind == "stage" && placement == Placement::Foldable)
            || t.location.folded.contains(&key);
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
                    if closed {
                        t.location.expand(&key);
                        return;
                    }
                    t.location.expanded.remove(&key);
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
fn spacing(viewport: f32, count: usize) -> (usize, f32, f32) {
    let inset = (viewport * 0.04).min(32.);
    let usable = viewport - 2. * inset;
    let slots = ((usable / MIN_STRIDE).floor() as usize)
        .max(2)
        .min(count.max(1));
    let stride = (usable / slots as f32).min(340.);
    (slots, stride, (stride - 72.).clamp(168., 218.))
}

pub(super) fn margin(viewport: f32) -> f32 {
    let (_, stride, card) = spacing(viewport, usize::MAX);
    (stride - card) / 2.
}

// The ordinary route represents a barrier. Rolling Epic admissions never
// form one. Review inputs can be a strict subset of the preceding batch.
fn barrier(from: &Column<'_>, to: &Column<'_>) -> bool {
    if from
        .workers
        .iter()
        .chain(&to.workers)
        .any(|n| n.kind == "story")
    {
        return false;
    }
    to.workers.iter().all(|n| {
        n.dependencies.as_ref().is_none_or(|parents| {
            !from.workers.is_empty() && from.workers.iter().all(|n| parents.contains(&n.key))
        })
    })
}

fn count_label(workers: &[&Node]) -> Option<String> {
    let phases: Vec<_> = workers
        .iter()
        .map(|n| labels::phase(labels::activity(n).0))
        .collect();
    if phases.contains(&labels::Phase::Unknown) {
        return None;
    }
    let count = workers.len();
    if phases.iter().all(|p| *p == labels::Phase::Proposed) {
        return Some(format!("{count} proposed"));
    }
    let done = phases
        .iter()
        .filter(|p| **p == labels::Phase::Finished)
        .count();
    Some(format!("{done} of {count} finished"))
}

pub(super) fn draw(t: &Trails, trace: &Trace, touch: bool) -> El {
    let cols = visible_columns(trace, &t.location);
    let parents: BTreeSet<_> = trace.nodes.iter().map(|n| n.parent.as_str()).collect();
    let [vw, vh] = t.map_size;
    let width = vw.max(MAP_MIN);
    let (capacity, stride, card_width) = spacing(width, cols.len());
    let gap = stride - card_width;
    let origin = (width - capacity as f32 * stride) * 0.5;
    let rows = bands(&cols, capacity);
    let used = rows.iter().map(|row| row.bounds.height()).sum::<f32>()
        + rows.len().saturating_sub(1) as f32 * ROW_GAP;
    let height = vh.max(used + 2. * MARGIN);
    let mut top = (height - used) * 0.5;
    let mut shape = terrain(width, height);
    let focus = t.focus().map(|f| &f.key);
    let mut cards = vec![];
    let mut tail = None;
    for band in &rows {
        let center = if rows.len() == 1 {
            band.bounds.route(height)
        } else {
            top + band.bounds.above
        };
        let mut previous = None;
        let mut adjacent: Vec<(&str, [f32; 2])> = vec![];
        for (slot, heading) in band.headings.iter().enumerate() {
            let i = band.start + slot;
            let c = &cols[i];
            let incoming = i > 0 && barrier(&cols[i - 1], c);
            let outgoing = i + 1 < cols.len() && barrier(c, &cols[i + 1]);
            let mut outputs = vec![];
            let last = slot + 1 == band.headings.len();
            let x = origin + slot as f32 * stride + gap * 0.5;
            let left = [x - gap * 0.5 + if slot == 0 { 18. } else { 0. }, center];
            let right = [
                x + card_width + gap * 0.5 - if last { 18. } else { 0. },
                center,
            ];
            if slot == 0
                && let Some(end) = tail.take()
            {
                shape = turn(shape, end, left, top - ROW_GAP / 2.);
            }
            if last && outgoing {
                tail = Some(right);
            }
            if let Some((stage, span, local)) = *heading {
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
                if c.stage.is_none() {
                    cards.push(
                        label(format!("{} · continued", step_title(stage)))
                            .w(stride - 40.)
                            .truncate()
                            .absolute(x, header_y + 24.),
                    );
                } else {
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
            }
            if c.workers.len() > 1
                && trace.older.is_none()
                && t.location.pages.is_empty()
                && trace.run.completed_children == 0
                && let Some(count) = count_label(&c.workers)
            {
                let count_y = center - Bounds::stack(c.workers.len(), false).above + 7.;
                cards.push(
                    label(count)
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
            // One admission can fan out without forming a completion barrier.
            let admission =
                parallel && group.iter().all(|n| n.kind == "story" && n.batch.is_some());
            for (j, n) in group.iter().enumerate() {
                let y = center + (j as f32 - (group.len() - 1) as f32 * 0.5) * PITCH;
                let selected = focus == Some(&n.key);
                let tone = color(if selected {
                    theme::ACCENT
                } else {
                    ink(labels::activity(n).0)
                })
                .alpha(if selected { 1. } else { 0.72 });
                let start = if parallel {
                    left
                } else {
                    previous.unwrap_or(left)
                };
                if incoming || admission {
                    shape = curve(shape, start, [x, y], tone);
                } else if let Some(parents) = &n.dependencies {
                    // Across a wrap or a fold use the named inputs in Details.
                    // Never route a line through unrelated intervening cards.
                    for (key, source) in &adjacent {
                        if parents.iter().any(|p| p == key) {
                            shape = curve(shape, *source, [x, y], tone);
                        }
                    }
                }
                let pending = labels::phase(labels::activity(n).0) != labels::Phase::Finished;
                let end = [x + card_width, y];
                outputs.push((n.key.as_str(), end));
                if outgoing && (parallel || last || cols[i + 1].workers.len() > 1) {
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
            adjacent = outputs;
            if (incoming || admission) && parallel {
                shape = shape.rounded_rect(
                    [left[0] - 4., center - 4., 8., 8.],
                    4.,
                    color(theme::MUTED),
                );
            }
            if outgoing && parallel {
                shape = shape.rounded_rect(
                    [right[0] - 4., center - 4., 8., 8.],
                    4.,
                    color(theme::MUTED),
                );
            }
        }
        top += band.bounds.height() + ROW_GAP;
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
    map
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
    let groups = visible_columns(trace, &t.location);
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
    fn partial_inputs_and_rolling_slots_are_not_barriers() {
        let mut workers = vec![
            step("critic", "review", Some(1)),
            step("walkthrough", "review", Some(1)),
            step("verifier", "review", Some(2)),
        ];
        workers[2].dependencies = Some(vec!["critic".into()]);
        let joins = |nodes: &[Node]| {
            let cols = columns(nodes, &BTreeSet::new());
            barrier(&cols[0], &cols[1])
        };
        assert!(!joins(&workers));
        workers[2]
            .dependencies
            .as_mut()
            .unwrap()
            .push("walkthrough".into());
        assert!(joins(&workers));
        workers[0].kind = "story".into();
        assert!(!joins(&workers));
        for worker in &mut workers {
            worker.state = "proposed".into();
        }
        let count = |nodes: &[Node]| count_label(&nodes.iter().collect::<Vec<_>>());
        assert_eq!(count(&workers).as_deref(), Some("3 proposed"));
        workers[0].state = "approved".into();
        assert_eq!(count(&workers).as_deref(), Some("0 of 3 finished"));
        workers[0].state = "running".into();
        workers[0].child_state = "complete".into();
        assert_eq!(count(&workers).as_deref(), Some("1 of 3 finished"));
        workers[1].state = "custom".into();
        assert_eq!(count(&workers), None);
    }

    #[test]
    fn junction_layout_keeps_the_waiting_slot_at_each_scale() {
        for count in [3, 36, 50] {
            let mut nodes = vec![step("dispatch", "", None)];
            for i in 0..count {
                let mut child = step(&format!("slot-{i}"), "dispatch", Some(i / 3));
                child.child = format!("feature-{i}");
                child.state = if i + 1 == count {
                    "waiting"
                } else {
                    "complete"
                }
                .into();
                nodes.push(child);
            }
            for folded in [false, true] {
                // Mirror the payload shapes checked in the server paging proof.
                if folded && count > 6 {
                    nodes.retain(|n| n.state != "complete");
                }
                let start = std::time::Instant::now();
                let cols = columns(&nodes, &BTreeSet::new());
                let rows = bands(&cols, spacing(520., cols.len()).0);
                let elapsed = start.elapsed();
                let cards = cols.iter().flat_map(|c| &c.workers).collect::<Vec<_>>();
                assert_eq!(
                    cards.len(),
                    if folded && count > 6 {
                        1
                    } else {
                        count as usize
                    }
                );
                assert_eq!(cards.last().unwrap().state, "waiting");
                assert!(cols.iter().all(|c| c.workers.len() <= 3));
                eprintln!(
                    "Junction layout {count} folded={folded} cards={} rows={} {elapsed:?}",
                    cards.len(),
                    rows.len()
                );
            }
        }
    }

    #[test]
    fn history_follows_progress_and_preserves_inspection() {
        let mut trace = Trace::default();
        trace.run.kind = "feature".into();
        for (i, state) in ["failed", "interrupted", "complete", "running", "waiting"]
            .iter()
            .enumerate()
        {
            let key = format!("stage-{i}");
            let mut stage = step(&key, "", None);
            stage.state = state.to_string();
            trace.nodes.push(stage);
            trace.nodes.push(step(&format!("worker-{i}"), &key, None));
        }
        let mut location = Location::default();
        let open = |trace: &Trace, location: &Location| {
            visible_columns(trace, location)
                .into_iter()
                .map(|c| !c.workers.is_empty())
                .collect::<Vec<_>>()
        };
        assert_eq!(open(&trace, &location), [false, false, false, true, true]);
        location.expand("stage-0");
        location.node = Some("worker-1".into());
        trace.nodes[6].state = "complete".into();
        let restored = serde_json::from_value(json!(location)).unwrap();
        assert_eq!(open(&trace, &restored), [true, true, false, false, true]);
        trace.nodes[4].state = "running".into();
        assert_eq!(open(&trace, &restored), [true, true, true, false, true]);
    }

    #[test]
    fn feature_heading_keeps_story_and_shortens_the_goal_at_a_word() {
        let mut run = Run::default();
        run.kind = "feature".into();
        run.story = "ABC-123".into();
        run.title = "Add tests for the local stack using real sandbox accounts and data".into();
        assert_eq!(
            run_name(&run),
            "ABC-123 · Add tests for the local stack using real…"
        );
        run.title = "ABC-123 · Short goal".into();
        assert_eq!(run_name(&run), run.title);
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
        let layout = bands(&cols, cols.len())[0].bounds;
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
    fn wraps_at_stage_boundaries_and_keeps_parallel_work_together() {
        let nodes = [
            step("a", "", None),
            step("one", "a", None),
            step("two", "a", None),
            step("b", "", None),
            step("three", "b", Some(1)),
            step("four", "b", Some(1)),
            step("five", "b", None),
            step("c", "", None),
            step("six", "c", None),
            step("seven", "c", None),
            step("eight", "c", None),
            step("nine", "c", None),
        ];
        let cols = columns(&nodes, &BTreeSet::new());
        let rows = bands(&cols, 3);
        assert_eq!(
            rows.iter().map(|r| r.start).collect::<Vec<_>>(),
            [0, 2, 4, 7]
        );
        assert_eq!(rows[1].bounds.height(), Bounds::stack(2, true).height());
        assert_eq!(rows[3].headings[0].unwrap().0.key, "c");
        assert_eq!(bands(&cols, 8).len(), 1);
    }

    #[test]
    fn the_narrowest_map_fits_two_complete_columns() {
        for width in [480., 481., 488., 526.] {
            let (slots, stride, card) = spacing(width, 6);
            assert_eq!(slots, 2);
            assert!((width - stride * 2.) / 2. >= 18.);
            assert!(card >= 168.);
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
        assert_eq!(bands(&cols, cols.len())[0].bounds.height(), CARD_HEIGHT);
    }
}
