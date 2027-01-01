//! One folded Command frame for terminals and every document destination.
use super::{Drawer, color, controls::toolbar_button, compact_drawer_button, type_scale, with_availability};
use crate::{
    State,
    command_ui::{self, terminal_tools},
    theme,
};
use collie::backend::Target;
use rune::{El, col, row, text};

fn report_glyph() -> El {
    let ink = color(theme::MUTED);
    let outline = [
        [3., 1.],
        [10., 1.],
        [14., 5.],
        [14., 15.],
        [3., 15.],
        [3., 1.],
    ];
    let shape = outline.windows(2).fold(rune::Shape::new(), |shape, pair| {
        shape.line(pair[0], pair[1], 1.25, rune::LineCap::Round, ink)
    });
    let shape = shape
        .line([10., 1.], [10., 5.], 1.1, rune::LineCap::Round, ink)
        .line([10., 5.], [14., 5.], 1.1, rune::LineCap::Round, ink)
        .line([6., 8.], [11., 8.], 1.2, rune::LineCap::Round, ink)
        .line([6., 11.], [10., 11.], 1.2, rune::LineCap::Round, ink);
    rune::canvas(shape).size(16., 16.).a11y_hidden()
}

pub(crate) fn terminal_glyph() -> El {
    super::controls::action_icon(super::controls::ActionIcon::Terminal, color(theme::MUTED))
}

pub(super) fn report_button(s: &State, target: &Target, folded: bool) -> El {
    let owner = target.clone();
    with_availability(
        toolbar_button(
            "open-task-report",
            if folded { "" } else { "Report" },
            false,
            move |s, tx| terminal_tools::open_report(s, &owner, tx),
        )
        .children(folded.then(report_glyph))
        .label("Open task report")
        .help("Open the selected task’s report")
        .press_on_return(),
        cfg!(collie_webview) && s.server_worker.is_some(),
    )
}

pub(crate) fn frame(s: &State, body: El) -> El {
    let details = command_ui::inspector::folded_requests(s).unwrap_or_else(|| {
        compact_drawer_button(s, Drawer::Details, "mobile-details", "Details", true)
    });
    row()
        .key("app-header")
        .w_full()
        .min_w(0.)
        .h(44.)
        .px(4.)
        .gap(3.)
        .items_center()
        .fill(color(theme::CHROME))
        .child(compact_drawer_button(
            s,
            Drawer::Sessions,
            "mobile-sessions",
            "Sessions",
            true,
        ))
        .child(body.grow(1.).min_w(0.))
        .child(details)
}

fn actions(title: El, switch: Option<El>, menu: Option<El>) -> El {
    row()
        .h(44.)
        .items_center()
        .gap(3.)
        .child(title)
        .children(switch.map(|button| button.size(44., 44.).px(4.).shrink_by(0.)))
        .children(menu.map(|button| button.size(44., 44.).px(4.).shrink_by(0.)))
}

pub(crate) fn identity(heading: El, subtitle: El) -> El {
    col()
        .grow(1.)
        .min_w(0.)
        .child(heading.h(18.))
        .child(subtitle.h(15.))
}

pub(super) fn terminal(s: &State, catalog: &command_ui::Catalog<'_>, retry: bool) -> El {
    let target = s
        .snapshot
        .selected
        .as_ref()
        .expect("folded Command requires a selection");
    let report = (cfg!(collie_webview) || s.demo) && crate::reports::published(s, target).is_some();
    if crate::chat::visible(s) && !crate::chat::launching(s) {
        let wide = command_ui::pane_sizes::terminal_toolbar_width(s) >= 340.;
        let title = command_ui::terminal_switcher(s, catalog, retry, true);
        return frame(
            s,
            row()
                .h(44.)
                .items_center()
                .gap(3.)
                .child(title)
                .children(wide.then(|| {
                    crate::chat::button(s, true)
                        .size(44., 44.)
                        .px(4.)
                        .shrink_by(0.)
                }))
                .child(crate::chat::search_button(true))
                .child(crate::chat::menu_button(s, true)),
        )
        .on_layout_tx(command_ui::pane_sizes::layout_terminal_toolbar);
    }
    let switch = if crate::chat::active(s) {
        Some(crate::chat::button(s, true))
    } else if report {
        Some(report_button(s, target, true))
    } else if crate::terminal::shared_grid_needs_fit(s) {
        let help = terminal_tools::resize_help(s);
        let target = target.clone();
        Some(
            toolbar_button("resize-terminal-fit", "", false, move |s, tx| {
                terminal_tools::resize_here(s, &target, tx);
            })
            .label(&help)
            .help(&help)
            .child(fit_glyph()),
        )
    } else if !s.today.open && crate::chat::available(s) {
        Some(crate::chat::button(s, true))
    } else {
        None
    };
    let title = command_ui::terminal_switcher(s, catalog, retry, switch.is_some());
    frame(
        s,
        actions(title, switch, Some(terminal_tools::trigger(s, true))),
    )
    .on_layout_tx(command_ui::pane_sizes::layout_terminal_toolbar)
}

fn fit_glyph() -> El {
    let ink = color(theme::MUTED);
    let mut shape = rune::Shape::new();
    for (x, y, dx, dy) in [
        (1., 1., 4., 4.),
        (15., 1., -4., 4.),
        (1., 15., 4., -4.),
        (15., 15., -4., -4.),
    ] {
        shape = shape
            .line([x, y], [x + dx, y], 1.4, rune::LineCap::Round, ink)
            .line([x, y], [x, y + dy], 1.4, rune::LineCap::Round, ink);
    }
    rune::canvas(shape).size(16., 16.).a11y_hidden()
}

pub(crate) fn page(
    s: &State,
    title: &str,
    context: &str,
    host: Option<&str>,
    back: El,
    menu: Option<El>,
) -> El {
    let heading = text(title)
        .key("browser-page-title")
        .font(type_scale::title())
        .color(color(theme::TEXT))
        .truncate()
        .min_w(0.)
        .help_when_truncated(title);
    let subtitle = row()
        .w_full()
        .gap(8.)
        .items_center()
        .child(
            text(context)
                .font(type_scale::metadata())
                .color(color(theme::MUTED))
                .truncate()
                .min_w(0.)
                .shrink()
                .help_when_truncated(context),
        )
        .children(host.map(|name| command_ui::host_identity(s, name, true)));
    let title = identity(heading, subtitle).px(2.);
    actions(title, Some(back.child(terminal_glyph())), menu)
}
