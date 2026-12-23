use std::collections::HashMap;

use collie::epic::{Model, Status, Story};
use rune::{Color, El, LineCap, Path, Shape, canvas, col, el, row, text};

use crate::{
    State, theme,
    ui::{color, font, label},
};

const MIN_WIDTH: f32 = 192.0;
const MAX_WIDTH: f32 = 300.0;
const HEIGHT: f32 = 82.0;
const MIN_GAP: f32 = 36.0;
const MAX_GAP: f32 = 80.0;
const V_GAP: f32 = 10.0;
const PADDING: f32 = 16.0;
const TITLES: f32 = 28.0;
// Preload one card and a margin. Recenter only after a card's worth of travel.
const OVERSCAN: f32 = MIN_WIDTH + 96.0;

pub(super) const VIRTUALIZE_ABOVE: usize = 64;

pub(super) struct Viewport {
    rect: [f32; 4],
    canvas: [f32; 2],
    region: [f32; 4],
}

impl Default for Viewport {
    fn default() -> Self {
        Self {
            rect: [0.0; 4],
            canvas: [0.0; 2],
            region: [0.0, 0.0, 1024.0, 768.0],
        }
    }
}

impl Viewport {
    pub(super) fn place(&mut self, rect: [f32; 4]) -> bool {
        self.rect = rect;
        self.update_region()
    }

    fn scroll(&mut self, canvas: [f32; 2]) -> bool {
        self.canvas = canvas;
        self.update_region()
    }

    fn update_region(&mut self) -> bool {
        let [x, y, width, height] = self.rect;
        let left = (x - self.canvas[0]).max(0.0);
        let top = (y - self.canvas[1]).max(0.0);
        let next = [
            left - OVERSCAN,
            top - OVERSCAN,
            left + width + OVERSCAN,
            top + height + OVERSCAN,
        ];
        // Compare to the last mounted edges, not the previous input event.
        // Small scrolls accumulate, and a resize can move just the far edges.
        if next.iter().zip(self.region).all(|(new, old)| (new - old).abs() < MIN_WIDTH) {
            return false;
        }
        self.region = next;
        true
    }

    fn intersects(&self, a: [f32; 2], b: [f32; 2]) -> bool {
        let [left, top, right, bottom] = self.region;
        a[0].min(b[0]) <= right
            && a[0].max(b[0]) >= left
            && a[1].min(b[1]) <= bottom
            && a[1].max(b[1]) >= top
    }
}

pub(super) struct Wave<'a> {
    number: usize,
    heading: String,
    pub stories: Vec<&'a str>,
}

pub(super) fn waves(model: &Model, hide_done: bool) -> Vec<Wave<'_>> {
    let mut number = 0;
    model
        .waves
        .iter()
        .enumerate()
        .filter_map(|(index, keys)| {
            let stories = keys
                .iter()
                .filter_map(|key| {
                    let story = model.stories.get(key)?;
                    (story.follow_up || !hide_done || story.status != Status::Done)
                        .then_some(key.as_str())
                })
                .collect::<Vec<_>>();
            let first = model.stories.get(*stories.first()?)?;
            let heading = if first.follow_up {
                "Follow-ups".to_owned()
            } else if stories
                .iter()
                .all(|key| model.stories[*key].status == Status::Done)
            {
                "Done".to_owned()
            } else {
                number += 1;
                format!("Wave {number}")
            };
            Some(Wave {
                number: index + 1,
                heading,
                stories,
            })
        })
        .collect()
}

fn horizontal_fit(available: f32, wave_count: usize) -> (f32, f32) {
    let gaps = wave_count.saturating_sub(1) as f32;
    let waves = wave_count.max(1) as f32;
    let inner = (available - 2.0 * PADDING).max(0.0);
    let width = ((inner - gaps * MIN_GAP) / waves).clamp(MIN_WIDTH, MAX_WIDTH);
    let gap = ((inner - waves * width) / gaps.max(1.0)).clamp(MIN_GAP, MAX_GAP);
    (width, gap)
}

fn problem(story: &Story) -> bool {
    !story.follow_up
        && (story.status == Status::Stuck
            || story.evidence_problem.unwrap_or_else(|| {
                story.status == Status::Built
                    && story
                        .review
                        .as_ref()
                        .is_some_and(|review| review.status == "changes_requested")
            }))
}

fn human_task(story: &Story) -> bool {
    story.status == Status::You && story.label.as_deref() == Some("human-only")
}

pub(super) fn evidence_tone(story: &Story) -> Color {
    color(if problem(story) {
        theme::ERROR_TEXT
    } else if !story.follow_up
        && story.status == Status::You
        && (!human_task(story) || story.slack == Some(0))
    {
        theme::WORKING
    } else {
        theme::PROSE
    })
}

pub(super) fn progress(model: &Model, actions: Option<El>, show_queue: bool) -> El {
    let count = |status| super::count(model, status);
    let total = model.entry.total;
    let done = count(Status::Done);
    let summary = format!("{done}/{total} done");
    let breakdown = Status::ALL
        .into_iter()
        .filter(|&status| status != Status::Done && count(status) > 0)
        .map(|status| format!("{} {}", count(status), status.label().to_lowercase()))
        .collect::<Vec<_>>()
        .join(" · ");
    let track = row()
        .key("epic-completion")
        .role("progressbar")
        .label("Stories completed")
        .a11y_value(format!("{done} of {total} stories done"))
        .w_full()
        .h(4.0)
        .radius(2.0)
        .clip_rounded(2.0)
        .fill(color(theme::BORDER));
    let track = if total == 0 {
        track
    } else {
        track.range_value(done.min(total) as f64, 0.0, total as f64)
    };
    let track = track.children((done > 0 && total > 0).then(|| {
        el().key("epic-completion-fill")
            .h_full()
            .w_frac(done.min(total) as f32 / total as f32)
            .fill(color(theme::LINK))
    }));
    let needs_you = if !show_queue { count(Status::You) } else { 0 };
    let stuck = if !show_queue { count(Status::Stuck) } else { 0 };
    let summary_row = row()
        .key("epic-progress-summary")
        .grow(1.0)
        .min_w(0.0)
        .items_center()
        .flex_wrap()
        .gap(9.0)
        .py(6.0)
        .child(
            text(summary)
                .font(crate::ui::type_scale::emphasis())
                .color(color(theme::TEXT)),
        )
        .children((needs_you > 0).then(|| {
            let verb = if needs_you == 1 { "needs" } else { "need" };
            label(format!("{needs_you} {verb} you")).color(color(theme::ACCENT_TEXT))
        }))
        .children(
            (stuck > 0).then(|| label(format!("{stuck} stuck")).color(color(theme::ERROR_TEXT))),
        );
    let summary_row = if breakdown.is_empty() {
        summary_row
    } else {
        summary_row.help(breakdown)
    };
    col()
        .w_full()
        .px(12.0)
        .pb(5.0)
        .child(row().w_full().items_center().gap(4.0).child(summary_row).children(actions))
        .child(track)
}

pub(super) fn legend() -> El {
    let edge = |name: &str, explanation: &str, stacked: bool| {
        let tone = color(if stacked { theme::DONE } else { theme::MUTED });
        let shape = if stacked {
            Shape::new().line([0.0, 5.0], [20.0, 5.0], 1.7, LineCap::Round, tone)
        } else {
            dashed(Shape::new(), [0.0, 5.0], [20.0, 5.0], 10.0, tone, None)
        };
        row()
            .gap(5.0)
            .items_center()
            .child(canvas(shape).size(21.0, 10.0))
            .child(label(name).truncate())
            .help(explanation)
    };
    row()
        .key("epic-edge-legend")
        .gap(10.0)
        .items_center()
        .child(edge(
            "Stacked",
            "The later story builds on this branch",
            true,
        ))
        .child(edge(
            "Waits",
            "The later story waits for this change to land",
            false,
        ))
}

// State owns the rail and tint. The next recommendation and keyboard
// selection are independent, so browsing never moves the NEXT marker.
fn state_color(story: &Story, next: bool) -> Option<theme::Role> {
    if story.follow_up {
        return None;
    }
    if problem(story) {
        return Some(theme::BLOCKED);
    }
    match story.status {
        Status::Building | Status::Jira => Some(theme::HOST_BLUE),
        Status::Built => Some(theme::HOST_VIOLET),
        Status::Pr => Some(theme::HOST_MINT),
        Status::You if next || !human_task(story) || story.slack == Some(0) => Some(theme::WORKING),
        Status::Done => Some(theme::DONE),
        _ => None,
    }
}

fn card_fill(base: Color, mut tone: Color, done: bool) -> Color {
    // Rune blends in linear light. Lift dark inks on paper themes so each
    // tint still carries its hue instead of darkening the card to gray.
    let dark = theme::active().is_dark();
    if !dark {
        let peak = tone.r.max(tone.g).max(tone.b).max(0.001);
        tone.r /= peak;
        tone.g /= peak;
        tone.b /= peak;
    }
    let weight = if dark { 0.055 } else { 0.14 };
    base.mix(tone, if done { weight * 0.35 } else { weight })
}

fn review_pending(story: &Story) -> bool {
    story.status == Status::Built
        && story
            .review
            .as_ref()
            .is_some_and(|r| matches!(r.status.as_str(), "review_ready" | "waiting" | "reviewing"))
}

fn build_progress(story: &Story, ink: Color) -> Option<El> {
    let run = story.run.as_ref()?;
    if story.status != Status::Building
        || story.follow_up
        || run.finished
        || run.unavailable
        || run.slices == 0
    {
        return None;
    }
    let done = run.done.min(run.slices);
    Some(
        row()
            .key(format!("epic-slices/{}", story.key))
            .pin(Some(10.0), None, Some(10.0), Some(4.0))
            .h(3.0)
            .radius(1.5)
            .fill(ink.alpha(0.22))
            .role("progressbar")
            .label("Build slices passed")
            .range_value(done as f64, 0.0, run.slices as f64)
            .a11y_value(format!("{done} of {} slices passed", run.slices))
            .children((done > 0).then(|| {
                el().h_full()
                    .radius(1.5)
                    .w_frac(done as f32 / run.slices as f32)
                    .fill(ink)
            })),
    )
}

fn card(
    story: &Story,
    current: bool,
    focused: bool,
    next: bool,
    [x, y]: [f32; 2],
    width: f32,
) -> El {
    let key = story.key.clone();
    let status = story.status;
    let available = !story.follow_up && human_task(story);
    let quiet = story.follow_up || matches!(status, Status::Done | Status::Blocked);
    let tint = state_color(story, next).map(color);
    let base = color(if current {
        theme::SELECTED
    } else if quiet {
        theme::PANEL
    } else {
        theme::CHROME
    });
    let fill = tint.map_or(base, |tone| card_fill(base, tone, status == Status::Done));
    let hover = if current {
        fill
    } else {
        fill.mix(color(theme::OPTION_HOVER), 0.35)
    };
    let surface = if (fill.luminance() > hover.luminance()) == theme::active().is_dark() {
        fill
    } else {
        hover
    };
    let readable = |ink| crate::ui::readable_ink(ink, surface, 4.5);
    let ink =
        readable(tint.unwrap_or_else(|| color(if quiet { theme::MUTED } else { theme::PROSE })));
    let caption = if !story.follow_up && review_pending(story) {
        "Local review"
    } else {
        story_caption(story)
    };
    let accent = color(theme::ACCENT);
    let border = if next {
        accent
    } else if current && focused {
        color(theme::LINK)
    } else {
        tint.map_or(color(theme::BORDER), |c| fill.mix(c, 0.20))
    };
    let words = if available && matches!(story.needs.as_str(), "" | "human-only") {
        impact(story).unwrap_or_else(|| story.words.clone())
    } else if status == Status::You {
        first_step(story).to_owned()
    } else if story.stackable {
        "Can build with stacking".into()
    } else if status != Status::Done && status != Status::Pr {
        if let Some(pull) = &story.pr {
            format!("#{} · {}", pull.number, story.words)
        } else {
            story.words.clone()
        }
    } else {
        story.words.clone()
    };
    col()
        .key(format!("epic-story/{key}"))
        .absolute(x, y)
        .size(width, HEIGHT)
        .px(9.0)
        .py(6.0)
        .gap(3.0)
        .radius(6.0)
        .border(if next { 1.5 } else { 1.0 }, border)
        .fill(fill)
        .hover(hover)
        .role("button")
        .checked(current)
        .label(format!(
            "{}{} · {} · {} · {}",
            if next { "Next action · " } else { "" },
            story.key,
            story.title,
            caption,
            words
        ))
        .on_press_tx(crate::journal::press(
            "epic-story",
            move |s: &mut State, tx| s.choose_story(&key, tx),
        ))
        .children((current && (next || !focused)).then(|| {
            el().key(format!("epic-selection/{}", story.key))
                .pin(Some(-4.0), Some(-4.0), Some(-4.0), Some(-4.0))
                .radius(8.0)
                .border(
                    1.0,
                    color(if focused {
                        theme::LINK
                    } else {
                        theme::PANE_FOCUS
                    }),
                )
        }))
        .children(tint.map(|tone| {
            el().key(format!("epic-rail/{}", story.key))
                .pin(Some(0.0), Some(7.0), None, Some(7.0))
                .w(if status == Status::Done { 2.0 } else { 3.0 })
                .radius(1.5)
                .fill(tone)
        }))
        .child(
            row()
                .key(format!("epic-heading/{}", story.key))
                .w_full()
                .h(15.0)
                .gap(6.0)
                .items_center()
                .child(
                    text(&story.key)
                        .font(font(10.0, 600.0).mono())
                        .color(readable(color(theme::PROSE)))
                        .truncate(),
                )
                .child(
                    text(caption)
                        .key(format!("epic-state/{}", story.key))
                        .font(font(10.5, 650.0))
                        .color(ink)
                        .min_w(0.0)
                        .grow(1.0)
                        .truncate()
                        .help_when_truncated(caption),
                )
                .children(next.then(|| {
                    text("NEXT")
                        .key(format!("epic-next/{}", story.key))
                        .font(font(9.5, 750.0))
                        .color(crate::ui::readable_ink(color(theme::PANEL), accent, 4.5))
                        .fill(accent)
                        .px(4.0)
                        .py(1.0)
                        .radius(3.0)
                        .help("Next action · N")
                }))
                .children((!next && story.slack == Some(0)).then(|| {
                    label("critical")
                        .font(font(10.0, 500.0))
                        .color(readable(color(theme::MUTED)))
                        .help("On a longest remaining dependency chain")
                })),
        )
        .child(
            text(&story.title)
                .key(format!("epic-story-title/{}", story.key))
                .font(font(12.0, 600.0))
                .color(readable(color(if quiet && !current {
                    theme::PROSE
                } else {
                    theme::TEXT
                })))
                .min_w(0.0)
                .max_lines(2)
                .help_when_truncated(&story.title),
        )
        .child(
            text(&words)
                .key(format!("epic-story-progress/{}", story.key))
                .font(font(10.0, 500.0))
                .color(readable(if quiet && !current {
                    color(theme::MUTED)
                } else {
                    evidence_tone(story)
                }))
                .truncate()
                .help_when_truncated(&words),
        )
        .children(build_progress(story, ink))
}

pub(super) fn view(
    model: &Model,
    waves: &[Wave<'_>],
    selected: Option<&str>,
    focused: bool,
    available: f32,
    viewport: Option<&Viewport>,
) -> El {
    let (width, gap) = horizontal_fit(available, waves.len());
    let column_x = |column| PADDING + column as f32 * (width + gap);
    let mut layout = HashMap::new();
    let mut content = col().key("epic-canvas").size(
        column_x(waves.len().saturating_sub(1)) + width + PADDING,
        TITLES
            + PADDING
            + waves
                .iter()
                .map(|wave| wave.stories.len())
                .max()
                .unwrap_or(0) as f32
                * (HEIGHT + V_GAP),
    );
    if viewport.is_some() {
        content = content.on_layout_tx(|s: &mut State, [x, y, _, _], tx| {
            if !s.epic.graph_viewport.scroll([x, y]) {
                tx.live_only();
            }
        });
    }
    for (column, wave) in waves.iter().enumerate() {
        let x = column_x(column);
        for (line, key) in wave.stories.iter().enumerate() {
            let y = TITLES + line as f32 * (HEIGHT + V_GAP);
            layout.insert(*key, [x, y]);
        }
    }
    let mut links = Shape::new();
    for edge in &model.edges {
        let (Some(&from), Some(&to)) = (
            layout.get(edge.source.as_str()),
            layout.get(edge.target.as_str()),
        ) else {
            continue;
        };
        // Completed stories share one column. Historical links within it
        // would run backwards through cards. They remain in Story details.
        if from[0] == to[0] && model.stories[&edge.target].status == Status::Done {
            continue;
        }
        let a = [from[0] + width, from[1] + HEIGHT / 2.0];
        let b = [to[0], to[1] + HEIGHT / 2.0];
        if viewport.is_some_and(|viewport| !viewport.intersects(a, b)) {
            continue;
        }
        let active =
            selected == Some(edge.source.as_str()) || selected == Some(edge.target.as_str());
        let ink = color(if active {
            theme::ACCENT
        } else if edge.stacked {
            theme::DONE
        } else if model.stories[&edge.source].slack == Some(0)
            && model.stories[&edge.target].slack == Some(0)
            && (b[0] - a[0] - gap).abs() < 1.0
        {
            theme::LINK
        } else if b[0] - a[0] > gap + 1.0 {
            theme::BORDER
        } else {
            theme::MUTED
        });
        let middle = (a[0] + b[0]) * 0.5;
        let path = Path::new()
            .move_to(a)
            .cubic_to([middle, a[1]], [middle, b[1]], b);
        if edge.stacked {
            links = links.stroke_path(&path, 1.7, LineCap::Round, ink);
        } else {
            links = dashed(links, a, b, middle, ink, viewport);
        }
    }
    content = content.child(canvas(links).absolute(0.0, 0.0).w_full().h_full());
    for (column, wave) in waves.iter().enumerate() {
        let x = column_x(column);
        if viewport.is_none_or(|viewport| viewport.intersects([x, 8.0], [x + width, TITLES])) {
            content = content.child(
                text(format!("{} · {}", wave.heading, wave.stories.len()))
                    .key(format!("epic-wave/{}", wave.number))
                    .absolute(x, 8.0)
                    .font(font(10.0, 600.0).mono())
                    .color(color(theme::MUTED)),
            );
        }
        for key in &wave.stories {
            let [x, y] = layout[key];
            // An offscreen keyboard selection needs a laid-out target for the scroll request.
            if selected != Some(*key)
                && viewport
                    .is_some_and(|viewport| !viewport.intersects([x, y], [x + width, y + HEIGHT]))
            {
                continue;
            }
            let story = &model.stories[*key];
            content = content.child(card(
                story,
                selected == Some(*key),
                focused,
                model.actions.first().is_some_and(|next| next == key),
                [x, y],
                width,
            ));
        }
    }
    content
}

/// Dependency links are dashed by distance along the curve, so a link to the
/// next wave and one across the whole epic share one pattern.
const DASH: f32 = 4.0;
const GAP: f32 = 4.0;
const DASH_WIDTH: f32 = 1.1;

fn dashed(
    shape: Shape,
    a: [f32; 2],
    b: [f32; 2],
    middle: f32,
    ink: Color,
    viewport: Option<&Viewport>,
) -> Shape {
    // A link across the whole epic has hundreds of dashes; draw the ones in view.
    dashes(a, b, middle)
        .into_iter()
        .filter(|dash| {
            viewport.is_none_or(|viewport| viewport.intersects(dash[0], dash[dash.len() - 1]))
        })
        .fold(shape, |shape, dash| shape.stroke(dash, DASH_WIDTH, ink))
}

/// The dashes of the link from `a` to `b`, each a polyline along the curve.
fn dashes(a: [f32; 2], b: [f32; 2], middle: f32) -> Vec<Vec<[f32; 2]>> {
    let point = |t: f32| {
        let u = 1.0 - t;
        [
            u.powi(3) * a[0] + 3.0 * u * t * middle + t.powi(3) * b[0],
            u * u * (u + 3.0 * t) * a[1] + t * t * (t + 3.0 * u) * b[1],
        ]
    };
    // The curve is no longer than its control polygon, so these chords are
    // each under three points long and follow it closely.
    let samples = (((b[0] - a[0]).abs() + (b[1] - a[1]).abs()) / 3.0).ceil().max(1.0) as usize;
    let mut dashes = Vec::new();
    let mut dash = Some(vec![a]);
    let mut along = 0.0;
    let mut from = a;
    for i in 1..=samples {
        let to = point(i as f32 / samples as f32);
        loop {
            let left = (to[0] - from[0]).hypot(to[1] - from[1]);
            let room = if dash.is_some() { DASH - along } else { DASH + GAP - along };
            if left < room {
                along += left;
                if let Some(dash) = &mut dash {
                    dash.push(to);
                }
                from = to;
                break;
            }
            let f = room / left;
            let cut = [from[0] + (to[0] - from[0]) * f, from[1] + (to[1] - from[1]) * f];
            if let Some(mut done) = dash.take() {
                done.push(cut);
                dashes.push(done);
                along = DASH;
            } else {
                dash = Some(vec![cut]);
                along = 0.0;
            }
            from = cut;
        }
    }
    dashes.extend(dash.filter(|dash| dash.len() >= 2));
    dashes
}

#[test]
fn dependency_dashes_keep_one_length_on_every_link() {
    let length = |points: &[[f32; 2]]| -> f32 {
        points
            .windows(2)
            .map(|w| (w[1][0] - w[0][0]).hypot(w[1][1] - w[0][1]))
            .sum()
    };
    // A neighbour in the next wave, a long run across many waves, and a
    // steep S-curve down several rows.
    for (a, b) in [
        ([0.0, 0.0], [40.0, 0.0]),
        ([0.0, 0.0], [2400.0, 70.0]),
        ([0.0, 0.0], [180.0, 420.0]),
    ] {
        let middle = (a[0] + b[0]) * 0.5;
        let dashes = dashes(a, b, middle);
        assert!(dashes.len() >= 2, "{a:?} to {b:?}");
        let (last, whole) = dashes.split_last().unwrap();
        for dash in whole {
            assert!((length(dash) - DASH).abs() < 0.05, "{a:?} to {b:?}: dash {}", length(dash));
        }
        assert!(length(last) <= DASH + 0.05);
        for pair in dashes.windows(2) {
            let (end, start) = (pair[0][pair[0].len() - 1], pair[1][0]);
            let gap = (start[0] - end[0]).hypot(start[1] - end[1]);
            assert!(gap > GAP - 0.2 && gap < GAP + 0.05, "{a:?} to {b:?}: gap {gap}");
        }
        assert_eq!(dashes[0][0], a);
    }
}

#[test]
fn small_pan_reversals_keep_the_visible_graph_mounted() {
    let mut viewport = Viewport::default();
    viewport.place([0., 0., 390., 640.]);
    viewport.scroll([-256., -256.]);
    let mut rebuilds = 0;
    for delta in [-1., 1.].into_iter().cycle().take(16) {
        rebuilds += usize::from(viewport.scroll([-256. + delta, -256. - delta]));
    }
    assert_eq!(rebuilds, 0, "A slight reversal should stay inside the preloaded area");
    assert!(viewport.scroll([-1160., -820.]));
    assert!(viewport.intersects([1160., 820.], [1160., 820.]));
    assert!(!viewport.intersects([0., 0.], [192., 75.]));
    viewport.place([0., 0., 900., 750.]);
    assert!(viewport.intersects([2060., 1570.], [2060., 1570.]));
}

fn first_step(story: &Story) -> &str {
    story
        .words
        .split([';', '\n'])
        .find(|part| !part.trim().is_empty())
        .unwrap_or(&story.words)
        .trim()
}

pub(super) fn impact(story: &Story) -> Option<String> {
    let mut message = match story.slack? {
        0 => "Critical path".to_owned(),
        1 => "1 wave of slack".to_owned(),
        n => format!("{n} waves of slack"),
    };
    if let Some(n @ 1..) = story.unblocks {
        message.push_str(&format!(" · Unblocks {n}"));
    }
    Some(message)
}

pub(super) fn story_caption(story: &Story) -> &'static str {
    match (story.follow_up, story.status, story.label.as_deref()) {
        (true, _, _) => "Follow-up",
        (_, Status::You, Some("human-only")) => "Human task",
        (_, Status::You, Some("human-gate")) => "Gate pending",
        _ => story.status.label(),
    }
}

pub(super) fn queue(s: &State, model: &Model, touch: bool) -> Option<El> {
    // Leave the compact legacy summary in place for older servers.
    if model.actions.is_empty()
        && !model
            .stories
            .values()
            .any(|story| story.follow_up || story.stackable || story.slack.is_some())
    {
        return None;
    }
    let mut by_group = HashMap::<_, Vec<_>>::new();
    for key in model.waves.iter().flatten() {
        let Some(story) = model.stories.get(key) else {
            continue;
        };
        let group = match (story.status, story.label.as_deref()) {
            _ if story.follow_up => "follow",
            (Status::Stuck, _) => "stuck",
            _ if story.stackable => "stack",
            _ if review_pending(story) => "review",
            (Status::Building, _) => "building",
            (Status::Jira, _) => "progress",
            (Status::Pr, _) => "pr",
            (Status::Built, _) => "built",
            (Status::You, Some("human-gate")) => "gate",
            (Status::You, Some("human-only")) => "human",
            (Status::Ready, _) => "ready",
            (Status::Blocked, _) => "blocked",
            _ if model.actions.contains(key) => "other",
            _ => continue,
        };
        by_group.entry(group).or_default().push(key);
    }
    if by_group.is_empty() {
        return None;
    }
    let mut groups = row()
        .w_full()
        .items_center()
        .scroll_x()
        .scroll_edge_fade(12.0);
    for (id, name, plural) in [
        ("gate", "gate pending", "gates pending"),
        ("stuck", "stuck", "stuck"),
        ("building", "building", "building"),
        ("progress", "in progress", "in progress"),
        ("review", "local review", "local reviews"),
        ("built", "built", "built"),
        ("pr", "PR open", "PRs open"),
        ("human", "human task", "human tasks"),
        ("ready", "ready", "ready"),
        ("stack", "stackable", "stackable"),
        ("other", "other action", "other actions"),
        ("blocked", "blocked", "blocked"),
        ("follow", "follow-up", "follow-ups"),
    ] {
        let Some(keys) = by_group.get(id) else {
            continue;
        };
        let n = keys.len();
        let index = keys
            .iter()
            .position(|k| Some(k.as_str()) == s.epic.selected.as_deref());
        let key = keys[index.map_or(0, |i| (i + 1) % n)].clone();
        let caption = format!("{n} {}", if n == 1 { name } else { plural });
        groups = groups.child(
            crate::ui::chrome_button(
                &format!("epic-queue/{id}"),
                &caption,
                index.is_some(),
                move |s, tx| s.choose_story(&key, tx),
            )
            .h(crate::ui::controls::target_size(touch, 24.0))
            .help(format!("Show next · {caption}")),
        );
    }
    Some(col().w_full().px(4.0).pb(5.0).child(groups))
}

#[test]
fn history_and_follow_ups_do_not_shift_remaining_wave_numbers() {
    use serde_json::json;
    let story = |key, status, follow_up| {
        json!({
            "key":key, "title":key, "status":status, "follow_up":follow_up,
            "tracker_status":"", "needs":"", "words":"", "tracked":true,
            "blockers":[], "blocks":[], "stacked_on":[]
        })
    };
    let model: Model = serde_json::from_value(json!({
        "key":"RUN-1", "title":"Run", "updated":1, "total":3,
        "waves":[["RUN-2"],["RUN-3"],["RUN-4"],["RUN-5"]],
        "stories":{
            "RUN-2":story("RUN-2","done",false),
            "RUN-3":story("RUN-3","you",false),
            "RUN-4":story("RUN-4","blocked",false),
            "RUN-5":story("RUN-5","done",true)
        },
        "counts":{}, "edges":[], "outside":[], "cycle":false, "issues":[]
    }))
    .unwrap();
    let headings = |hide| {
        waves(&model, hide)
            .into_iter()
            .map(|w| w.heading)
            .collect::<Vec<_>>()
    };
    assert_eq!(headings(true), ["Wave 1", "Wave 2", "Follow-ups"]);
    assert_eq!(headings(false), ["Done", "Wave 1", "Wave 2", "Follow-ups"]);
}

#[test]
fn card_cues_preserve_the_story_state_and_surface_failures() {
    use serde_json::json;
    let mut story: Story = serde_json::from_value(json!({
        "key":"RUN-1","title":"Deploy","status":"building","tracker_status":"",
        "needs":"","words":"Slice 3 of 5","tracked":true,
        "blockers":[],"blocks":[],"stacked_on":[],
        "run":{"id":"build","slices":5,"done":2,"failing":false,"finished":false}
    }))
    .unwrap();
    assert_eq!(state_color(&story, false), Some(theme::HOST_BLUE));
    assert!(build_progress(&story, Color::WHITE).is_some());
    story.run.as_mut().unwrap().unavailable = true;
    assert!(build_progress(&story, Color::WHITE).is_none());
    story.status = Status::Built;
    assert!(!review_pending(&story));
    story.review =
        Some(serde_json::from_value(json!({"health":"current","status":"reviewing"})).unwrap());
    assert!(review_pending(&story));
    assert_eq!(state_color(&story, false), Some(theme::HOST_VIOLET));
    story.status = Status::Pr;
    assert_eq!(state_color(&story, false), Some(theme::HOST_MINT));
    story.evidence_problem = Some(true);
    assert_eq!(state_color(&story, true), Some(theme::BLOCKED));
    assert_eq!(story_caption(&story), "PR open");
    story.follow_up = true;
    assert_eq!(state_color(&story, false), None);
}
