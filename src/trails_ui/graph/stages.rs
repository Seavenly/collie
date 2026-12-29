//! Jump between recorded stages and standalone results on this history page.
use super::*;

// Track the viewport locally while scrolling. Rebuild the pane only
// when an arrow needs to appear or disappear.
#[derive(Default)]
pub(in crate::trails_ui) struct Strip {
    scroll: std::rc::Rc<std::cell::Cell<[f32; 2]>>,
    edges: [bool; 2],
}

impl Strip {
    pub(in crate::trails_ui) fn poll(&mut self) -> bool {
        let [x, max] = self.scroll.get();
        let edges = [x > 0.5, max - x > 0.5];
        std::mem::replace(&mut self.edges, edges) != edges
    }
}

fn browse(right: bool, touch: bool, stride: f32) -> El {
    let (key, name, icon) = if right {
        (
            "trail-stages-next",
            "Show later stages",
            ActionIcon::NextPage,
        )
    } else {
        (
            "trail-stages-prev",
            "Show earlier stages",
            ActionIcon::PreviousPage,
        )
    };
    let size = controls::target_size(touch, 28.);
    let arrow = controls::icon_button(key, name, icon, touch, move |s, tx| {
        // A direct swipe may leave a partial stage on either edge.
        let [x, max] = s.trails.stages.scroll.get();
        let index = if right {
            ((x + 0.5) / stride).floor() + 1.
        } else {
            ((x - 0.5) / stride).ceil() - 1.
        };
        tx.scroll_to_x("trail-stages", (index * stride).clamp(0., max));
    })
    .tab_index(-1)
    .keyboard_focus_only();
    el().key(format!("{key}-edge"))
        .w(size)
        .fill(color(theme::PANEL))
        .center()
        .pin(
            (!right).then_some(0.),
            Some(0.),
            right.then_some(0.),
            Some(0.),
        )
        .child(arrow)
}

fn stages(trace: &Trace) -> impl Iterator<Item = &Node> + Clone {
    trace
        .nodes
        .iter()
        .filter(|n| n.kind == "stage" || n.parent.is_empty())
}

fn marker(stage: &Node, selected: bool) -> El {
    let tone = color(ink(&stage.state));
    let mut mark = el().size(13., 13.).center().radius(7.).a11y_hidden();
    if selected {
        let key = format!("trail-jump-{}", stage.key);
        mark = mark
            .key(format!("trail-current-{}", stage.key))
            .border(1.5, color(theme::ACCENT))
            .on_mount(move |_: &mut State, tx| tx.scroll_into_view_in("trail-stages", key.clone()));
    }
    mark.child(
        el().size(7., 7.)
            .radius(if stage.state == "waiting" { 1.5 } else { 4. })
            .fill(tone),
    )
}

pub(super) fn view(t: &Trails, trace: &Trace, width: f32, touch: bool) -> Option<El> {
    if trace
        .nodes
        .iter()
        .all(|n| n.kind == "step" && n.parent.is_empty() && n.key != "report")
    {
        return None;
    }
    let stages = stages(trace);
    let count = stages.clone().count();
    if count < 2 {
        return None;
    }
    let size = controls::target_size(touch, 28.);
    // Each stage has 32 points for marker and padding, plus a 16-point
    // separator. At the two ends, replace one separator with 20 points.
    let natural = stages
        .clone()
        .map(|n| {
            rune::text::measure(&step_title(n), &[], font(12., 550.), None)
                .0
                .ceil()
                .min(140.)
                + 48.
        })
        .sum::<f32>()
        + 4.;
    let overflow = natural > width;
    let available = width - 2. * size;
    let preferred = if touch { 152. } else { 190. };
    let slots = ((available + 16.) / preferred).floor().max(1.);
    let slot = ((available + 16.) / slots) - 16.;
    let label_width = if overflow { slot - 34. } else { 140. };
    let edge = if overflow { 0. } else { 10. };
    let current = t.focus().and_then(|n| {
        if n.kind == "stage" || n.parent.is_empty() {
            return Some(n.key.as_str());
        }
        ancestors(trace, &n.key).last()
    });
    let selected = stages.clone().position(|n| Some(n.key.as_str()) == current);
    let scroll = t.stages.scroll.clone();
    let mut strip = row()
        .key("trail-stages")
        .role("navigation")
        .focus_group()
        .label("Recorded stages on this page")
        .items_center()
        .grow(1.)
        .min_w(0.)
        .h(secondary_height(touch))
        .scroll_x()
        .scroll_x_wheel(true)
        .on_scroll_offset(move |pos| scroll.set([pos.offset[0], pos.max[0]]))
        .child(el().w(edge).shrink_by(0.))
        .on_layout_tx(move |s: &mut State, _, tx| {
            // A wider strip can show the selection while still cutting off
            // both edge labels. Keep the nearest whole group on resize.
            if overflow && let Some(index) = selected {
                let stride = slot + 16.;
                let x = s.trails.stages.scroll.get()[0];
                let first = (index + 1).saturating_sub(slots as usize);
                let last = index.min(count.saturating_sub(slots as usize));
                let start = (x / stride).round().clamp(first as f32, last as f32);
                tx.scroll_to_instant("trail-stages", start * stride, 0.);
            }
            tx.live_only();
        });
    for (i, stage) in stages.enumerate() {
        if i > 0 {
            strip = strip.child(
                controls::action_icon(ActionIcon::NextPage, color(theme::MUTED)).shrink_by(0.),
            );
        }
        let selected = current == Some(&stage.key);
        let key = stage.key.clone();
        let title = step_title(stage);
        let description = labels::pair(&title, labels::name(&stage.state));
        let mut jump = chrome_button(&format!("trail-jump-{key}"), "", selected, move |s, tx| {
            let t = &mut s.trails;
            t.location.folded.remove(&key);
            if !selected {
                select_step(t, &key, tx);
            }
            t.reveal(tx);
            tx.focus("trail-graph", tx.by_keys());
        })
        .focus_selected(selected)
        .label(&description)
        .help(&description)
        .h(if touch { 44. } else { 28. })
        .px(7.)
        .gap(5.)
        .shrink_by(0.)
        .hover(color(theme::option_hover(selected)))
        .child(marker(stage, selected))
        .child(
            text(title)
                .font(font(12., 550.))
                .max_w(label_width)
                .truncate()
                .color(color(if selected { theme::TEXT } else { theme::PROSE })),
        );
        if overflow {
            jump = jump.w(slot).justify_center();
        }
        if selected {
            jump = jump.current(rune::Current::Step);
        }
        strip = strip.child(jump);
    }
    Some(
        row()
            .w_full()
            .px(if overflow { size } else { 0. })
            .child(strip.child(el().w(edge).shrink_by(0.)))
            .children(
                [false, true]
                    .into_iter()
                    .filter(|&right| overflow && t.stages.edges[right as usize])
                    .map(|right| browse(right, touch, slot + 16.)),
            ),
    )
}
